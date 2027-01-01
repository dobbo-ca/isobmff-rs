//! The fragmented MP4 writer: [`MovieWriter`] streams the movie fragments of an `av01` track
//! and of the `mp4a` tracks copied from the source (ISO/IEC 14496-12 8.8, AV1-ISOBMFF) to a sink
//! and returns `ftyp`, `moov` and `sidx` (ISO/IEC 14496-12 8.16.3) as a head at the end. The file
//! is the head, then the body. See `docs/fmp4-writer.md`.

use std::collections::VecDeque;
use std::io::{Read, Seek, Write};
use std::sync::atomic::AtomicBool;

use crate::budget::Budget;
use crate::mp4a;
use crate::write::{Out, check_av1c, colr_nclx, too_big};
use crate::{
    ApertureDim, Clap, Edit, Error, Extent, Limit, Limits, Movie, Nclx, RawBoxes, Sample, Track,
    read_at, read_vec,
};

/// `ftyp` when no `traf` has an `sbgp`: major brand `iso5`, minor version 0, compatible brands
/// `iso5`, `iso6`, `av01`.
const FTYP: [u8; 28] = *b"\0\0\0\x1cftypiso5\0\0\0\0iso5iso6av01";
/// `ftyp` when a `traf` has an `sbgp`, which `iso5` does not cover (ISO/IEC 14496-12 Annex E):
/// major brand `iso6`, minor version 0, compatible brands `iso6`, `av01`.
const FTYP_GROUPS: [u8; 24] = *b"\0\0\0\x18ftypiso6\0\0\0\0iso6av01";
/// `sample_is_non_sync_sample` (ISO/IEC 14496-12 8.8.3.1).
const NON_SYNC: u32 = 0x0001_0000;
/// The sample flag bits an `av01` sample may set: `sample_depends_on`, `sample_is_depended_on`
/// and `sample_is_non_sync_sample`.
const VIDEO_BITS: u32 = 0x03C1_0000;
/// `tfhd` version 0 and flags: `default-base-is-moof` only.
const TFHD_WORD: u32 = 0x0002_0000;
/// `trun` version 0 and flags: `data_offset`, then per sample duration, size and flags.
const TRUN_WORD: u32 = 0x0000_0701;
/// The third word of a `sidx` reference: `starts_with_SAP` 1, `SAP_type` 1, `SAP_delta_time` 0.
const SAP1: u32 = 0x9000_0000;
/// The `sidx` `reference_count` is 16 bits.
const MAX_REFS: usize = 65_535;
/// More than the bytes of the head that are not caller bytes or `sidx` references.
const HEAD_FIXED: usize = 2048;
/// The `trun` `data_offset` of a fragment with one `traf` and no sample: the 88 bytes of its
/// `moof` before the `trun` records, and the 8-byte `mdat` header.
const DATA_FIXED: u64 = 96;
/// A `trun` record: duration, size, flags.
const RECORD: u64 = 12;
/// `data_offset` (signed 32 bits) and the 31-bit `sidx` `referenced_size` bound a fragment.
const FRAGMENT_MAX: u64 = 0x7FFF_FFFF;
/// The bytes of an audio `traf` besides its `trun` records and `sbgp` boxes: `traf`, `tfhd`,
/// `tfdt` and the `trun` header with `data_offset`.
const AUDIO_TRAF: u64 = 64;
/// The most bytes of an `sbgp` header (version 1, with `grouping_type_parameter`).
const SBGP_HEAD: u64 = 24;
/// The largest `group_description_index` of the `stbl` `sgpd` that a `traf` `sbgp` can carry:
/// from 0x10000 on, the upper 16 bits mark an index into the fragment's own `sgpd` (ISO/IEC
/// 14496-12 8.9.4).
const MAX_STBL_INDEX: u32 = 0xFFFF;
/// Sample tables an audio copy does not carry (ISO/IEC 14496-12 8.6.4, 8.7.6, 8.5.3, 8.7.7; `stps`
/// from QuickTime; 8.6.3, 8.7.8, 8.7.9): a source with one of them is `Unsupported(<type>)`.
const NOT_COPIED: [&str; 8] = [
    "sdtp", "padb", "stdp", "subs", "stps", "stsh", "saiz", "saio",
];
const TIMING: Error = Error::Unsupported("timing");
const BITRATE: Error = Error::Unsupported("bitrate");
/// A source empty edit of more than 0 ticks before an edit with `media_time` above 0, or (video
/// copy) before a copy whose shift `S` is above 0: the copy would carry that shape, and it is not
/// shown in sync by every player.
const EMPTY_WITH_MEDIA_TIME: Error = Error::Unsupported("timing: empty edit with media_time");

/// The edit list of a copy whose times are shifted, from [`copy_edits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditCopy {
    /// The shift `S` that the caller adds to every time of the copy: its composition times are
    /// the source's plus `S` and the decode time of its `i`-th sample in decode order is
    /// `q[i] - delta + S`, with `q` the kept presentation times in ascending order (the first one
    /// is [`TrackHeader::start`]). `S` keeps the first decode time from going negative. A source
    /// empty edit does not shift the media: the copy carries it as an empty edit.
    pub shift: u64,
    /// The copy's edit list: empty, one edit, or an empty edit followed by one edit.
    pub edits: Vec<Edit>,
}

/// The edit list of a copy whose `i`-th decode time in decode order is `q[i] - delta + S`,
/// with `q` the kept presentation times in ascending order (ISO/IEC 14496-12 8.6.6):
/// `S = max(0, delta - p0)`, with `delta` the reorder delay of the copy, `p0` the first
/// presentation time and `p_end` the end of the presentation, all in the media timescale `ts`.
///
/// - A source edit list `[edit]` or `[empty, edit]`: the other edit gets `media_time + S`; an
///   empty edit of `E > 0` ticks of `mvhd_ts` is kept in front of it, unchanged (rate 1), and
///   the edit keeps the source `segment_duration` (0 stays 0). An empty edit of 0 ticks is not
///   written. `E > 0` with a `media_time` above 0 or with `S > 0` is
///   `Unsupported("timing: empty edit with media_time")`.
/// - No source edit list: no edit when `S = 0`; else one edit with `media_time = S` and
///   `segment_duration = ceil(p_end * mvhd_ts / ts)`, so the presentation runs from 0 to `p_end`.
///
/// [`EditCopy::shift`] is `S`.
///
/// ```
/// use isobmff::{Edit, copy_edits};
///
/// // ts = mvhd_ts = 600, no source edit list, delta 20, p0 10, p_end 60: S = 10.
/// let c = copy_edits(&[], 20, 10, 60, 600, 600)?;
/// assert_eq!(c.shift, 10);
/// let one = Edit { segment_duration: 60, media_time: 10, rate_integer: 1, rate_fraction: 0 };
/// assert_eq!(c.edits, [one]);
/// // An empty edit of 26 at mvhd 1000 stays an empty edit where S = 0 (p0 20).
/// let empty = Edit { segment_duration: 26, media_time: -1, ..one };
/// let src = Edit { segment_duration: 100, media_time: 0, ..one };
/// let c = copy_edits(&[empty, src], 20, 20, 70, 600, 1000)?;
/// assert_eq!(c.shift, 0);
/// assert_eq!(c.edits, [empty, src]);
/// // With S = 10 (p0 10) it is refused: a lead before a `media_time` above 0.
/// assert!(copy_edits(&[empty, src], 20, 10, 60, 600, 1000).is_err());
/// # Ok::<(), isobmff::Error>(())
/// ```
///
/// # Errors
///
/// [`Error::Unsupported`]: `"edit list"` for another shape of the source edit list (more than
/// two edits, two edits that are not an empty edit followed by a non-empty edit, a `media_time`
/// below -1) or a `media_rate` other than 1; `"timing: empty edit with media_time"` for an empty
/// edit of `E > 0` before an edit with `media_time` above 0 or with `S > 0`; `"timing"` for a
/// timescale of 0, no source edit list and `p_end <= 0` (nothing is presented), or a result that
/// does not fit (`S` or `media_time` past `i64`, `segment_duration` past `u64`).
pub fn copy_edits(
    source: &[Edit],
    delta: i128,
    p0: i128,
    p_end: i128,
    ts: u32,
    mvhd_ts: u32,
) -> Result<EditCopy, Error> {
    if ts == 0 || mvhd_ts == 0 {
        return Err(TIMING);
    }
    let shift = delta.checked_sub(p0).ok_or(TIMING)?.max(0);
    let media_shift = i64::try_from(shift).map_err(|_| TIMING)?;
    let rate1 = |e: &Edit| e.rate_integer == 1 && e.rate_fraction == 0;
    let mut edits = Vec::new();
    match source {
        [] => {
            if p_end <= 0 {
                return Err(TIMING);
            }
            if shift > 0 {
                let ts = i128::from(ts);
                let segment_duration = p_end
                    .checked_mul(i128::from(mvhd_ts))
                    .and_then(|n| n.checked_add(ts.checked_sub(1)?))
                    .and_then(|n| n.checked_div(ts))
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or(TIMING)?;
                edits.push(Edit {
                    segment_duration,
                    media_time: media_shift,
                    rate_integer: 1,
                    rate_fraction: 0,
                });
            }
        }
        [empty @ .., last]
            if empty.len() <= 1
                && empty.iter().all(|e| e.media_time == -1)
                && last.media_time >= 0
                && source.iter().all(rate1) =>
        {
            if let [e] = empty
                && e.segment_duration > 0
            {
                if last.media_time > 0 || shift > 0 {
                    return Err(EMPTY_WITH_MEDIA_TIME);
                }
                edits.push(*e);
            }
            edits.push(Edit {
                media_time: last.media_time.checked_add(media_shift).ok_or(TIMING)?,
                ..*last
            });
        }
        _ => return Err(Error::Unsupported("edit list")),
    }
    Ok(EditCopy {
        shift: u64::try_from(shift).map_err(|_| TIMING)?,
        edits,
    })
}

/// One `sbgp` of the source `stbl`: `grouping_type`, `grouping_type_parameter` (version 1) and
/// the runs (`sample_count`, `group_description_index`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Group {
    kind: [u8; 4],
    param: Option<u32>,
    runs: Vec<(u32, u32)>,
}

/// A track copied from the source, read for a [`MovieWriter`] that copies it: `mp4a` or `apac`
/// audio, `mebx` timed metadata (handler `meta`) or `tmcd` time code (handler `tmcd`). It holds owned
/// copies of its `tkhd` and `mdhd` payloads, its `hdlr` and sample entry (whole boxes), for a
/// `meta` or `tmcd` track its media header (`gmhd`, `nmhd` or `sthd`, whole), the `sgpd` boxes
/// of its `stbl` (whole) and the runs of its `sbgp` boxes, its edits and the decode time of its
/// first sample. The writer writes the headers with new durations, the entry, `hdlr`, media
/// header and `sgpd` byte for byte (a QuickTime `mp4a` entry of version 1 or 2 as version 0; an
/// `apac` entry, of version 0 or 1 only, as it is; each entry with `data_reference_index` 1), the
/// edits, and one `sbgp` per grouping type in each `traf`,
/// cut from the source runs by sample number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedTrack {
    id: u32,
    tkhd: Vec<u8>,
    mdhd: Vec<u8>,
    hdlr: Vec<u8>,
    /// The `minf` media header of a `meta` or `tmcd` track; `None` for audio (an `smhd` with
    /// `balance` is written).
    mhd: Option<Vec<u8>>,
    /// The `smhd` balance of an audio track (8.8 fixed point, 0 without an `smhd`).
    balance: [u8; 2],
    entry: Vec<u8>,
    sgpd: Vec<u8>,
    groups: Vec<Group>,
    edits: Vec<Edit>,
    start: u64,
}

impl CopiedTrack {
    /// Reads `track` (handler `soun` with one `mp4a` or `apac` sample entry, `meta` with one `mebx` entry
    /// or `tmcd` with one `tmcd` entry) of `movie` from `r`, the file it was parsed from. It
    /// reads the header boxes, the entry, the media header of a `meta` or `tmcd` track, the
    /// `sgpd` and `sbgp` boxes of `stbl` and the table entries of every sample (O(samples),
    /// cancel checked). Limits: `max_alloc` (every copy; the sample walk has its own), cancel.
    ///
    /// The copy's edit list is the source's: one offset edit (rate 1, the source `media_time`),
    /// preceded by the source empty edit when it has one of more than 0 ticks. The media is not
    /// shifted: the first decode time is the source's. The offset edit keeps the source
    /// `segment_duration` (0 stays 0), and a source edit that is longer than its media (the
    /// media ends at least one `mvhd` tick before the edit) is `"edit list"`.
    ///
    /// A track may hold only these boxes besides the ones it is rebuilt from: exactly one of
    /// `gmhd`, `nmhd` and `sthd` in a `meta` or `tmcd` track, at most one `smhd` in an audio
    /// track (its balance is copied), and `dinf`, `hdlr`, `sgpd`, `sbgp`, `udta`, `meta`, `uuid` and
    /// `tref`; the padding boxes `free`, `skip` and `wide` are dropped anywhere. `gmhd` is not
    /// an ISO/IEC 14496-12 media header; it is copied as QuickTime writes it.
    ///
    /// An `mp4a` entry of QuickTime sound description version 1 or 2 becomes the version 0 entry
    /// with the same `esds` ([`CopiedTrack::entry`]). An `apac` entry (Apple Positional Audio
    /// Codec) of sound description version 0 or 1 in an `stsd` of version 0 is copied byte for
    /// byte; only its version is read. The `data_reference_index` of every copied entry is 1.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`]: `"handler"` for a handler other than `soun`, `meta` or `tmcd`;
    /// `"tapt"` for a track with a `tapt`; `"sample entries"` for an audio track with other than
    /// one `stsd` entry, `"track entries"` for the same in a `meta` or `tmcd` track;
    /// `"sample entry"` for an audio entry other than `mp4a` or `apac`, `"track entry"` for a `meta` entry
    /// other than `mebx` or a `tmcd` entry other than `tmcd`; `"track box"` for a track with a
    /// box outside the list above, in another parent, or with another number of media headers;
    /// `"wave"` for a version 0 entry with a `wave` child, `"mp4a size"` for a short one, and for an
    /// entry of another version that the copy cannot write as version 0 `"mp4a version"`,
    /// `"mp4a size"`, `"mp4a reserved"`,
    /// `"mp4a revision"`, `"mp4a vendor"`, `"mp4a sample size"`, `"mp4a compression id"`,
    /// `"mp4a packet size"`, `"mp4a v2 fields"`, `"mp4a esds count"`, `"mp4a children"`,
    /// `"mp4a flags"`, `"mp4a channel count"` or `"mp4a rate"`; `"apac stsd version"` for an
    /// `apac` entry in an `stsd` of a version other than 0, `"apac version"` for one of sound
    /// description version 2 or higher or too short to hold a version; `"sdtp"`, `"padb"`,
    /// `"stdp"`, `"subs"`, `"stps"`, `"stsh"`, `"saiz"` or `"saio"` for that box in the track or
    /// its `traf` boxes; `"fragment sample groups"` for an `sgpd` or `sbgp` in a `traf`;
    /// `"group index"` for an `sbgp` `group_description_index` above 0xFFFF; `"edit list"` for
    /// a source edit list other than none, one edit or an empty edit and one edit, all of rate 1
    /// with a last `media_time` of 0 or more, or an edit longer than its media; `"timing"` for an
    /// `mdhd` timescale of 0, an `mvhd` timescale of 0 (with or without an edit list), a decode end
    /// past `u64`, a decode time below 0 or a gap or overlap in the decode times.
    /// [`Error::Malformed`]: `"tkhd"`, `"mdhd"` for a header not of version 0 or 1 and its size,
    /// `"mp4a"` or `"apac"` for an entry that is not one whole box, `"smhd"` for an `smhd` that is not one
    /// whole box of 16 bytes, `"sbgp"` for an `sbgp` that is not one
    /// whole box of version 0 or 1 whose runs fit or that covers more samples than the track
    /// has. Those of [`Track::samples`] for the samples read; [`Error::Truncated`],
    /// [`Error::Io`] from the reader; [`Error::LimitExceeded`] `Alloc`; [`Error::OutOfMemory`];
    /// [`Error::Cancelled`].
    pub fn read<R: Read + Seek>(
        movie: &Movie,
        track: &Track,
        mut r: R,
        limits: &Limits,
        cancel: &AtomicBool,
    ) -> Result<Self, Error> {
        let budget = Budget::new(limits, cancel);
        budget.check_cancel()?;
        let (audio, entry_kind, [many, wrong]) = match &track.handler.0 {
            b"soun" => (true, b"mp4a", ["sample entries", "sample entry"]),
            b"meta" => (false, b"mebx", ["track entries", "track entry"]),
            b"tmcd" => (false, b"tmcd", ["track entries", "track entry"]),
            _ => return Err(Error::Unsupported("handler")),
        };
        if !track.raw.tapt.is_empty() {
            return Err(Error::Unsupported("tapt"));
        }
        for (kind, _) in &track.other_boxes {
            if let Some(name) = NOT_COPIED.iter().find(|n| n.as_bytes() == kind.0) {
                return Err(Error::Unsupported(name));
            }
        }
        let frag = track
            .other_boxes
            .get(track.fragment_other_from..)
            .unwrap_or_default();
        if frag.iter().any(|(k, _)| matches!(&k.0, b"sgpd" | b"sbgp")) {
            return Err(Error::Unsupported("fragment sample groups"));
        }
        let [entry] = track.entries.as_slice() else {
            return Err(Error::Unsupported(many));
        };
        let apac = audio && entry.kind.0 == *b"apac";
        if entry.kind.0 != *entry_kind && !apac {
            return Err(Error::Unsupported(wrong));
        }
        if track.timescale == 0 {
            return Err(TIMING);
        }
        const BOX: Error = Error::Unsupported("track box");
        // Each box only where the copy writes it: the media header, `dinf` and the data handler
        // in `minf`, the sample groups in `stbl`, the raw boxes and `tref` in `trak`. The padding
        // boxes hold nothing (ISO/IEC 14496-12 8.1.2; `wide` is QuickTime's) and are not written.
        if track.other_parents.len() != track.other_boxes.len() {
            return Err(BOX);
        }
        let mut header = None;
        for ((kind, e), parent) in track.other_boxes.iter().zip(&track.other_parents) {
            match (&kind.0, &parent.0) {
                (b"free" | b"skip" | b"wide", _) => {}
                (b"smhd", b"minf") if audio => {
                    if header.replace(*e).is_some() {
                        return Err(BOX);
                    }
                }
                (b"gmhd" | b"nmhd" | b"sthd", b"minf") if !audio => {
                    if header.replace(*e).is_some() {
                        return Err(BOX);
                    }
                }
                (b"dinf" | b"hdlr", b"minf")
                | (b"sgpd" | b"sbgp", b"stbl")
                | (b"udta" | b"meta" | b"uuid" | b"tref", b"trak") => {}
                _ => return Err(BOX),
            }
        }
        if !audio && header.is_none() {
            return Err(BOX);
        }
        let mut entry = read_extent(&mut r, &budget, entry.range)?;
        if apac {
            check_box(b"apac", &entry, "apac")?;
            // The writer writes `stsd` version 0, so another version would change the meaning
            // of the entry. Sound description version 2 has not been checked to play under an
            // ISO brand.
            if track.stsd_version != 0 {
                return Err(Error::Unsupported("apac stsd version"));
            }
            if !matches!(entry.get(16..18), Some([0, 0 | 1])) {
                return Err(Error::Unsupported("apac version"));
            }
        } else if audio {
            check_box(b"mp4a", &entry, "mp4a")?;
            entry = mp4a::written(&budget, entry)?;
        }
        // The written `dref` has one entry. A 64-bit box size moves the field 8 bytes on.
        let dref = if entry.starts_with(&[0, 0, 0, 1]) {
            22..24
        } else {
            14..16
        };
        if let Some(i) = entry.get_mut(dref) {
            i.copy_from_slice(&[0, 1]);
        }
        let mut balance = [0; 2];
        let mhd = match header {
            Some(e) if audio => {
                let b = read_extent(&mut r, &budget, e)?;
                balance = smhd_balance(&b)?;
                budget.release(b.len());
                None
            }
            Some(e) => {
                let mut b = read_extent(&mut r, &budget, e)?;
                real_size(&mut b)?;
                Some(b)
            }
            None => None,
        };
        let tkhd = read_extent(&mut r, &budget, track.tkhd)?;
        time_box(b"tkhd", "tkhd", &tkhd, 8, 60)?;
        let mdhd = read_extent(&mut r, &budget, track.mdhd)?;
        time_box(b"mdhd", "mdhd", &mdhd, 4, 4)?;
        let mut hdlr = read_extent(&mut r, &budget, track.hdlr)?;
        real_size(&mut hdlr)?;
        let mut sgpd = Vec::new();
        let mut groups = Vec::new();
        let moov = track
            .other_boxes
            .get(..track.fragment_other_from)
            .unwrap_or_default();
        for (kind, e) in moov {
            budget.check_cancel()?;
            match &kind.0 {
                b"sgpd" => {
                    let b = read_extent(&mut r, &budget, *e)?;
                    reserve(&budget, &mut sgpd, b.len())?;
                    sgpd.extend_from_slice(&b);
                    budget.release(b.len());
                }
                b"sbgp" => {
                    let b = read_extent(&mut r, &budget, *e)?;
                    let g = parse_sbgp(&budget, &b, track.sample_count)?;
                    budget.release(b.len());
                    reserve(&budget, &mut groups, 1)?;
                    groups.push(g);
                }
                _ => {}
            }
        }
        let mut start = None;
        let mut end = 0u64;
        for s in track.samples(&mut r, limits, cancel) {
            let s = s?;
            let dts = u64::try_from(s.dts).map_err(|_| TIMING)?;
            // The writer's decode times are `start` plus the durations: no gap, no overlap.
            if start.is_some() && dts != end {
                return Err(TIMING);
            }
            end = dts.checked_add(u64::from(s.duration)).ok_or(TIMING)?;
            start = start.or(Some(dts));
        }
        let edits = track_edit(&track.edits, track.timescale, movie.timescale, end)?;
        let start = start.unwrap_or(0);
        Ok(Self {
            id: track.id,
            tkhd,
            mdhd,
            hdlr,
            mhd,
            balance,
            entry,
            sgpd,
            groups,
            edits,
            start,
        })
    }

    /// The sample entry the copy carries, one whole box: the source bytes, or the version 0 entry
    /// written for a QuickTime `mp4a` of version 1 or 2, with `data_reference_index` 1.
    pub fn entry(&self) -> &[u8] {
        &self.entry
    }
}

/// The edit list of a copied track, from the source edit list in the `mvhd` timescale `mvhd_ts`:
/// a copy carries the source's one offset edit (rate 1, the source `media_time`), preceded by
/// the source empty edit when it has one of more than 0 ticks, unchanged. At most two edits;
/// none for a source without an edit list. The decode times are not shifted.
///
/// The offset edit keeps the source length. A source `segment_duration` `seg` of 0 stays 0; else
/// the media from `media_time` to `end`, the decode end of the last sample in `ts` ticks (0
/// without samples), must reach past `seg - 1` ticks of `mvhd_ts`, or the edit is
/// `Unsupported("edit list")`.
fn track_edit(source: &[Edit], ts: u32, mvhd_ts: u32, end: u64) -> Result<Vec<Edit>, Error> {
    const SHAPE: Error = Error::Unsupported("edit list");
    if mvhd_ts == 0 {
        return Err(TIMING);
    }
    let rate1 = |e: &Edit| e.rate_integer == 1 && e.rate_fraction == 0;
    let (empty, last) = match source {
        [] => return Ok(Vec::new()),
        [last] => (None, last),
        [e, last] if e.media_time == -1 && rate1(e) => (Some(e), last),
        _ => return Err(SHAPE),
    };
    if last.media_time < 0 || !rate1(last) {
        return Err(SHAPE);
    }
    // An empty edit of 0 ticks is no lead and is not written.
    let empty = empty.filter(|e| e.segment_duration > 0);
    if empty.is_some() && last.media_time > 0 {
        return Err(EMPTY_WITH_MEDIA_TIME);
    }
    if last.segment_duration > 0 {
        let media_time = u64::try_from(last.media_time).map_err(|_| SHAPE)?;
        let covered = u128::from(end.saturating_sub(media_time))
            .checked_mul(u128::from(mvhd_ts))
            .ok_or(TIMING)?;
        let needed = u128::from(last.segment_duration.saturating_sub(1))
            .checked_mul(u128::from(ts))
            .ok_or(TIMING)?;
        if covered <= needed {
            return Err(SHAPE);
        }
    }
    Ok(empty.into_iter().chain([last]).copied().collect())
}

/// The bytes of `e`, charged.
fn read_extent<R: Read + Seek>(
    r: &mut R,
    budget: &Budget<'_>,
    e: Extent,
) -> Result<Vec<u8>, Error> {
    let len = usize::try_from(e.length).map_err(|_| Error::LimitExceeded(Limit::Alloc))?;
    read_vec(r, budget, e.offset, len)
}

/// The balance of the whole `smhd` box `b` (ISO/IEC 14496-12 12.2.2).
fn smhd_balance(b: &[u8]) -> Result<[u8; 2], Error> {
    check_box(b"smhd", b, "smhd")?;
    match b.get(12..) {
        Some(&[hi, lo, _, _]) => Ok([hi, lo]),
        _ => Err(Error::Malformed("smhd")),
    }
}

/// An `sbgp` box (ISO/IEC 14496-12 8.9.2) of a track of `samples` samples.
fn parse_sbgp(budget: &Budget<'_>, b: &[u8], samples: u64) -> Result<Group, Error> {
    const BAD: Error = Error::Malformed("sbgp");
    check_box(b"sbgp", b, "sbgp")?;
    let p = b.get(8..).ok_or(BAD)?;
    let (&version, p) = p.split_first().ok_or(BAD)?;
    let (_, p) = p.split_first_chunk::<3>().ok_or(BAD)?;
    let (kind, p) = p.split_first_chunk::<4>().ok_or(BAD)?;
    let (param, p) = match version {
        0 => (None, p),
        1 => {
            let (x, p) = p.split_first_chunk::<4>().ok_or(BAD)?;
            (Some(u32::from_be_bytes(*x)), p)
        }
        _ => return Err(BAD),
    };
    let (n, p) = p.split_first_chunk::<4>().ok_or(BAD)?;
    let n = usize::try_from(u32::from_be_bytes(*n)).map_err(|_| BAD)?;
    let (recs, _) = p.as_chunks::<8>();
    if recs.len() < n {
        return Err(BAD);
    }
    let mut runs = budget.vec::<(u32, u32)>(n)?;
    let mut total: u64 = 0;
    for (k, &[c0, c1, c2, c3, i0, i1, i2, i3]) in recs.iter().take(n).enumerate() {
        if k.is_multiple_of(4096) {
            budget.check_cancel()?;
        }
        let count = u32::from_be_bytes([c0, c1, c2, c3]);
        let index = u32::from_be_bytes([i0, i1, i2, i3]);
        if index > MAX_STBL_INDEX {
            return Err(Error::Unsupported("group index"));
        }
        total = total.checked_add(u64::from(count)).ok_or(BAD)?;
        // A run of no sample says nothing, and every `cut` would read it again.
        if count > 0 {
            runs.push((count, index));
        }
    }
    if total > samples {
        return Err(BAD);
    }
    Ok(Group {
        kind: *kind,
        param,
        runs,
    })
}

/// Calls `f(sample_count, group_description_index)` for the runs of the next `n` samples, from
/// cursor `at` (run, samples of it already taken), adjacent runs of one index merged. Returns the
/// cursor after them. Samples past the last run are in no group and get no run.
fn runs_from(
    runs: &[(u32, u32)],
    at: (usize, u32),
    mut n: u64,
    mut f: impl FnMut(u32, u32),
) -> (usize, u32) {
    let (mut i, mut used) = at;
    let mut pending: Option<(u32, u32)> = None;
    while n > 0 {
        let Some(&(count, index)) = runs.get(i) else {
            break;
        };
        let take = u64::from(count.saturating_sub(used)).min(n);
        if take == 0 {
            i = i.saturating_add(1);
            used = 0;
            continue;
        }
        let take32 = u32::try_from(take).unwrap_or(u32::MAX);
        pending = match pending {
            Some((c, x)) if x == index => Some((c.saturating_add(take32), x)),
            Some((c, x)) => {
                f(c, x);
                Some((take32, index))
            }
            None => Some((take32, index)),
        };
        used = used.saturating_add(take32);
        n = n.saturating_sub(take);
    }
    if let Some((c, x)) = pending {
        f(c, x);
    }
    (i, used)
}

/// The `udta`, `meta` and `uuid` boxes of a source, and the `tref` of each track, owned, for a
/// [`MovieWriter`] that copies them byte for byte ([`MovieSpec::raw`]): whole boxes, in file
/// order, by level. A `meta` inside a `udta` goes with its `udta`, once. The writer puts the
/// top-level boxes between `ftyp` and `moov`, the `moov` children after `mvex` and the `trak`
/// children after the `mdia` of the written track with the same source track id. The `tref` of
/// a track goes after its `tkhd`, `tapt` and `edts` and before its `mdia`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHead {
    top: Vec<u8>,
    moov: Vec<u8>,
    /// Per source track id, its `trak` children.
    traks: Vec<(u32, Vec<u8>)>,
    /// Per source track id, its `tref` box; empty for none.
    trefs: Vec<(u32, Vec<u8>)>,
}

impl RawHead {
    /// Reads the raw boxes that `movie` lists ([`Movie::top`], [`Movie::moov`] and each
    /// [`Track::raw`]: every `udta` and `uuid`, and every `meta` that is not in a `udta`) from
    /// `r`, the file it was parsed from. Limits: `max_alloc` (every byte copied and the list of
    /// extents), cancel (per box). A box whose size field is 0 (to the end of its parent) gets
    /// its real size, as a top-level box moves in front of `moov`. It also reads the `tref` of
    /// each track as a whole box.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] for a box past the end of `r`; [`Error::Unsupported`] `"box size"`
    /// for a box of size 0 whose real size is past `u32`, `"tref"` for a track with more than
    /// one `tref`, `"tref id"` for a `tref` id other than 0 that is not the id of a track of
    /// `movie`; [`Error::Malformed`] `"tref"` for a `tref` that is not one whole box with a
    /// 32-bit size, or whose child is not a whole box with a 32-bit size of at least 8 and a
    /// payload of whole 32-bit ids; [`Error::Io`] from the reader; [`Error::LimitExceeded`]
    /// `Alloc`; [`Error::OutOfMemory`]; [`Error::Cancelled`].
    pub fn read<R: Read + Seek>(
        movie: &Movie,
        mut r: R,
        limits: &Limits,
        cancel: &AtomicBool,
    ) -> Result<Self, Error> {
        let budget = Budget::new(limits, cancel);
        budget.check_cancel()?;
        let top = raw_level(&mut r, &budget, &movie.top)?;
        let moov = raw_level(&mut r, &budget, &movie.moov)?;
        let mut traks = budget.vec(movie.tracks.len())?;
        let mut trefs = budget.vec(movie.tracks.len())?;
        let mut ids: Vec<u32> = budget.vec(movie.tracks.len())?;
        ids.extend(movie.tracks.iter().map(|t| t.id));
        ids.sort_unstable();
        for t in &movie.tracks {
            traks.push((t.id, raw_level(&mut r, &budget, &t.raw)?));
            let tref = match t.raw.tref.as_slice() {
                [] => Vec::new(),
                [e] => read_extent(&mut r, &budget, *e)?,
                _ => return Err(Error::Unsupported("tref")),
            };
            if !tref.is_empty() && !tref_known(&budget, &tref, &ids)? {
                return Err(Error::Unsupported("tref id"));
            }
            trefs.push((t.id, tref));
        }
        free(&budget, &mut ids);
        // By track id for the lookups; the ids of a `Movie` are unique.
        traks.sort_unstable_by_key(|t| t.0);
        trefs.sort_unstable_by_key(|t| t.0);
        Ok(Self {
            top,
            moov,
            traks,
            trefs,
        })
    }

    /// The `trak` children of source track `id`; empty for none.
    fn trak(&self, id: u32) -> &[u8] {
        let i = self.traks.binary_search_by_key(&id, |t| t.0).ok();
        i.and_then(|i| self.traks.get(i))
            .map(|(_, b)| b.as_slice())
            .unwrap_or_default()
    }

    /// The `tref` box of source track `id`; empty for none.
    fn tref(&self, id: u32) -> &[u8] {
        let i = self.trefs.binary_search_by_key(&id, |t| t.0).ok();
        i.and_then(|i| self.trefs.get(i))
            .map(|(_, b)| b.as_slice())
            .unwrap_or_default()
    }
}

/// Checks the `tref` box `b` (whole, 32-bit size; each child a whole box with a 32-bit size of
/// at least 8 and a payload of whole 32-bit ids) and tells whether every id of it that is not 0
/// is in `known` (sorted). It stops at the first id that is not; cancel is checked per child and
/// every 4096 ids.
fn tref_known(budget: &Budget<'_>, b: &[u8], known: &[u32]) -> Result<bool, Error> {
    const BAD: Error = Error::Malformed("tref");
    check_box(b"tref", b, "tref")?;
    let mut rest = b.get(8..).ok_or(BAD)?;
    let mut seen = 0usize;
    while !rest.is_empty() {
        budget.check_cancel()?;
        let size = rest
            .first_chunk::<4>()
            .map(|s| u32::from_be_bytes(*s))
            .ok_or(BAD)?;
        let size = usize::try_from(size).map_err(|_| BAD)?;
        let child = rest.get(..size).filter(|_| size >= 8).ok_or(BAD)?;
        let (ids, extra) = child.get(8..).ok_or(BAD)?.as_chunks::<4>();
        if !extra.is_empty() {
            return Err(BAD);
        }
        for w in ids {
            seen = seen.saturating_add(1);
            if seen.is_multiple_of(4096) {
                budget.check_cancel()?;
            }
            let n = u32::from_be_bytes(*w);
            if n != 0 && known.binary_search(&n).is_err() {
                return Ok(false);
            }
        }
        rest = rest.get(size..).ok_or(BAD)?;
    }
    Ok(true)
}

/// The whole `udta`, `uuid` and `meta` (not in a `udta`) boxes of one level, in file order.
fn raw_level<R: Read + Seek>(
    r: &mut R,
    budget: &Budget<'_>,
    raw: &RawBoxes,
) -> Result<Vec<u8>, Error> {
    let n = raw
        .udta
        .len()
        .saturating_add(raw.uuid.len())
        .saturating_add(raw.meta.len());
    let mut at: Vec<Extent> = budget.vec(n)?;
    at.extend(raw.udta.iter().chain(&raw.uuid).copied());
    at.extend(raw.meta.iter().filter(|m| !m.in_udta).map(|m| m.whole));
    at.sort_unstable_by_key(|e| e.offset);
    let total = at
        .iter()
        .try_fold(0u64, |s, e| s.checked_add(e.length))
        .and_then(|t| usize::try_from(t).ok())
        .ok_or_else(too_big)?;
    let mut out = budget.vec::<u8>(total)?;
    for e in &at {
        budget.check_cancel()?;
        let start = out.len();
        let end = usize::try_from(e.length)
            .ok()
            .and_then(|n| n.checked_add(start))
            .ok_or_else(too_big)?;
        out.resize(end, 0);
        let b = out.get_mut(start..).ok_or_else(too_big)?;
        read_at(r, e.offset, b)?;
        real_size(b)?;
    }
    budget.release(n.saturating_mul(size_of::<Extent>()));
    Ok(out)
}

/// A size of 0 (to the end of the parent) in the whole box `b` holds only where the box was
/// last: writes its real size.
fn real_size(b: &mut [u8]) -> Result<(), Error> {
    let len = b.len();
    if let Some(s) = b.first_chunk_mut::<4>().filter(|s| **s == [0; 4]) {
        *s = u32::try_from(len)
            .map_err(|_| Error::Unsupported("box size"))?
            .to_be_bytes();
    }
    Ok(())
}

/// A QuickTime track aperture (`tapt`) of the source video track, for [`Av1Track::tapt`]: its
/// `clef`, `prof` and `enof` children in source order, each with its version, flags, width and
/// height (16.16 fixed point). The writer writes it right after `tkhd`, where QuickTime puts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackAperture {
    dims: [Option<ApertureDim>; 3],
}

impl TrackAperture {
    /// The `tapt` of `track` ([`Track::raw`]); `None` without one. It reads nothing from the
    /// file and allocates nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] `"tapt"` for more than one `tapt`, a `tapt` in a track whose
    /// handler is not `vide` or `pict`, a child other than `clef`, `prof` or `enof`, or one of
    /// them twice; [`Error::Malformed`] `"tapt"` for a child that is not a 20-byte box (32-bit
    /// size, version and flags, width, height) or a `tapt` that holds more than its children.
    pub fn read(track: &Track) -> Result<Option<Self>, Error> {
        const NO: Error = Error::Unsupported("tapt");
        const BAD: Error = Error::Malformed("tapt");
        let t = match track.raw.tapt.as_slice() {
            [] => return Ok(None),
            [t] => t,
            _ => return Err(NO),
        };
        if !matches!(&track.handler.0, b"vide" | b"pict") {
            return Err(NO);
        }
        let mut dims: [Option<ApertureDim>; 3] = [None; 3];
        for (i, c) in t.children.iter().enumerate() {
            let again = t.children.iter().take(i).any(|p| p.kind == c.kind);
            if again || !matches!(&c.kind.0, b"clef" | b"prof" | b"enof") {
                return Err(NO);
            }
            if c.whole.length != 20 || c.dims.is_none() {
                return Err(BAD);
            }
            *dims.get_mut(i).ok_or(NO)? = Some(*c);
        }
        let n = u64::try_from(t.children.len()).map_err(|_| BAD)?;
        if n.checked_mul(20).and_then(|b| b.checked_add(8)) != Some(t.whole.length) {
            return Err(BAD);
        }
        Ok(Some(Self { dims }))
    }

    /// The aperture of a copy whose coded size is `new` (width, height) where the source's is
    /// `src`: each width is scaled by `new.0 / src.0` and each height by `new.1 / src.1`, to the
    /// nearest 16.16 value, a half rounding up: `v' = (2 * v * new + src) / (2 * src)`. With
    /// `new == src` nothing changes. A 1920x1080 source copied at 1280x720: `clef` 1920.0 x
    /// 1080.0 becomes 1280.0 x 720.0.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] `"tapt"` for a source size of 0 or a result past `u32`.
    pub fn scaled(mut self, src: (u32, u32), new: (u32, u32)) -> Result<Self, Error> {
        for d in self.dims.iter_mut().flatten() {
            if let Some((_, _, w, h)) = &mut d.dims {
                *w = scale(*w, new.0, src.0)?;
                *h = scale(*h, new.1, src.1)?;
            }
        }
        Ok(self)
    }

    /// Writes the `tapt` box and its children.
    fn write(&self, o: &mut Out) -> Result<(), Error> {
        let tapt = o.open(b"tapt");
        for d in self.dims.iter().flatten() {
            if let Some((version, flags, w, h)) = d.dims {
                let at = o.open(&d.kind.0);
                let [_, f0, f1, f2] = flags.to_be_bytes();
                o.bytes(&[version, f0, f1, f2]);
                o.u32(w);
                o.u32(h);
                o.close(at)?;
            }
        }
        o.close(tapt)
    }
}

/// `v * new / src` rounded half up: `(2 * v * new + src) / (2 * src)`.
fn scale(v: u32, new: u32, src: u32) -> Result<u32, Error> {
    let src = u128::from(src);
    u128::from(v)
        .checked_mul(u128::from(new))
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(src))
        .and_then(|n| n.checked_div(src.checked_mul(2)?))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::Unsupported("tapt"))
}

/// The headers of a track that the writer copies from the source, with their durations written
/// anew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackHeader<'a> {
    /// The source `tkhd` payload ([`Track::tkhd`](crate::Track::tkhd)), version 0 or 1. Its
    /// flags, track id, matrix and the other fields are kept; the duration (and for video the
    /// width and height) is written.
    pub tkhd: &'a [u8],
    /// The source `mdhd` payload ([`Track::mdhd`](crate::Track::mdhd)), version 0 or 1. The
    /// timescale and language are kept; the duration is written.
    pub mdhd: &'a [u8],
    /// The whole source `hdlr` box ([`Track::hdlr`](crate::Track::hdlr)), copied as is.
    pub hdlr: &'a [u8],
    /// The edit list of the copy, written as given. Empty writes no `edts`.
    pub edits: &'a [Edit],
    /// The decode time of the first sample (the first `tfdt`), in the `mdhd` timescale.
    pub start: u64,
}

/// The `av01` video track of a [`MovieSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1Track<'a> {
    /// The copied headers.
    pub header: TrackHeader<'a>,
    /// `tkhd` width, raw 16.16 fixed point (the presentation size).
    pub width: u32,
    /// `tkhd` height, raw 16.16 fixed point.
    pub height: u32,
    /// The sample entry width: the largest frame width of the sequence header
    /// (`max_frame_width_minus_1 + 1`, AV1-ISOBMFF 2.2.4). At least 1.
    pub entry_width: u16,
    /// The sample entry height (`max_frame_height_minus_1 + 1`). At least 1.
    pub entry_height: u16,
    /// The whole `av1C` payload (4 fixed bytes, then the `configOBUs`).
    pub av1c: &'a [u8],
    /// The `colr` box of type `nclx`, always written (AV1-ISOBMFF 2.3.4).
    pub colr: Nclx,
    /// A whole `pasp` box, copied as is.
    pub pasp: Option<&'a [u8]>,
    /// A whole `mdcv` box, copied as is.
    pub mdcv: Option<&'a [u8]>,
    /// A whole `clli` box, copied as is.
    pub clli: Option<&'a [u8]>,
    /// A whole `amve` box, copied as is.
    pub amve: Option<&'a [u8]>,
    /// A whole `dvvC` box (Dolby Vision configuration), copied as is; written straight after
    /// `av1C`. The caller builds its payload.
    pub dvvc: Option<&'a [u8]>,
    /// A `clap` box, written from these values.
    pub clap: Option<Clap>,
    /// The source `tapt` ([`TrackAperture::read`]), scaled to the coded size of the copy
    /// ([`TrackAperture::scaled`]); written after `tkhd`. `None` writes no `tapt`.
    pub tapt: Option<TrackAperture>,
}

/// What a [`MovieWriter`] writes in the head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieSpec<'a> {
    /// The source `mvhd` payload ([`Movie::mvhd`](crate::Movie::mvhd)), version 0 or 1. The
    /// timescale and the other fields are kept; the duration is written.
    pub mvhd: &'a [u8],
    /// The video track.
    pub video: Av1Track<'a>,
    /// The tracks copied from the source (audio, `mebx` and `tmcd`), after the video track in
    /// `moov`, `mvex` and each `moof`, in this order: the caller gives them in source `trak`
    /// order. Their track ids differ from the video's and from each other.
    pub audio: &'a [CopiedTrack],
    /// The source `udta`, `meta` and `uuid` boxes and the `tref` of each track, copied byte for
    /// byte; `None` copies none and writes no `tref` on any track, the video's included.
    pub raw: Option<&'a RawHead>,
}

/// One sample for [`MovieWriter::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteSample {
    /// The decode duration in the `mdhd` timescale; 0 is allowed.
    pub duration: u32,
    /// The composition offset: 0 for an `av01` sample.
    pub cto: i32,
    /// The sample flags (ISO/IEC 14496-12 8.8.3.1), as [`video_flags`] makes them.
    pub flags: u32,
}

impl WriteSample {
    /// A source sample as is, for a copied track: its duration, composition offset and fragment
    /// flags; a sample of `moov` (no flags) gets 0, or `sample_is_non_sync_sample` when it is
    /// not sync.
    pub fn copy(s: &Sample) -> Self {
        Self {
            duration: s.duration,
            cto: s.cto,
            flags: s.flags.unwrap_or(if s.sync { 0 } else { NON_SYNC }),
        }
    }
}

/// The sample flags of an `av01` sample: `sample_depends_on` 2 when `intra` (else 1),
/// `sample_is_depended_on` 2 when `unreferenced` (else 1), `sample_is_non_sync_sample` when not
/// `sync`; every other field 0. A sync sample must be intra: `video_flags(true, false, _)` gives
/// flags that [`MovieWriter::push`] refuses.
///
/// ```
/// use isobmff::video_flags;
///
/// assert_eq!(video_flags(true, true, false), 0x0240_0000); // key frame
/// assert_eq!(video_flags(false, false, false), 0x0141_0000); // inter frame
/// assert_eq!(video_flags(false, false, true), 0x0181_0000); // inter frame nothing refers to
/// ```
pub fn video_flags(sync: bool, intra: bool, unreferenced: bool) -> u32 {
    let mut f = if intra { 0x0200_0000 } else { 0x0100_0000 };
    f |= if unreferenced {
        0x0080_0000
    } else {
        0x0040_0000
    };
    if !sync {
        f |= NON_SYNC;
    }
    f
}

/// The flags of an `av01` sample: only the bits of [`video_flags`], `sample_depends_on` and
/// `sample_is_depended_on` 1 or 2, and a sync sample does not depend on others.
fn check_flags(f: u32) -> Result<(), Error> {
    let depends = f & 0x0300_0000;
    let depended = f & 0x00C0_0000;
    let ok = f & !VIDEO_BITS == 0
        && matches!(depends, 0x0100_0000 | 0x0200_0000)
        && matches!(depended, 0x0040_0000 | 0x0080_0000)
        && (f & NON_SYNC != 0 || depends == 0x0200_0000);
    if ok {
        Ok(())
    } else {
        Err(Error::Malformed("sample flags"))
    }
}

/// `b` is one whole box of type `kind` with a 32-bit size.
fn check_box(kind: &[u8; 4], b: &[u8], what: &'static str) -> Result<(), Error> {
    let size = b.first_chunk::<4>().map(|s| u32::from_be_bytes(*s));
    let ok = b.len() >= 8
        && size.and_then(|s| usize::try_from(s).ok()) == Some(b.len())
        && b.get(4..8) == Some(&kind[..]);
    if ok {
        Ok(())
    } else {
        Err(Error::Malformed(what))
    }
}

fn io(e: std::io::Error) -> Error {
    Error::Io(e.kind())
}

/// A big-endian field of 4 or 8 bytes.
fn be(b: &[u8]) -> u64 {
    if let Ok(a) = <[u8; 8]>::try_from(b) {
        u64::from_be_bytes(a)
    } else if let Ok(a) = <[u8; 4]>::try_from(b) {
        u64::from(u32::from_be_bytes(a))
    } else {
        0
    }
}

fn be32(b: &[u8]) -> u32 {
    b.first_chunk::<4>().map_or(0, |a| u32::from_be_bytes(*a))
}

/// A `tkhd`, `mdhd` or `mvhd` payload split around its duration.
struct TimeBox<'b> {
    kind: &'static [u8; 4],
    flags: [u8; 3],
    created: u64,
    modified: u64,
    /// The bytes between the modification time and the duration: `track_ID` and a reserved word
    /// for `tkhd`, the timescale otherwise.
    mid: &'b [u8],
    /// The bytes after the duration.
    rest: &'b [u8],
}

/// Splits `p`, which must be a version 0 or 1 payload with `mid` bytes before the duration and
/// exactly `rest` after it.
fn time_box<'p>(
    kind: &'static [u8; 4],
    what: &'static str,
    p: &'p [u8],
    mid: usize,
    rest: usize,
) -> Result<TimeBox<'p>, Error> {
    let bad = || Error::Malformed(what);
    let (&version, p) = p.split_first().ok_or_else(bad)?;
    let (flags, p) = p.split_first_chunk::<3>().ok_or_else(bad)?;
    let wide = match version {
        0 => 4,
        1 => 8,
        _ => return Err(bad()),
    };
    let (created, p) = p.split_at_checked(wide).ok_or_else(bad)?;
    let (modified, p) = p.split_at_checked(wide).ok_or_else(bad)?;
    let (mid, p) = p.split_at_checked(mid).ok_or_else(bad)?;
    let (_, after) = p.split_at_checked(wide).ok_or_else(bad)?;
    if after.len() != rest {
        return Err(bad());
    }
    Ok(TimeBox {
        kind,
        flags: *flags,
        created: be(created),
        modified: be(modified),
        mid,
        rest: after,
    })
}

impl TimeBox<'_> {
    /// Writes the box with `duration`, version 1 only when a time needs 64 bits. A duration of
    /// `u32::MAX` also takes version 1, since all ones in 32 bits means "unknown" (ISO/IEC
    /// 14496-12 8.2.2.3). `size` replaces the last 8 bytes (the `tkhd` width and height).
    fn write(&self, o: &mut Out, duration: u64, size: Option<(u32, u32)>) -> Result<(), Error> {
        let limit = u64::from(u32::MAX);
        let wide = self.created > limit || self.modified > limit || duration >= limit;
        let at = o.open(self.kind);
        o.u8(u8::from(wide));
        o.bytes(&self.flags);
        for t in [self.created, self.modified] {
            time(o, t, wide)?;
        }
        o.bytes(self.mid);
        time(o, duration, wide)?;
        match size {
            None => o.bytes(self.rest),
            Some((w, h)) => {
                let keep = self.rest.len().saturating_sub(8);
                o.bytes(self.rest.get(..keep).ok_or_else(too_big)?);
                o.u32(w);
                o.u32(h);
            }
        }
        o.close(at)
    }
}

/// A time field of 8 bytes when `wide`, else 4.
fn time(o: &mut Out, t: u64, wide: bool) -> Result<(), Error> {
    if wide {
        o.u64(t);
    } else {
        o.u32(u32::try_from(t).map_err(|_| too_big())?);
    }
    Ok(())
}

/// The video `trun` `data_offset` and the `moof` + `mdat` size of a fragment of `n` video
/// samples, `audio` bytes of audio `traf` boxes and `data` sample bytes in all.
/// `Unsupported("fragment size")` from 2^31 bytes.
fn fragment_size(n: usize, audio: u64, data: u64) -> Result<(u32, u32), Error> {
    const BIG: Error = Error::Unsupported("fragment size");
    let offset = u64::try_from(n)
        .ok()
        .and_then(|n| n.checked_mul(RECORD))
        .and_then(|r| r.checked_add(DATA_FIXED))
        .and_then(|r| r.checked_add(audio))
        .ok_or(BIG)?;
    let total = offset.checked_add(data).ok_or(BIG)?;
    if total > FRAGMENT_MAX {
        return Err(BIG);
    }
    Ok((
        u32::try_from(offset).map_err(|_| BIG)?,
        u32::try_from(total).map_err(|_| BIG)?,
    ))
}

/// The `sidx` `earliest_presentation_time` of the first fragment, after the edit list (ISO/IEC
/// 14496-12 8.6.6): `max(0, cts - media_time) + (2 * empty * ts + mvhd_ts) / (2 * mvhd_ts)`
/// (`empty * ts / mvhd_ts` rounded half up), where `cts` is the least composition time of the
/// fragment, `media_time` that of the first edit that is not empty and `empty` the sum of the
/// empty edits before it, in the `mvhd` timescale. Without edits it is `cts`. The second value
/// is the media time the clamp cut off, `max(0, media_time - cts)`, which the first reference's
/// `subsegment_duration` loses so that both stay on one timeline.
fn earliest(cts: u64, edits: &[Edit], ts: u32, mvhd_ts: u32) -> Result<(u64, u64), Error> {
    let mut empty: u128 = 0;
    let mut media_time: i128 = 0;
    for e in edits {
        if e.media_time == -1 {
            empty = empty
                .checked_add(u128::from(e.segment_duration))
                .ok_or(TIMING)?;
        } else {
            media_time = i128::from(e.media_time);
            break;
        }
    }
    let shown = i128::from(cts).checked_sub(media_time).ok_or(TIMING)?;
    let pre = u64::try_from(shown.min(0).unsigned_abs()).map_err(|_| TIMING)?;
    let shown = u128::try_from(shown.max(0)).map_err(|_| TIMING)?;
    let mvhd_ts = u128::from(mvhd_ts);
    let lead = empty
        .checked_mul(u128::from(ts))
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(mvhd_ts))
        .and_then(|n| n.checked_div(mvhd_ts.checked_mul(2)?))
        .ok_or(TIMING)?;
    let ept = shown
        .checked_add(lead)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or(TIMING)?;
    Ok((ept, pre))
}

/// The `tkhd` duration in the `mvhd` timescale of a track whose media runs from decode time
/// `start` to `end`: the sum of the edits, where an edit with `segment_duration` 0 and a
/// `media_time` of 0 or more runs from `media_time` to `end`; without edits, `end - start`.
/// Media times are converted to the `mvhd` timescale rounded up.
fn track_duration(
    edits: &[Edit],
    start: u64,
    end: u64,
    ts: u32,
    mvhd_ts: u32,
) -> Result<u64, Error> {
    let up = |media: u64| {
        let ts = u128::from(ts);
        u128::from(media)
            .checked_mul(u128::from(mvhd_ts))
            .and_then(|n| n.checked_add(ts.checked_sub(1)?))
            .and_then(|n| n.checked_div(ts))
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(TIMING)
    };
    if edits.is_empty() {
        return up(end.saturating_sub(start));
    }
    edits.iter().try_fold(0u64, |a, e| {
        let d = match (e.segment_duration, u64::try_from(e.media_time)) {
            (0, Ok(from)) => up(end.saturating_sub(from))?,
            (d, _) => d,
        };
        a.checked_add(d).ok_or(TIMING)
    })
}

/// What `btrt` needs: the largest sample, the bytes of all samples and the most bytes in a 1 s
/// window `(p - ts, p]` ending at a sample.
#[derive(Default)]
struct Rates {
    largest: u32,
    total: u64,
    window: VecDeque<(u64, u32)>,
    in_window: u64,
    peak: u64,
}

impl Rates {
    /// Adds a sample of `size` bytes at presentation time `pts` (non-decreasing).
    fn add(&mut self, budget: &Budget<'_>, pts: u64, size: u32, ts: u32) -> Result<(), Error> {
        while let Some(&(p, s)) = self.window.front() {
            if p.saturating_add(u64::from(ts)) > pts {
                break;
            }
            self.window.pop_front();
            self.in_window = self.in_window.saturating_sub(u64::from(s));
        }
        if self.window.len() == self.window.capacity() {
            let add = self.window.capacity().max(4);
            budget.charge(
                add.checked_mul(size_of::<(u64, u32)>())
                    .ok_or_else(too_big)?,
            )?;
            self.window
                .try_reserve_exact(add)
                .map_err(|_| Error::OutOfMemory)?;
        }
        self.window.push_back((pts, size));
        self.in_window = self.in_window.checked_add(u64::from(size)).ok_or(BITRATE)?;
        self.peak = self.peak.max(self.in_window);
        self.largest = self.largest.max(size);
        self.total = self.total.checked_add(u64::from(size)).ok_or(BITRATE)?;
        Ok(())
    }

    /// `bufferSizeDB`, `maxBitrate` and `avgBitrate` for a track of `media` ticks.
    fn btrt(&self, media: u64, ts: u32) -> Result<[u32; 3], Error> {
        let max = self
            .peak
            .checked_mul(8)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(BITRATE)?;
        let avg = if media == 0 {
            0
        } else {
            let media = u128::from(media);
            u128::from(self.total)
                .checked_mul(8)
                .and_then(|n| n.checked_mul(u128::from(ts)))
                .and_then(|n| n.checked_add(media.checked_sub(1)?))
                .and_then(|n| n.checked_div(media))
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(BITRATE)?
        };
        Ok([self.largest, max, avg])
    }
}

/// Room for `n` more items in `v`, the new capacity charged first (at least doubling).
fn reserve<T>(budget: &Budget<'_>, v: &mut Vec<T>, n: usize) -> Result<(), Error> {
    let need = v.len().checked_add(n).ok_or_else(too_big)?;
    if need <= v.capacity() {
        return Ok(());
    }
    let cap = need.max(v.capacity().saturating_mul(2));
    let bytes = cap
        .saturating_sub(v.capacity())
        .checked_mul(size_of::<T>())
        .ok_or_else(too_big)?;
    budget.charge(bytes)?;
    v.try_reserve_exact(cap.saturating_sub(v.len()))
        .map_err(|_| Error::OutOfMemory)
}

/// Drops `v` and gives back its charge.
fn free<T>(budget: &Budget<'_>, v: &mut Vec<T>) {
    budget.release(v.capacity().saturating_mul(size_of::<T>()));
    *v = Vec::new();
}

/// One `trun` record.
#[derive(Clone, Copy)]
struct Rec {
    duration: u32,
    size: u32,
    flags: u32,
}

/// The state of one copied audio track.
struct Audio<'a> {
    t: &'a CopiedTrack,
    /// The `mdhd` timescale.
    ts: u32,
    next_dts: u64,
    frag_dts: u64,
    recs: Vec<Rec>,
    data: Vec<u8>,
    /// Per `sbgp` of the source: the run and how many of its samples are written.
    at: Vec<(usize, u32)>,
}

/// The bytes of an audio `traf` of `n` samples and `sbgp` bytes of `sbgp` boxes; 0 for no sample.
fn audio_traf_len(n: usize, sbgp: u64) -> Result<u64, Error> {
    if n == 0 {
        return Ok(0);
    }
    u64::try_from(n)
        .ok()
        .and_then(|n| n.checked_mul(RECORD))
        .and_then(|r| r.checked_add(AUDIO_TRAF))
        .and_then(|r| r.checked_add(sbgp))
        .ok_or(Error::Unsupported("fragment size"))
}

impl Audio<'_> {
    /// The most bytes of the `sbgp` boxes of `n` samples: one run each.
    fn sbgp_bound(&self, n: usize) -> Result<u64, Error> {
        u64::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(8))
            .and_then(|r| r.checked_add(SBGP_HEAD))
            .and_then(|r| r.checked_mul(u64::try_from(self.t.groups.len()).ok()?))
            .ok_or(Error::Unsupported("fragment size"))
    }

    /// The most bytes of the `traf` of `n` samples.
    fn traf_bound(&self, n: usize) -> Result<u64, Error> {
        audio_traf_len(n, self.sbgp_bound(n)?)
    }

    /// The exact bytes of the `sbgp` boxes of the open fragment.
    fn sbgp_len(&self) -> Result<u64, Error> {
        let n = u64::try_from(self.recs.len()).map_err(|_| too_big())?;
        let mut len: u64 = 0;
        for (g, &at) in self.t.groups.iter().zip(&self.at) {
            let mut runs: u64 = 0;
            runs_from(&g.runs, at, n, |_, _| runs = runs.saturating_add(1));
            if runs > 0 {
                let head = if g.param.is_some() { 24 } else { 20 };
                len = runs
                    .checked_mul(8)
                    .and_then(|r| r.checked_add(head))
                    .and_then(|r| r.checked_add(len))
                    .ok_or(Error::Unsupported("fragment size"))?;
            }
        }
        Ok(len)
    }
}

/// The writer of a fragmented MP4 file with one `av01` track and the audio tracks copied from
/// the source ([`CopiedTrack`]) (ISO/IEC 14496-12 8.8, AV1-ISOBMFF). Samples go into the open
/// fragment ([`push`](Self::push)); [`cut`](Self::cut) writes it to the body sink as `moof` +
/// `mdat`; [`finish`](Self::finish) writes the last one and returns the head: `ftyp`, `moov` and `sidx`. The file is the head, then the body. The
/// writer never seeks and reads nothing twice: fragments use `default-base-is-moof`, so the
/// body holds no absolute offset, and `sidx` comes right before the first `moof`.
///
/// It holds the open fragment (records and sample bytes), 8 bytes per written fragment, the
/// samples of the last second (for `btrt`) and fixed counters, all charged to `max_alloc`. After
/// any `Err` the writer is spent: every later call returns `Malformed("writer")`.
///
/// # Example
///
/// ```
/// use std::sync::atomic::AtomicBool;
/// use isobmff::{
///     Av1Track, Limits, MovieSpec, MovieWriter, Nclx, TrackHeader, WriteSample, video_flags,
/// };
///
/// # let mvhd = [&[0u8; 12][..], &600u32.to_be_bytes(), &[0; 84]].concat();
/// # let tkhd = [&[0u8, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1][..], &[0; 68]].concat();
/// # let mdhd = [&[0u8; 12][..], &600u32.to_be_bytes(), &[0; 8]].concat();
/// # let hdlr = [&[0u8, 0, 0, 33, b'h', b'd', b'l', b'r'][..], &[0; 8], b"vide", &[0; 13]].concat();
/// // `mvhd`, `tkhd`, `mdhd` and `hdlr` come from the source (`Movie::mvhd`, `Track::tkhd`, ...).
/// let spec = MovieSpec {
///     mvhd: &mvhd,
///     video: Av1Track {
///         header: TrackHeader { tkhd: &tkhd, mdhd: &mdhd, hdlr: &hdlr, edits: &[], start: 0 },
///         width: 64 << 16,
///         height: 48 << 16,
///         entry_width: 64,
///         entry_height: 48,
///         av1c: &[0x81, 0x00, 0x0c, 0x00],
///         colr: Nclx { primaries: 1, transfer: 1, matrix: 1, full_range: false },
///         pasp: None,
///         mdcv: None,
///         clli: None,
///         amve: None,
///         dvvc: None,
///         clap: None,
///         tapt: None,
///     },
///     audio: &[],
///     raw: None,
/// };
/// let cancel = AtomicBool::new(false);
/// let mut w = MovieWriter::new(Vec::new(), &spec, &Limits::default(), &cancel)?;
/// let key = WriteSample { duration: 20, cto: 0, flags: video_flags(true, true, false) };
/// let inter = WriteSample { duration: 20, cto: 0, flags: video_flags(false, false, false) };
/// w.push(1, key, &[0x12, 0x00])?;
/// w.push(1, inter, &[0x32, 0x00])?;
/// w.cut()?;
/// w.push(1, key, &[0x12, 0x00])?;
/// let (head, body) = w.finish()?;
/// let file = [head, body].concat();
/// let movie = isobmff::parse_movie(&file, &Limits::default(), &cancel)?;
/// assert!(movie.fragmented);
/// assert_eq!(movie.tracks[0].sample_count, 3);
/// # Ok::<(), isobmff::Error>(())
/// ```
pub struct MovieWriter<'a, W> {
    body: W,
    spec: &'a MovieSpec<'a>,
    budget: Budget<'a>,
    max_fragments: usize,
    track_id: u32,
    /// The video `mdhd` timescale.
    ts: u32,
    mvhd_ts: u32,
    /// The decode time of the next sample.
    next_dts: u64,
    /// The decode time of the first sample of the open fragment.
    frag_dts: u64,
    /// The sum of the durations of the open fragment.
    frag_duration: u64,
    recs: Vec<Rec>,
    data: Vec<u8>,
    /// One per written fragment: `referenced_size`, `subsegment_duration`.
    refs: Vec<(u32, u32)>,
    rates: Rates,
    audio: Vec<Audio<'a>>,
    /// (track id, position in `audio`), sorted.
    audio_ids: Vec<(u32, usize)>,
    /// The sum of [`Audio::traf_bound`] and of the sample bytes of the open fragment.
    audio_trafs: u64,
    audio_bytes: u64,
    /// A `traf` with an `sbgp` was written: the head gets `FTYP_GROUPS`.
    groups_written: bool,
    spent: bool,
}

impl<'a, W: Write> MovieWriter<'a, W> {
    /// A writer of the track that `spec` describes, whose fragments go to `body`. The headers of
    /// `spec` are checked here; the head is built by [`finish`](Self::finish).
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] for a header that is not version 0 or 1 or not of its size (`"mvhd"`,
    /// `"tkhd"`, `"mdhd"`), a track id of 0 (`"tkhd"`), an `hdlr` that is not one whole box of
    /// handler `vide` or `pict` (`"hdlr"`), an `av1C` payload shorter than 4 bytes or not
    /// starting with `0x81` (`"av1C"`), an entry width or height of 0 (`"av01"`), and a `pasp`,
    /// `mdcv`, `clli`, `amve` or `dvvC` that is not one whole box of its type (its name), an
    /// audio track id equal to the video's or another audio track's (`"track id"`), a `tref` of
    /// a written track with an id other than 0 that is not the id of a written track
    /// (`"tref id"`), a `tref` that is not whole (`"tref"`);
    /// [`Error::Unsupported`] `timing` for a timescale of 0 or a `start` past `i64::MAX` (video
    /// or audio); [`Error::LimitExceeded`] `Alloc`; [`Error::Cancelled`].
    pub fn new(
        body: W,
        spec: &'a MovieSpec<'a>,
        limits: &Limits,
        cancel: &'a AtomicBool,
    ) -> Result<Self, Error> {
        let budget = Budget::new(limits, cancel);
        budget.check_cancel()?;
        let v = &spec.video;
        let h = &v.header;
        let mvhd_ts = be32(time_box(b"mvhd", "mvhd", spec.mvhd, 4, 80)?.mid);
        let tkhd = time_box(b"tkhd", "tkhd", h.tkhd, 8, 60)?;
        let ts = be32(time_box(b"mdhd", "mdhd", h.mdhd, 4, 4)?.mid);
        let track_id = be32(tkhd.mid);
        if track_id == 0 {
            return Err(Error::Malformed("tkhd"));
        }
        check_box(b"hdlr", h.hdlr, "hdlr")?;
        if !matches!(h.hdlr.get(16..20), Some(b"vide" | b"pict")) {
            return Err(Error::Malformed("hdlr"));
        }
        check_av1c(v.av1c)?;
        if v.entry_width == 0 || v.entry_height == 0 {
            return Err(Error::Malformed("av01"));
        }
        for (kind, b, what) in [
            (b"pasp", v.pasp, "pasp"),
            (b"mdcv", v.mdcv, "mdcv"),
            (b"clli", v.clli, "clli"),
            (b"amve", v.amve, "amve"),
            (b"dvvC", v.dvvc, "dvvC"),
        ] {
            if let Some(b) = b {
                check_box(kind, b, what)?;
            }
        }
        if ts == 0 || mvhd_ts == 0 || i64::try_from(h.start).is_err() {
            return Err(TIMING);
        }
        let mut audio: Vec<Audio<'a>> = budget.vec(spec.audio.len())?;
        let mut audio_ids: Vec<(u32, usize)> = budget.vec(spec.audio.len())?;
        audio_ids.extend(spec.audio.iter().enumerate().map(|(k, t)| (t.id, k)));
        audio_ids.sort_unstable();
        if audio_ids
            .windows(2)
            .any(|w| matches!(w, [a, b] if a.0 == b.0))
        {
            return Err(Error::Malformed("track id"));
        }
        for t in spec.audio {
            if t.id == track_id {
                return Err(Error::Malformed("track id"));
            }
            let ts = be32(time_box(b"mdhd", "mdhd", &t.mdhd, 4, 4)?.mid);
            if ts == 0 || i64::try_from(t.start).is_err() {
                return Err(TIMING);
            }
            let mut at = budget.vec(t.groups.len())?;
            at.resize(t.groups.len(), (0, 0));
            audio.push(Audio {
                t,
                ts,
                next_dts: t.start,
                frag_dts: t.start,
                recs: Vec::new(),
                data: Vec::new(),
                at,
            });
        }
        if let Some(r) = spec.raw {
            let mut ids: Vec<u32> = budget.vec(audio.len().saturating_add(1))?;
            ids.push(track_id);
            ids.extend(audio.iter().map(|a| a.t.id));
            ids.sort_unstable();
            for (id, b) in &r.trefs {
                if !b.is_empty() && ids.binary_search(id).is_ok() && !tref_known(&budget, b, &ids)?
                {
                    return Err(Error::Malformed("tref id"));
                }
            }
            free(&budget, &mut ids);
        }
        Ok(Self {
            body,
            spec,
            budget,
            max_fragments: limits.max_fragments.min(MAX_REFS),
            track_id,
            ts,
            mvhd_ts,
            next_dts: h.start,
            frag_dts: h.start,
            frag_duration: 0,
            recs: Vec::new(),
            data: Vec::new(),
            refs: Vec::new(),
            rates: Rates::default(),
            audio,
            audio_ids,
            audio_trafs: 0,
            audio_bytes: 0,
            groups_written: false,
            spent: false,
        })
    }

    /// Runs `f` unless the writer is spent; an `Err` spends it.
    fn guard<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.spent {
            return Err(Error::Malformed("writer"));
        }
        let r = f(self);
        if r.is_err() {
            self.spent = true;
        }
        r
    }

    /// Adds one sample of track `track_id` (the `tkhd` track id of the video or of an audio
    /// track of the spec) to the open fragment. `data` is copied. The caller knows the duration
    /// of a sample when the next one is known; the last one's may be 0. An audio sample takes
    /// any flags ([`WriteSample::copy`]) and a `cto` of 0.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`]: `"track id"` for another track, `"sample"` for empty `data`,
    /// `"sample flags"` for flags [`video_flags`] does not make or a sync sample that is not
    /// intra, `"composition offset"` for a `cto` other than 0 (AV1-ISOBMFF 2.4), `"fragment
    /// start"` for a first sample of a fragment that is not sync, `"writer"` when spent;
    /// [`Error::Unsupported`] `"fragment size"` when the fragment would reach 2^31 bytes,
    /// `"fragment duration"` when its duration would pass `u32::MAX`, `"timing"` when the decode
    /// time would pass `i64::MAX`, `"bitrate"` for a `btrt` sum that overflows, `"composition
    /// offset"` for an audio `cto` other than 0;
    /// [`Error::LimitExceeded`] `Alloc`; [`Error::OutOfMemory`]; [`Error::Cancelled`].
    pub fn push(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error> {
        self.guard(|w| w.push_inner(track_id, s, data))
    }

    fn push_inner(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error> {
        self.budget.check_cancel()?;
        if track_id != self.track_id {
            return self.push_audio(track_id, s, data);
        }
        if data.is_empty() {
            return Err(Error::Malformed("sample"));
        }
        check_flags(s.flags)?;
        if s.cto != 0 {
            return Err(Error::Malformed("composition offset"));
        }
        if self.recs.is_empty() && s.flags & NON_SYNC != 0 {
            return Err(Error::Malformed("fragment start"));
        }
        let len = u64::try_from(data.len()).map_err(|_| too_big())?;
        self.check_size(1, None, len)?;
        let size = u32::try_from(data.len()).map_err(|_| Error::Unsupported("fragment size"))?;
        let frag_duration = self
            .frag_duration
            .checked_add(u64::from(s.duration))
            .filter(|&d| d <= u64::from(u32::MAX))
            .ok_or(Error::Unsupported("fragment duration"))?;
        let next = self
            .next_dts
            .checked_add(u64::from(s.duration))
            .filter(|&t| i64::try_from(t).is_ok())
            .ok_or(TIMING)?;
        self.rates.add(&self.budget, self.next_dts, size, self.ts)?;
        reserve(&self.budget, &mut self.recs, 1)?;
        reserve(&self.budget, &mut self.data, data.len())?;
        self.recs.push(Rec {
            duration: s.duration,
            size,
            flags: s.flags,
        });
        self.data.extend_from_slice(data);
        self.frag_duration = frag_duration;
        self.next_dts = next;
        Ok(())
    }

    fn push_audio(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error> {
        let k = self
            .audio_ids
            .binary_search_by_key(&track_id, |e| e.0)
            .ok()
            .and_then(|i| self.audio_ids.get(i))
            .map(|e| e.1)
            .ok_or(Error::Malformed("track id"))?;
        if data.is_empty() {
            return Err(Error::Malformed("sample"));
        }
        if s.cto != 0 {
            return Err(Error::Unsupported("composition offset"));
        }
        let len = u64::try_from(data.len()).map_err(|_| too_big())?;
        let trafs = self.check_size(0, Some(k), len)?;
        let size = u32::try_from(data.len()).map_err(|_| Error::Unsupported("fragment size"))?;
        let a = self.audio.get_mut(k).ok_or(Error::Malformed("track id"))?;
        let next = a
            .next_dts
            .checked_add(u64::from(s.duration))
            .filter(|&t| i64::try_from(t).is_ok())
            .ok_or(TIMING)?;
        reserve(&self.budget, &mut a.recs, 1)?;
        reserve(&self.budget, &mut a.data, data.len())?;
        a.recs.push(Rec {
            duration: s.duration,
            size,
            flags: s.flags,
        });
        a.data.extend_from_slice(data);
        a.next_dts = next;
        self.audio_trafs = trafs;
        self.audio_bytes = self.audio_bytes.saturating_add(len);
        Ok(())
    }

    /// Checks that the open fragment with `video` more video samples, one more sample of audio
    /// track `audio` (an index) and `len` more bytes stays under 2^31 bytes, each `sbgp` counted
    /// at its largest. Returns the audio `traf` bound with that sample.
    fn check_size(&self, video: usize, audio: Option<usize>, len: u64) -> Result<u64, Error> {
        let mut trafs = self.audio_trafs;
        if let Some(a) = audio.and_then(|k| self.audio.get(k)) {
            let n = a.recs.len();
            trafs = trafs
                .checked_sub(a.traf_bound(n)?)
                .and_then(|t| t.checked_add(a.traf_bound(n.saturating_add(1)).ok()?))
                .ok_or_else(too_big)?;
        }
        let data = u64::try_from(self.data.len())
            .ok()
            .and_then(|n| n.checked_add(len))
            .and_then(|n| n.checked_add(self.audio_bytes))
            .ok_or_else(too_big)?;
        fragment_size(self.recs.len().saturating_add(video), trafs, data).map(|_| trafs)
    }

    /// Writes the open fragment to the body sink: `moof` (`mfhd`, the video `traf` with `tfhd`,
    /// `tfdt` and `trun`, then one `traf` per audio track with samples, which adds an `sbgp` per
    /// grouping type of the source), then `mdat`. Its first video sample is sync (checked by
    /// `push`); it must have one.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] `"fragment"` when the fragment has no sample, `"writer"` when spent;
    /// [`Error::LimitExceeded`] `Fragments` past `min(max_fragments, 65 535)` fragments, `Alloc`;
    /// [`Error::Io`] when the sink fails; [`Error::OutOfMemory`]; [`Error::Cancelled`].
    pub fn cut(&mut self) -> Result<(), Error> {
        self.guard(Self::cut_inner)
    }

    fn cut_inner(&mut self) -> Result<(), Error> {
        self.budget.check_cancel()?;
        if self.recs.is_empty() {
            return Err(Error::Malformed("fragment"));
        }
        if self.refs.len() >= self.max_fragments {
            return Err(Error::LimitExceeded(Limit::Fragments));
        }
        let held = u64::try_from(self.data.len()).map_err(|_| too_big())?;
        let mut trafs: u64 = 0;
        let mut data = held;
        for a in &self.audio {
            trafs = trafs
                .checked_add(audio_traf_len(a.recs.len(), a.sbgp_len()?)?)
                .ok_or_else(too_big)?;
            data = u64::try_from(a.data.len())
                .ok()
                .and_then(|n| n.checked_add(data))
                .ok_or_else(too_big)?;
        }
        let (offset, total) = fragment_size(self.recs.len(), trafs, data)?;
        let sequence = self
            .refs
            .len()
            .checked_add(1)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(too_big)?;
        let cap = usize::try_from(offset).map_err(|_| too_big())?;
        self.budget.charge(cap)?;
        let mut o = Out::with_cap(cap)?;
        let moof = o.open(b"moof");
        let at = o.full(b"mfhd", 0);
        o.u32(sequence);
        o.close(at)?;
        let traf = o.open(b"traf");
        let at = o.open(b"tfhd");
        o.u32(TFHD_WORD);
        o.u32(self.track_id);
        o.close(at)?;
        let at = o.full(b"tfdt", 1);
        o.u64(self.frag_dts);
        o.close(at)?;
        let at = o.open(b"trun");
        o.u32(TRUN_WORD);
        o.u32(u32::try_from(self.recs.len()).map_err(|_| too_big())?);
        o.u32(offset);
        for r in &self.recs {
            o.u32(r.duration);
            o.u32(r.size);
            o.u32(r.flags);
        }
        o.close(at)?;
        o.close(traf)?;
        // Each audio track's data follows the data before it in `mdat`.
        let mut at_data = u64::from(offset).checked_add(held).ok_or_else(too_big)?;
        for a in &mut self.audio {
            if a.recs.is_empty() {
                continue;
            }
            let traf = o.open(b"traf");
            let at = o.open(b"tfhd");
            o.u32(TFHD_WORD);
            o.u32(a.t.id);
            o.close(at)?;
            let at = o.full(b"tfdt", 1);
            o.u64(a.frag_dts);
            o.close(at)?;
            let at = o.open(b"trun");
            o.u32(TRUN_WORD);
            o.u32(u32::try_from(a.recs.len()).map_err(|_| too_big())?);
            o.u32(u32::try_from(at_data).map_err(|_| Error::Unsupported("fragment size"))?);
            for r in &a.recs {
                o.u32(r.duration);
                o.u32(r.size);
                o.u32(r.flags);
            }
            o.close(at)?;
            let n = u64::try_from(a.recs.len()).map_err(|_| too_big())?;
            for (g, cursor) in a.t.groups.iter().zip(a.at.iter_mut()) {
                let mut runs: u32 = 0;
                runs_from(&g.runs, *cursor, n, |_, _| runs = runs.saturating_add(1));
                if runs == 0 {
                    continue;
                }
                let at = o.full(b"sbgp", u8::from(g.param.is_some()));
                o.bytes(&g.kind);
                if let Some(p) = g.param {
                    o.u32(p);
                }
                o.u32(runs);
                *cursor = runs_from(&g.runs, *cursor, n, |count, index| {
                    o.u32(count);
                    o.u32(index);
                });
                o.close(at)?;
                self.groups_written = true;
            }
            o.close(traf)?;
            at_data = u64::try_from(a.data.len())
                .ok()
                .and_then(|n| n.checked_add(at_data))
                .ok_or_else(too_big)?;
        }
        o.close(moof)?;
        o.u32(total.saturating_sub(offset).saturating_add(8));
        o.bytes(b"mdat");
        self.body.write_all(&o.0).map_err(io)?;
        self.body.write_all(&self.data).map_err(io)?;
        for a in &self.audio {
            self.body.write_all(&a.data).map_err(io)?;
        }
        self.budget.release(cap);
        let duration = u32::try_from(self.frag_duration)
            .map_err(|_| Error::Unsupported("fragment duration"))?;
        reserve(&self.budget, &mut self.refs, 1)?;
        self.refs.push((total, duration));
        free(&self.budget, &mut self.recs);
        free(&self.budget, &mut self.data);
        for a in &mut self.audio {
            free(&self.budget, &mut a.recs);
            free(&self.budget, &mut a.data);
            a.frag_dts = a.next_dts;
        }
        self.audio_trafs = 0;
        self.audio_bytes = 0;
        self.frag_dts = self.next_dts;
        self.frag_duration = 0;
        Ok(())
    }

    /// Writes the open fragment (if it has samples), flushes the sink and returns the head
    /// (`ftyp`, `moov`, `sidx`) and the sink. The layout is in `docs/fmp4-writer.md`.
    ///
    /// # Errors
    ///
    /// Those of [`cut`](Self::cut); [`Error::Malformed`] `"no samples"` when no sample was
    /// pushed; [`Error::Unsupported`] `"timing"` for a duration or `sidx` time that does not fit
    /// 64 bits, `"bitrate"` for a `btrt` value past `u32::MAX`; [`Error::LimitExceeded`]
    /// `Alloc` for the head.
    pub fn finish(mut self) -> Result<(Vec<u8>, W), Error> {
        self.guard(|w| {
            w.budget.check_cancel()?;
            if !w.recs.is_empty() || w.audio.iter().any(|a| !a.recs.is_empty()) {
                w.cut_inner()?;
            }
            if w.refs.is_empty() {
                return Err(Error::Malformed("no samples"));
            }
            w.body.flush().map_err(io)
        })?;
        let head = self.head()?;
        Ok((head, self.body))
    }

    fn head(&self) -> Result<Vec<u8>, Error> {
        let v = &self.spec.video;
        let h = &v.header;
        let mvhd = time_box(b"mvhd", "mvhd", self.spec.mvhd, 4, 80)?;
        let tkhd = time_box(b"tkhd", "tkhd", h.tkhd, 8, 60)?;
        let mdhd = time_box(b"mdhd", "mdhd", h.mdhd, 4, 4)?;
        let media = self.next_dts.saturating_sub(h.start);
        let track = track_duration(h.edits, h.start, self.next_dts, self.ts, self.mvhd_ts)?;
        let (ept, pre) = earliest(h.start, h.edits, self.ts, self.mvhd_ts)?;
        let btrt = self.rates.btrt(media, self.ts)?;
        let mut longest = track;
        for a in &self.audio {
            longest = longest.max(self.audio_duration(a)?);
        }

        let mut cap = HEAD_FIXED;
        for b in [self.spec.mvhd, h.tkhd, h.mdhd, h.hdlr, v.av1c]
            .into_iter()
            .chain(
                [v.pasp, v.mdcv, v.clli, v.amve, v.dvvc]
                    .into_iter()
                    .flatten(),
            )
        {
            cap = cap.checked_add(b.len()).ok_or_else(too_big)?;
        }
        cap = h
            .edits
            .len()
            .checked_mul(20)
            .and_then(|n| n.checked_add(cap))
            .and_then(|n| n.checked_add(self.refs.len().checked_mul(12)?))
            .ok_or_else(too_big)?;
        for a in &self.audio {
            let t = a.t;
            for b in [&t.tkhd, &t.mdhd, &t.hdlr, &t.entry, &t.sgpd]
                .into_iter()
                .chain(t.mhd.as_ref())
            {
                cap = cap.checked_add(b.len()).ok_or_else(too_big)?;
            }
            cap = cap.checked_add(HEAD_FIXED).ok_or_else(too_big)?;
        }
        let raw = self.spec.raw;
        if let Some(r) = raw {
            for b in [&r.top, &r.moov]
                .into_iter()
                .chain(r.traks.iter().map(|(_, b)| b))
                .chain(r.trefs.iter().map(|(_, b)| b))
            {
                cap = cap.checked_add(b.len()).ok_or_else(too_big)?;
            }
        }
        self.budget.charge(cap)?;
        let mut o = Out::with_cap(cap)?;

        if self.groups_written {
            o.bytes(&FTYP_GROUPS);
        } else {
            o.bytes(&FTYP);
        }
        if let Some(r) = raw {
            o.bytes(&r.top);
        }
        let moov = o.open(b"moov");
        mvhd.write(&mut o, longest, None)?;
        let trak = o.open(b"trak");
        tkhd.write(&mut o, track, Some((v.width, v.height)))?;
        if let Some(t) = &v.tapt {
            t.write(&mut o)?;
        }
        if !h.edits.is_empty() {
            edts(&mut o, h.edits)?;
        }
        o.bytes(raw.map(|r| r.tref(self.track_id)).unwrap_or_default());
        let mdia = o.open(b"mdia");
        mdhd.write(&mut o, media, None)?;
        o.bytes(h.hdlr);
        let minf = o.open(b"minf");
        let at = o.open(b"vmhd");
        o.u32(1);
        o.bytes(&[0; 8]);
        o.close(at)?;
        dinf(&mut o)?;
        let stbl = o.open(b"stbl");
        let stsd = o.full(b"stsd", 0);
        o.u32(1);
        self.entry(&mut o, btrt)?;
        o.close(stsd)?;
        empty_tables(&mut o)?;
        o.close(stbl)?;
        o.close(minf)?;
        o.close(mdia)?;
        o.bytes(raw.map(|r| r.trak(self.track_id)).unwrap_or_default());
        o.close(trak)?;
        for a in &self.audio {
            self.audio_trak(&mut o, a)?;
        }
        let mvex = o.open(b"mvex");
        let wide = longest >= u64::from(u32::MAX);
        let at = o.full(b"mehd", u8::from(wide));
        time(&mut o, longest, wide)?;
        o.close(at)?;
        for id in std::iter::once(self.track_id).chain(self.audio.iter().map(|a| a.t.id)) {
            let at = o.full(b"trex", 0);
            o.u32(id);
            o.u32(1);
            o.bytes(&[0; 12]);
            o.close(at)?;
        }
        o.close(mvex)?;
        if let Some(r) = raw {
            o.bytes(&r.moov);
        }
        o.close(moov)?;

        let wide = ept > u64::from(u32::MAX);
        let at = o.full(b"sidx", u8::from(wide));
        o.u32(self.track_id);
        o.u32(self.ts);
        time(&mut o, ept, wide)?;
        time(&mut o, 0, wide)?;
        o.u16(0);
        o.u16(u16::try_from(self.refs.len()).map_err(|_| Error::LimitExceeded(Limit::Fragments))?);
        // The media before the first edit is not on the presentation timeline: it comes off the
        // first references, carried forward when it is longer than one fragment.
        let mut rem = pre;
        for &(size, duration) in &self.refs {
            o.u32(size);
            let cut = u64::from(duration).min(rem);
            rem = rem.saturating_sub(cut);
            o.u32(u32::try_from(u64::from(duration).saturating_sub(cut)).unwrap_or(0));
            o.u32(SAP1);
        }
        o.close(at)?;
        Ok(o.0)
    }

    /// The `tkhd` duration of an audio track: the sum of its edits (an empty edit counts its own
    /// length), from the offset edit's `media_time` (or without one from the first decode time)
    /// to the end of the media, rounded up.
    fn audio_duration(&self, a: &Audio<'_>) -> Result<u64, Error> {
        track_duration(&a.t.edits, a.t.start, a.next_dts, a.ts, self.mvhd_ts)
    }

    /// The `trak` of a copied track: `tkhd` and `mdhd` with new durations, the edits, `hdlr`,
    /// the source media header (`smhd` for audio), `dinf`, then `stbl` with the entry, empty
    /// tables and the `sgpd` boxes.
    fn audio_trak(&self, o: &mut Out, a: &Audio<'_>) -> Result<(), Error> {
        let t = a.t;
        let trak = o.open(b"trak");
        time_box(b"tkhd", "tkhd", &t.tkhd, 8, 60)?.write(o, self.audio_duration(a)?, None)?;
        if !t.edits.is_empty() {
            edts(o, &t.edits)?;
        }
        o.bytes(self.spec.raw.map(|r| r.tref(t.id)).unwrap_or_default());
        let mdia = o.open(b"mdia");
        let media = a.next_dts.saturating_sub(t.start);
        time_box(b"mdhd", "mdhd", &t.mdhd, 4, 4)?.write(o, media, None)?;
        o.bytes(&t.hdlr);
        let minf = o.open(b"minf");
        if let Some(b) = &t.mhd {
            o.bytes(b);
        } else {
            // `smhd` (ISO/IEC 14496-12 12.2.2): balance, reserved.
            let at = o.full(b"smhd", 0);
            o.bytes(&t.balance);
            o.u16(0);
            o.close(at)?;
        }
        dinf(o)?;
        let stbl = o.open(b"stbl");
        let stsd = o.full(b"stsd", 0);
        o.u32(1);
        o.bytes(&t.entry);
        o.close(stsd)?;
        empty_tables(o)?;
        o.bytes(&t.sgpd);
        o.close(stbl)?;
        o.close(minf)?;
        o.close(mdia)?;
        o.bytes(self.spec.raw.map(|r| r.trak(t.id)).unwrap_or_default());
        o.close(trak)
    }

    /// The `av01` sample entry (AV1-ISOBMFF 2.2.4): the 78 fixed bytes, then `av1C`, `dvvC`
    /// (next to `av1C`, as Dolby's ISO-BMFF specification places it), `colr`, `clli`, `mdcv`,
    /// `amve`, `pasp`, `clap` and `btrt`.
    fn entry(&self, o: &mut Out, btrt: [u32; 3]) -> Result<(), Error> {
        let v = &self.spec.video;
        let at = o.open(b"av01");
        o.bytes(&[0; 6]);
        o.u16(1); // data_reference_index
        o.bytes(&[0; 16]);
        o.u16(v.entry_width);
        o.u16(v.entry_height);
        o.u32(0x0048_0000); // 72 dpi
        o.u32(0x0048_0000);
        o.u32(0);
        o.u16(1); // frame_count
        o.u8(10); // compressorname: length, then 31 bytes
        o.bytes(b"AOM Coding");
        o.bytes(&[0; 21]);
        o.u16(0x0018); // depth
        o.u16(0xFFFF); // pre_defined -1
        let c = o.open(b"av1C");
        o.bytes(v.av1c);
        o.close(c)?;
        if let Some(b) = v.dvvc {
            o.bytes(b);
        }
        o.bytes(&colr_nclx(v.colr)?);
        for b in [v.clli, v.mdcv, v.amve, v.pasp].into_iter().flatten() {
            o.bytes(b);
        }
        if let Some(c) = v.clap {
            let a = o.open(b"clap");
            for n in [c.width_n, c.width_d, c.height_n, c.height_d] {
                o.u32(n);
            }
            o.bytes(&c.horiz_off_n.to_be_bytes());
            o.u32(c.horiz_off_d);
            o.bytes(&c.vert_off_n.to_be_bytes());
            o.u32(c.vert_off_d);
            o.close(a)?;
        }
        let b = o.open(b"btrt");
        for n in btrt {
            o.u32(n);
        }
        o.close(b)?;
        o.close(at)
    }
}

/// `dinf` with a `dref` of one `url ` with flags 1: the data is in this file.
fn dinf(o: &mut Out) -> Result<(), Error> {
    let dinf = o.open(b"dinf");
    let dref = o.full(b"dref", 0);
    o.u32(1);
    let at = o.open(b"url ");
    o.u32(1);
    o.close(at)?;
    o.close(dref)?;
    o.close(dinf)
}

/// `stts`, `stsc`, `stsz` and `stco` without samples: they are all in the fragments.
fn empty_tables(o: &mut Out) -> Result<(), Error> {
    for kind in [b"stts", b"stsc"] {
        let at = o.full(kind, 0);
        o.u32(0);
        o.close(at)?;
    }
    let at = o.full(b"stsz", 0);
    o.u64(0);
    o.close(at)?;
    let at = o.full(b"stco", 0);
    o.u32(0);
    o.close(at)
}

/// `edts` with its `elst`: version 1 when a duration needs 64 bits or a `media_time` 32 bits.
fn edts(o: &mut Out, edits: &[Edit]) -> Result<(), Error> {
    let wide = edits
        .iter()
        .any(|e| e.segment_duration > u64::from(u32::MAX) || i32::try_from(e.media_time).is_err());
    let at = o.open(b"edts");
    let elst = o.full(b"elst", u8::from(wide));
    o.u32(u32::try_from(edits.len()).map_err(|_| too_big())?);
    for e in edits {
        if wide {
            o.u64(e.segment_duration);
            o.bytes(&e.media_time.to_be_bytes());
        } else {
            time(o, e.segment_duration, false)?;
            let t = i32::try_from(e.media_time).map_err(|_| too_big())?;
            o.bytes(&t.to_be_bytes());
        }
        o.bytes(&e.rate_integer.to_be_bytes());
        o.bytes(&e.rate_fraction.to_be_bytes());
    }
    o.close(elst)?;
    o.close(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_entry_and_smhd() {
        let mp4a = [&[0, 0, 0, 12][..], b"mp4a", &[0; 4]].concat();
        assert_eq!(check_box(b"mp4a", &mp4a, "mp4a"), Ok(()));
        // A size that is not the length, a short box, another type.
        let longer = [&mp4a[..], &[0]].concat();
        for b in [&longer[..], &mp4a[..7], &mp4a[..11]] {
            assert_eq!(check_box(b"mp4a", b, "mp4a"), Err(Error::Malformed("mp4a")));
        }
        assert_eq!(
            check_box(b"smhd", &mp4a, "mp4a"),
            Err(Error::Malformed("mp4a"))
        );
        // `smhd`: 16 bytes exactly.
        let smhd = [&[0, 0, 0, 16][..], b"smhd", &[0; 4], &[1, 2, 0, 0]].concat();
        assert_eq!(smhd_balance(&smhd), Ok([1, 2]));
        let mut long = [&smhd[..], &[0]].concat();
        long[3] = 17;
        let mut short = smhd[..15].to_vec();
        short[3] = 15;
        for b in [long, short] {
            assert_eq!(smhd_balance(&b), Err(Error::Malformed("smhd")));
        }
    }

    #[test]
    fn fragment_size_bounds() {
        // One traf of n samples: moof = 88 + 12n, data_offset = moof + 8.
        assert_eq!(fragment_size(2, 0, 2), Ok((120, 122)));
        // An audio traf of 2 samples and no sbgp: 64 + 24 bytes.
        assert_eq!(fragment_size(2, 88, 4), Ok((208, 212)));
        let max = (1u64 << 31) - 1;
        assert_eq!(
            fragment_size(1, 0, max - 108),
            Ok((108, u32::try_from(max).unwrap()))
        );
        assert_eq!(
            fragment_size(1, 0, max - 107),
            Err(Error::Unsupported("fragment size"))
        );
        assert_eq!(
            fragment_size(1, 1, max - 108),
            Err(Error::Unsupported("fragment size"))
        );
        assert_eq!(
            fragment_size(usize::MAX, 0, 0),
            Err(Error::Unsupported("fragment size"))
        );
    }

    fn edit(segment_duration: u64, media_time: i64) -> Edit {
        Edit {
            segment_duration,
            media_time,
            rate_integer: 1,
            rate_fraction: 0,
        }
    }

    #[test]
    fn earliest_presentation_time() {
        // One edit (60, media_time 10), the first keyframe at cts 20, ts = mvhd_ts = 600: 10
        // after the edit list (ISO/IEC 14496-12 8.6.6), 20 before it.
        assert_eq!(earliest(20, &[edit(60, 10)], 600, 600), Ok((10, 0)));
        assert_eq!(earliest(20, &[], 600, 600), Ok((20, 0)));
        // An empty edit of 100 movie ticks at mvhd 1000 is 60 media ticks at 600.
        assert_eq!(
            earliest(20, &[edit(100, -1), edit(60, 10)], 600, 1000),
            Ok((70, 0))
        );
        // Half up: 1 movie tick at 1000 is 0.6 media ticks, 1; 25 is 15; 5 at ts 100 is 0.5, 1.
        assert_eq!(
            earliest(0, &[edit(1, -1), edit(5, 0)], 600, 1000),
            Ok((1, 0))
        );
        assert_eq!(
            earliest(0, &[edit(25, -1), edit(5, 0)], 600, 1000),
            Ok((15, 0))
        );
        assert_eq!(
            earliest(0, &[edit(5, -1), edit(5, 0)], 100, 1000),
            Ok((1, 0))
        );
        // Clamped at 0: the edit starts 5 ticks after the first sample.
        assert_eq!(earliest(5, &[edit(60, 10)], 600, 600), Ok((0, 5)));
        assert_eq!(
            earliest(u64::MAX, &[edit(u64::MAX, -1), edit(1, 0)], 2, 1),
            Err(TIMING)
        );
    }

    #[test]
    fn track_durations() {
        assert_eq!(track_duration(&[], 0, 80, 600, 1000), Ok(134));
        assert_eq!(track_duration(&[], 0, 60, 600, 600), Ok(60));
        assert_eq!(track_duration(&[], 0, 0, 600, 1000), Ok(0));
        assert_eq!(track_duration(&[], 20, 100, 600, 1000), Ok(134));
        assert_eq!(
            track_duration(&[edit(7, -1), edit(9, 0)], 0, 80, 600, 1000),
            Ok(16)
        );
        assert_eq!(
            track_duration(&[edit(u64::MAX, 0), edit(1, 0)], 0, 0, 1, 1),
            Err(TIMING)
        );
        assert_eq!(track_duration(&[], 0, u64::MAX, 1, 2), Err(TIMING));
        // Video, [edit seg 0, media_time 10], media 0..90 at ts 600, mvhd 1000: the edit runs
        // from 10 to 90, 80 ticks = 133.3 movie ticks, rounded up to 134 (it was 0).
        assert_eq!(track_duration(&[edit(0, 10)], 0, 90, 600, 1000), Ok(134));
        // [empty 7, edit seg 0, media_time 0], media 0..80: 7 + ceil(80 * 1000 / 600) = 141.
        assert_eq!(
            track_duration(&[edit(7, -1), edit(0, 0)], 0, 80, 600, 1000),
            Ok(141)
        );
        // A media_time past the end presents nothing.
        assert_eq!(track_duration(&[edit(0, 100)], 0, 90, 600, 1000), Ok(0));
        // Audio, unchanged: offset edit (0, 1024) at ts 48000, mvhd 1000, media 0..97 025:
        // ceil(96 001 * 1000 / 48 000) = 2001; no edit, media 2048..50 048: 1000.
        assert_eq!(
            track_duration(&[edit(0, 1024)], 0, 97_025, 48000, 1000),
            Ok(2001)
        );
        assert_eq!(track_duration(&[], 2048, 50_048, 48000, 1000), Ok(1000));
        // The run to the end overflows the conversion.
        assert_eq!(
            track_duration(&[edit(0, 0)], 0, u64::MAX, 1, 2),
            Err(TIMING)
        );
    }

    /// [`track_edit`] with media longer than every edit of these tests.
    fn audio_edit(source: &[Edit], ts: u32, mvhd_ts: u32) -> Result<Vec<Edit>, Error> {
        track_edit(source, ts, mvhd_ts, u64::from(u32::MAX))
    }

    #[test]
    fn audio_edits() {
        let shape = Err(Error::Unsupported("edit list"));
        assert_eq!(audio_edit(&[], 48000, 1000), Ok(vec![]));
        assert_eq!(
            audio_edit(&[edit(120, 1024)], 48000, 1000),
            Ok(vec![edit(120, 1024)])
        );
        // An empty edit of 100 ticks is kept as it is, before the edit, at any timescale.
        assert_eq!(
            audio_edit(&[edit(100, -1), edit(120, 0)], 48000, 1000),
            Ok(vec![edit(100, -1), edit(120, 0)])
        );
        assert_eq!(
            audio_edit(&[edit(1, -1), edit(5, 0)], 48000, 7),
            Ok(vec![edit(1, -1), edit(5, 0)])
        );
        // An empty edit of 0 ticks is no lead and is not written.
        assert_eq!(
            audio_edit(&[edit(0, -1), edit(5, 0)], 48000, 1000),
            Ok(vec![edit(5, 0)])
        );
        // A lead before priming: 26 at mvhd 1000, and 1 tick even at ts 1.
        assert_eq!(
            audio_edit(&[edit(26, -1), edit(0, 1024)], 48000, 1000),
            Err(EMPTY_WITH_MEDIA_TIME)
        );
        assert_eq!(
            audio_edit(&[edit(1, -1), edit(0, 1024)], 1, 1000),
            Err(EMPTY_WITH_MEDIA_TIME)
        );
        let rate2 = Edit {
            rate_integer: 2,
            ..edit(5, 0)
        };
        for source in [
            vec![edit(1, -1)],
            vec![edit(1, 0), edit(1, 0)],
            vec![edit(1, -1), edit(1, -1)],
            vec![edit(1, -1), edit(1, -1), edit(1, 0)],
            vec![edit(1, -2)],
            vec![rate2],
        ] {
            assert_eq!(audio_edit(&source, 48000, 1000), shape, "{source:?}");
        }
        assert_eq!(audio_edit(&[edit(1, 0)], 48000, 0), Err(TIMING));
        assert_eq!(audio_edit(&[], 48000, 0), Err(TIMING));
    }

    #[test]
    fn track_edit_lengths() {
        let shape = Err(Error::Unsupported("edit list"));
        // media_time 300, end 900: the media is 600 ticks; 600 * 600 > 599 * 600.
        assert_eq!(
            track_edit(&[edit(600, 300)], 600, 600, 900),
            Ok(vec![edit(600, 300)])
        );
        // End 899: 599 * 600 <= 599 * 600.
        assert_eq!(track_edit(&[edit(600, 300)], 600, 600, 899), shape);
        // The boundary at one timescale: seg = sum + 1 is refused, seg = sum is accepted.
        assert_eq!(track_edit(&[edit(101, 0)], 10, 10, 100), shape);
        assert_eq!(
            track_edit(&[edit(100, 0)], 10, 10, 100),
            Ok(vec![edit(100, 0)])
        );
        // Segment duration 0 stays 0 whatever the end, and the empty edit is kept.
        assert_eq!(
            track_edit(&[edit(100, -1), edit(0, 0)], 600, 600, 50),
            Ok(vec![edit(100, -1), edit(0, 0)])
        );
        assert_eq!(track_edit(&[edit(0, 0)], 600, 600, 0), Ok(vec![edit(0, 0)]));
    }

    #[test]
    fn btrt_window_boundary() {
        let cancel = AtomicBool::new(false);
        let budget = Budget::new(&Limits::default(), &cancel);
        let mut r = Rates::default();
        r.add(&budget, 0, 1, 10).unwrap();
        r.add(&budget, 5, 2, 10).unwrap();
        // The sample at 0 is exactly ts back from 10: not in the window (0, 10].
        r.add(&budget, 10, 4, 10).unwrap();
        assert_eq!(r.in_window, 6);
        assert_eq!(r.peak, 6);
        r.add(&budget, 14, 1, 10).unwrap();
        assert_eq!(r.in_window, 7);
        assert_eq!(r.btrt(20, 10), Ok([4, 56, 32]));
        assert_eq!(r.btrt(0, 10), Ok([4, 56, 0]));
        // ceil(8 * 8 * 10 / 30) = 22.
        assert_eq!(r.btrt(30, 10), Ok([4, 56, 22]));
    }

    #[test]
    fn flags() {
        assert_eq!(video_flags(true, true, false), 0x0240_0000);
        assert_eq!(video_flags(false, false, false), 0x0141_0000);
        assert_eq!(video_flags(false, false, true), 0x0181_0000);
        for f in [
            0x0240_0000,
            0x0280_0000,
            0x0141_0000,
            0x0181_0000,
            0x0241_0000,
            0x0281_0000,
        ] {
            assert_eq!(check_flags(f), Ok(()), "{f:#x}");
        }
        for f in [
            0,
            0x0140_0000, // sync but depends on others
            video_flags(true, false, false),
            0x0001_0000,
            0x0301_0000 | 0x0040_0000,
            0x00C1_0000 | 0x0100_0000,
            0x0541_0000, // is_leading 1
            0x0941_0000, // is_leading 2
            0x1241_0000, // reserved
            0x0251_0000, // redundancy
            0x0243_0000, // padding
            0x0241_0001, // degradation priority
            0x0201_0000, // is_depended_on 0
        ] {
            assert_eq!(
                check_flags(f),
                Err(Error::Malformed("sample flags")),
                "{f:#x}"
            );
        }
    }

    #[test]
    fn runs_cut_by_sample_number() {
        let runs = [(2, 1), (0, 2), (1, 1), (3, 0)];
        let cut = |at, n| {
            let mut v = Vec::new();
            let next = runs_from(&runs, at, n, |c, i| v.push((c, i)));
            (v, next)
        };
        // Runs of one index merge across a run of 0 samples.
        assert_eq!(cut((0, 0), 3), (vec![(3, 1)], (2, 1)));
        assert_eq!(cut((0, 1), 2), (vec![(2, 1)], (2, 1)));
        assert_eq!(cut((2, 1), 2), (vec![(2, 0)], (3, 2)));
        // Samples past the last run are in no group.
        assert_eq!(cut((3, 2), 5), (vec![(1, 0)], (4, 0)));
        assert_eq!(cut((4, 0), 5), (vec![], (4, 0)));
        assert_eq!(cut((0, 0), 0), (vec![], (0, 0)));
    }

    #[test]
    fn sbgp_with_parameter() {
        let cancel = AtomicBool::new(false);
        let budget = Budget::new(&Limits::default(), &cancel);
        let b = [
            &[0u8, 0, 0, 40][..],
            b"sbgp",
            &[1, 0, 0, 0],
            b"roll",
            &[0, 0, 0, 7],
            &[0, 0, 0, 2],
            &[0, 0, 0, 1, 0, 0, 0, 1],
            &[0, 0, 0, 2, 0, 0, 0, 0],
        ]
        .concat();
        assert_eq!(
            parse_sbgp(&budget, &b, 3),
            Ok(Group {
                kind: *b"roll",
                param: Some(7),
                runs: vec![(1, 1), (2, 0)],
            })
        );
        assert_eq!(parse_sbgp(&budget, &b, 2), Err(Error::Malformed("sbgp")));
    }

    #[test]
    fn boxes_must_be_whole() {
        assert_eq!(
            check_box(b"pasp", b"\0\0\0\x10pasp\0\0\0\x01\0\0\0\x01", "pasp"),
            Ok(())
        );
        let bad = Err(Error::Malformed("pasp"));
        assert_eq!(
            check_box(b"pasp", b"\0\0\0\x11pasp\0\0\0\x01\0\0\0\x01", "pasp"),
            bad
        );
        assert_eq!(
            check_box(b"pasp", b"\0\0\0\x10clap\0\0\0\x01\0\0\0\x01", "pasp"),
            bad
        );
        assert_eq!(check_box(b"pasp", b"\0\0\0\x08pas", "pasp"), bad);
    }
}
