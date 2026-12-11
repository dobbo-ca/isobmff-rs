//! The fragmented MP4 writer: [`MovieWriter`] streams the movie fragments of an `av01` track
//! (ISO/IEC 14496-12 8.8, AV1-ISOBMFF) to a sink and returns `ftyp`, `moov` and `sidx`
//! (ISO/IEC 14496-12 8.16.3) as a head at the end. The file is the head, then the body. See
//! `docs/fmp4-writer.md`.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::AtomicBool;

use crate::budget::Budget;
use crate::write::{Out, check_av1c, colr_nclx, too_big};
use crate::{Clap, Edit, Error, Limit, Limits, Nclx};

/// `ftyp`: major brand `iso5`, minor version 0, compatible brands `iso5`, `iso6`, `av01`.
const FTYP: [u8; 28] = *b"\0\0\0\x1cftypiso5\0\0\0\0iso5iso6av01";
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
const TIMING: Error = Error::Unsupported("timing");
const BITRATE: Error = Error::Unsupported("bitrate");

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
    /// A `clap` box, written from these values.
    pub clap: Option<Clap>,
}

/// What a [`MovieWriter`] writes in the head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieSpec<'a> {
    /// The source `mvhd` payload ([`Movie::mvhd`](crate::Movie::mvhd)), version 0 or 1. The
    /// timescale and the other fields are kept; the duration is written.
    pub mvhd: &'a [u8],
    /// The video track.
    pub video: Av1Track<'a>,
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

/// The `trun` `data_offset` and the `moof` + `mdat` size of a fragment of `n` samples and `data`
/// bytes in one `traf`. `Unsupported("fragment size")` from 2^31 bytes.
fn fragment_size(n: usize, data: u64) -> Result<(u32, u32), Error> {
    const BIG: Error = Error::Unsupported("fragment size");
    let offset = u64::try_from(n)
        .ok()
        .and_then(|n| n.checked_mul(RECORD))
        .and_then(|r| r.checked_add(DATA_FIXED))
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
/// 14496-12 8.6.6): `max(0, cts - media_time) + empty * ts / mvhd_ts` (floor), where `cts` is the
/// least composition time of the fragment, `media_time` that of the first edit that is not empty
/// and `empty` the sum of the empty edits before it, in the `mvhd` timescale. Without edits it is
/// `cts`. The second value is the media time the clamp cut off, `max(0, media_time - cts)`, which
/// the first reference's `subsegment_duration` loses so that both stay on one timeline.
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
    let lead = empty
        .checked_mul(u128::from(ts))
        .and_then(|n| n.checked_div(u128::from(mvhd_ts)))
        .ok_or(TIMING)?;
    let ept = shown
        .checked_add(lead)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or(TIMING)?;
    Ok((ept, pre))
}

/// The `tkhd` duration in the `mvhd` timescale: the sum of the edits, or without edits the media
/// duration rounded up.
fn track_duration(edits: &[Edit], media: u64, ts: u32, mvhd_ts: u32) -> Result<u64, Error> {
    if edits.is_empty() {
        let ts = u128::from(ts);
        return u128::from(media)
            .checked_mul(u128::from(mvhd_ts))
            .and_then(|n| n.checked_add(ts.checked_sub(1)?))
            .and_then(|n| n.checked_div(ts))
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(TIMING);
    }
    edits
        .iter()
        .try_fold(0u64, |a, e| a.checked_add(e.segment_duration))
        .ok_or(TIMING)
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

/// The writer of a fragmented MP4 file with one `av01` track (ISO/IEC 14496-12 8.8,
/// AV1-ISOBMFF). Samples go into the open fragment ([`push`](Self::push)); [`cut`](Self::cut)
/// writes it to the body sink as `moof` + `mdat`; [`finish`](Self::finish) writes the last one
/// and returns the head: `ftyp`, `moov` and `sidx`. The file is the head, then the body. The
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
///         clap: None,
///     },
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
    /// `mdcv`, `clli` or `amve` that is not one whole box of its type (its name);
    /// [`Error::Unsupported`] `timing` for a timescale of 0 or a `start` past `i64::MAX`;
    /// [`Error::Cancelled`].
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
        ] {
            if let Some(b) = b {
                check_box(kind, b, what)?;
            }
        }
        if ts == 0 || mvhd_ts == 0 || i64::try_from(h.start).is_err() {
            return Err(TIMING);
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

    /// Adds one sample of track `track_id` (the `tkhd` track id of the spec) to the open
    /// fragment. `data` is copied. The caller knows the duration of a sample when the next one
    /// is known; the last one's may be 0.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`]: `"track id"` for another track, `"sample"` for empty `data`,
    /// `"sample flags"` for flags [`video_flags`] does not make or a sync sample that is not
    /// intra, `"composition offset"` for a `cto` other than 0 (AV1-ISOBMFF 2.4), `"fragment
    /// start"` for a first sample of a fragment that is not sync, `"writer"` when spent;
    /// [`Error::Unsupported`] `"fragment size"` when the fragment would reach 2^31 bytes,
    /// `"fragment duration"` when its duration would pass `u32::MAX`, `"timing"` when the decode
    /// time would pass `i64::MAX`, `"bitrate"` for a `btrt` sum that overflows;
    /// [`Error::LimitExceeded`] `Alloc`; [`Error::OutOfMemory`]; [`Error::Cancelled`].
    pub fn push(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error> {
        self.guard(|w| w.push_inner(track_id, s, data))
    }

    fn push_inner(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error> {
        self.budget.check_cancel()?;
        if track_id != self.track_id {
            return Err(Error::Malformed("track id"));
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
        let held = u64::try_from(self.data.len()).map_err(|_| too_big())?;
        let len = u64::try_from(data.len()).map_err(|_| too_big())?;
        fragment_size(
            self.recs.len().saturating_add(1),
            held.checked_add(len).ok_or_else(too_big)?,
        )?;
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

    /// Writes the open fragment to the body sink: `moof` (`mfhd`, one `traf` with `tfhd`,
    /// `tfdt` and `trun`), then `mdat`. Its first sample is sync (checked by `push`).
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
        let (offset, total) = fragment_size(self.recs.len(), held)?;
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
        o.close(moof)?;
        o.u32(total.saturating_sub(offset).saturating_add(8));
        o.bytes(b"mdat");
        self.body.write_all(&o.0).map_err(io)?;
        self.body.write_all(&self.data).map_err(io)?;
        self.budget.release(cap);
        let duration = u32::try_from(self.frag_duration)
            .map_err(|_| Error::Unsupported("fragment duration"))?;
        reserve(&self.budget, &mut self.refs, 1)?;
        self.refs.push((total, duration));
        free(&self.budget, &mut self.recs);
        free(&self.budget, &mut self.data);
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
            if !w.recs.is_empty() {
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
        let track = track_duration(h.edits, media, self.ts, self.mvhd_ts)?;
        let (ept, pre) = earliest(h.start, h.edits, self.ts, self.mvhd_ts)?;
        let btrt = self.rates.btrt(media, self.ts)?;

        let mut cap = HEAD_FIXED;
        for b in [self.spec.mvhd, h.tkhd, h.mdhd, h.hdlr, v.av1c]
            .into_iter()
            .chain([v.pasp, v.mdcv, v.clli, v.amve].into_iter().flatten())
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
        self.budget.charge(cap)?;
        let mut o = Out::with_cap(cap)?;

        o.bytes(&FTYP);
        let moov = o.open(b"moov");
        mvhd.write(&mut o, track, None)?;
        let trak = o.open(b"trak");
        tkhd.write(&mut o, track, Some((v.width, v.height)))?;
        if !h.edits.is_empty() {
            edts(&mut o, h.edits)?;
        }
        let mdia = o.open(b"mdia");
        mdhd.write(&mut o, media, None)?;
        o.bytes(h.hdlr);
        let minf = o.open(b"minf");
        let at = o.open(b"vmhd");
        o.u32(1);
        o.bytes(&[0; 8]);
        o.close(at)?;
        let dinf = o.open(b"dinf");
        let dref = o.full(b"dref", 0);
        o.u32(1);
        let at = o.open(b"url ");
        o.u32(1);
        o.close(at)?;
        o.close(dref)?;
        o.close(dinf)?;
        let stbl = o.open(b"stbl");
        let stsd = o.full(b"stsd", 0);
        o.u32(1);
        self.entry(&mut o, btrt)?;
        o.close(stsd)?;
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
        o.close(at)?;
        o.close(stbl)?;
        o.close(minf)?;
        o.close(mdia)?;
        o.close(trak)?;
        let mvex = o.open(b"mvex");
        let wide = track >= u64::from(u32::MAX);
        let at = o.full(b"mehd", u8::from(wide));
        time(&mut o, track, wide)?;
        o.close(at)?;
        let at = o.full(b"trex", 0);
        o.u32(self.track_id);
        o.u32(1);
        o.bytes(&[0; 12]);
        o.close(at)?;
        o.close(mvex)?;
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

    /// The `av01` sample entry (AV1-ISOBMFF 2.2.4): the 78 fixed bytes, then `av1C`, `colr`,
    /// `clli`, `mdcv`, `amve`, `pasp`, `clap` and `btrt`.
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
    fn fragment_size_bounds() {
        // One traf of n samples: moof = 88 + 12n, data_offset = moof + 8.
        assert_eq!(fragment_size(2, 2), Ok((120, 122)));
        let max = (1u64 << 31) - 1;
        assert_eq!(
            fragment_size(1, max - 108),
            Ok((108, u32::try_from(max).unwrap()))
        );
        assert_eq!(
            fragment_size(1, max - 107),
            Err(Error::Unsupported("fragment size"))
        );
        assert_eq!(
            fragment_size(usize::MAX, 0),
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
        // Floor: 1 movie tick at 1000 is 0.6 media ticks.
        assert_eq!(
            earliest(0, &[edit(1, -1), edit(5, 0)], 600, 1000),
            Ok((0, 0))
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
        assert_eq!(track_duration(&[], 80, 600, 1000), Ok(134));
        assert_eq!(track_duration(&[], 60, 600, 600), Ok(60));
        assert_eq!(track_duration(&[], 0, 600, 1000), Ok(0));
        assert_eq!(
            track_duration(&[edit(7, -1), edit(9, 0)], 80, 600, 1000),
            Ok(16)
        );
        assert_eq!(
            track_duration(&[edit(u64::MAX, 0), edit(1, 0)], 0, 1, 1),
            Err(TIMING)
        );
        assert_eq!(track_duration(&[], u64::MAX, 1, 2), Err(TIMING));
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
