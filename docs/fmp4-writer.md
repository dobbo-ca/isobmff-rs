# Fragmented MP4 writer

`isobmff::MovieWriter` (`src/movie_write.rs`) writes an `av01` video track, and the AAC (`mp4a`),
timed metadata (`mebx`) and time code (`tmcd`) tracks it copies from the source, as a fragmented
MP4 file
(ISO/IEC 14496-12 8.8 movie fragments, AV1 Codec ISO Media File Format Binding, "AV1-ISOBMFF"). It
is pure Rust, std only, and takes the same `Limits` and cancel flag as the parser. It does not
encode and does not look inside the AV1 bitstream.

The body is streamed: each fragment is written to a `Write` sink as soon as the caller cuts it.
The head (`ftyp`, `moov`, `sidx`) is built in memory at the end, when every duration is known, and
returned. The stored file is `head ‖ body`. Nothing is reserved up front, nothing is read twice and
the writer never seeks. This works because:

- every `tfhd` sets `default-base-is-moof` (14496-12 8.8.7), so the body holds no absolute offset
  and does not depend on the size of the head;
- `sidx` (14496-12 8.16.3) is the last box of the head, right before the first `moof`, so its
  `first_offset` is 0 and its references cover the body exactly.

```rust
pub struct TrackHeader<'a> {
    pub tkhd: &'a [u8],    // source tkhd payload (Track::tkhd); duration, width and height written anew
    pub mdhd: &'a [u8],    // source mdhd payload (Track::mdhd); duration written anew
    pub hdlr: &'a [u8],    // whole source hdlr box (Track::hdlr), copied as is
    pub edits: &'a [Edit], // the copy's edit list, written as given; empty: no edts
    pub start: u64,        // decode time of the first sample (the first tfdt)
}
pub struct Av1Track<'a> {
    pub header: TrackHeader<'a>,
    pub width: u32, pub height: u32,               // tkhd, raw 16.16 (the presentation size)
    pub entry_width: u16, pub entry_height: u16,   // sample entry: max frame size of the sequence header
    pub av1c: &'a [u8],                            // whole av1C payload, as for write_avif
    pub colr: Nclx,                                // always written
    pub pasp: Option<&'a [u8]>, pub mdcv: Option<&'a [u8]>,
    pub clli: Option<&'a [u8]>, pub amve: Option<&'a [u8]>,   // whole boxes, copied byte for byte
    pub dvvc: Option<&'a [u8]>,                // whole dvvC box, copied; written after av1C
    pub clap: Option<Clap>,                        // written from the values
    pub tapt: Option<TrackAperture>,               // source tapt, scaled; written after tkhd
}
pub struct MovieSpec<'a> {
    pub mvhd: &'a [u8],                 // Movie::mvhd payload
    pub video: Av1Track<'a>,
    pub audio: &'a [CopiedTrack],       // copied mp4a tracks; may be empty
    pub raw: Option<&'a RawHead>,       // source udta, meta, uuid boxes, copied byte for byte
}
pub struct WriteSample { pub duration: u32, pub cto: i32, pub flags: u32 }
impl WriteSample { pub fn copy(s: &Sample) -> Self }  // duration, cto, flags (moov sample: 0 or non-sync)
pub fn video_flags(sync: bool, intra: bool, unreferenced: bool) -> u32;

pub struct CopiedTrack { /* owned: tkhd, mdhd payloads; hdlr, entry, sgpd boxes; sbgp runs; edits; start */ }
impl CopiedTrack {
    pub fn read<R: Read + Seek>(movie: &Movie, track: &Track, r: R, limits: &Limits, cancel: &AtomicBool) -> Result<Self, Error>;
    pub fn entry(&self) -> &[u8];  // the `mp4a`, `mebx` or `tmcd` entry the copy carries
}

pub struct RawHead { /* owned: whole boxes of the file, moov and each trak level */ }
impl RawHead {
    pub fn read<R: Read + Seek>(movie: &Movie, r: R, limits: &Limits, cancel: &AtomicBool) -> Result<Self, Error>;
}

pub struct TrackAperture { /* clef, prof, enof: version, flags, width, height */ }
impl TrackAperture {
    pub fn read(track: &Track) -> Result<Option<Self>, Error>;   // None without a tapt
    pub fn scaled(self, src: (u32, u32), new: (u32, u32)) -> Result<Self, Error>; // coded sizes
}

pub struct EditCopy { pub shift: u64, pub edits: Vec<Edit> }
pub fn copy_edits(source: &[Edit], delta: i128, p0: i128, p_end: i128,
                  ts: u32, mvhd_ts: u32) -> Result<EditCopy, Error>;

impl<'a, W: Write> MovieWriter<'a, W> {
    pub fn new(body: W, spec: &'a MovieSpec<'a>, limits: &Limits, cancel: &'a AtomicBool) -> Result<Self, Error>;
    pub fn push(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error>; // into the open fragment
    pub fn cut(&mut self) -> Result<(), Error>;          // writes moof + mdat of the open fragment to `body`
    pub fn finish(self) -> Result<(Vec<u8>, W), Error>;  // cuts the last fragment; returns the head and the sink
}
```

The reader gives the source headers: `Movie::mvhd` and `Track::mdhd` are payload extents, like
`Track::tkhd`; `Track::hdlr` is the whole box. `Sample::duration` is each sample's decode duration
as the file states it (`stts`, or `trun`/`tfhd`/`trex`), which `WriteSample::copy` passes on.

## Caller contract

- **Track ids are the source's.** The writer reads the track id from `tkhd` and writes it in `tfhd`,
  `trex` and `sidx`; `push` takes it and refuses another.
- **Durations come with the samples**, not decode times: the caller pushes a sample once the next
  one is known (one frame of look-ahead). Decode times are `start` plus the running sum. The last
  duration is what is left of the presentation and may be 0.
- **Fragments are the caller's**: `cut` ends the open fragment. Each fragment starts with a sync
  sample (SAP type 1, so a reader can seek to any `sidx` reference).
- **Audio goes in with the video**: `push` with an audio track id adds the sample to that track's
  `traf` of the open fragment. Which audio samples go in which fragment is the caller's choice
  (for example those whose decode time is before the next fragment's first video sample); every
  fragment needs at least one video sample, so audio left after the last video sample goes in
  the last fragment, before `finish`. Audio samples are pushed in their decode order, with their
  source durations (`WriteSample::copy`).
- **The headers are copied**: `mvhd`, `tkhd` and `mdhd` keep every field of the source (flags,
  creation and modification times, matrix, timescales, language, next track id) except the
  duration, and `tkhd` the width and height. `hdlr` is copied whole.
- **The writer adds no metadata** of its own: no `udta`, no software name, no timestamps. The
  `udta`, `meta` and `uuid` boxes it writes are the source's, from `MovieSpec::raw`.

After any `Err` the writer is spent: every later call returns `Malformed("writer")`.

## Layout

Head:

```
ftyp  major 'iso5', minor 0, compatible 'iso5' 'iso6' 'av01'; when a traf has an sbgp: major 'iso6', compatible 'iso6' 'av01'
(raw) the top-level udta, meta and uuid boxes of MovieSpec::raw, in source file order
moov
  mvhd   source payload, duration = the largest tkhd duration (version 1 only when a time needs 64 bits)
  trak   tkhd (source payload; duration; width and height; version by value)
         tapt only when Av1Track::tapt is set (see "Track aperture")
         edts/elst only when edits is not empty (version 1 if a segment_duration needs 64 bits
               or a media_time does not fit i32)
         mdia: mdhd (source payload; duration = sum of the sample durations; version by value),
               hdlr (copied),
               minf: vmhd (version 0, flags 1, graphicsmode and opcolor 0),
                     dinf/dref (1 entry)/'url ' (flags 1: the data is in this file),
                     stbl: stsd (1 entry), stts, stsc, stsz, stco (all empty)
         (raw) the trak-level boxes of the source track with the video track id
  trak   per copied audio track, in MovieSpec::audio order:
         tkhd (source payload; duration), edts/elst (the offset edit, after the empty edit when the source has one of more than 0 ticks) when the source has an edit,
         mdia: mdhd (source payload; duration = sum of the sample durations), hdlr (copied),
               minf: smhd (version 0, the source balance), dinf as above,
                     stbl: stsd (1 entry: CopiedTrack::entry), stts, stsc, stsz, stco
                           (all empty), then the source sgpd boxes of stbl (copied, in order)
         (raw) the trak-level boxes of the source track with this track id
  mvex   mehd (fragment_duration = the mvhd duration, version by value),
         trex per track (default_sample_description_index 1, other defaults 0)
  (raw)  the moov-level boxes
sidx  version 0 (1 when the earliest presentation time needs 64 bits), reference_ID = the video
      track id, timescale = the video mdhd timescale, first_offset 0, one reference per fragment:
      reference_type 0, referenced_size = moof + mdat bytes, subsegment_duration = the sum of the
      fragment's durations (the first less any media before the first edit), starts_with_SAP 1, SAP_type 1, SAP_delta_time 0
```

Body, per fragment:

```
moof  mfhd (sequence_number from 1), the video traf:
        tfhd   flags 0x020000 (default-base-is-moof only)
        tfdt   version 1, baseMediaDecodeTime = start + the durations before the fragment
        trun   version 0, flags 0x000701: data_offset, then duration, size and flags per sample
      then one traf per audio track with samples in the fragment, in MovieSpec::audio order:
        tfhd, tfdt, trun as above (the track's own start and durations)
        sbgp   one per source sbgp (grouping type, and parameter in version 1), version 0 or 1
               like the source: the source runs cut to this traf's samples by sample number,
               adjacent runs of one index merged; none when the source runs end before them
mdat  32-bit size, the video sample bytes, then each audio track's, in order
```

One `traf` with `n` samples gives a `moof` of `88 + 12n` bytes and a `data_offset` of `96 + 12n`. An
audio `traf` of `m` samples adds `64 + 12m` bytes and its `sbgp` boxes (`20 + 8r` bytes each for `r`
runs, `24 + 8r` with a parameter); its `data_offset` is the video one plus the bytes of the
sample data before it. A `sidx` is `32 + 12k` bytes for `k` fragments (version 0), `40 + 12k`
(version 1). It indexes the video track; each reference covers the whole `moof` + `mdat`, audio
included.

`group_description_index` values 1 to 0xFFFF in a `traf` `sbgp` point at the `sgpd` of the
track's `stbl` (14496-12 8.9.4; from 0x10000 on, the upper 16 bits mark an index into the
fragment's own `sgpd`), so the source indices are written unchanged and the `sgpd` boxes stay in
`moov`. This is how ffmpeg's AAC `roll` group (roll distance -1, every sample in group 1)
is carried.

The `av01` sample entry (AV1-ISOBMFF 2.2.4): `data_reference_index` 1, `entry_width` and
`entry_height`, resolution 72 dpi (`0x00480000`), `frame_count` 1, compressorname `"\012AOM Coding"`,
depth `0x0018`, `pre_defined` -1. Then its children in this order: `av1C`, `dvvC`, `colr` `nclx`, `clli`,
`mdcv`, `amve`, `pasp`, `clap`, `btrt`. Neither AV1 specification fixes an order; this is the order
ffmpeg's mov muxer writes, except `dvvC`, which Dolby's ISO-BMFF specification puts next to `av1C`.

`btrt` (14496-12 8.5.2.2): `bufferSizeDB` is the largest sample; `maxBitrate` is 8 times the most
bytes of the samples whose decode time is in a 1-second window `(p - timescale, p]` ending at a
sample; `avgBitrate` is `ceil(8 * bytes * timescale / mdhd duration)` (0 when the duration is 0).

There are no `tfhd` or `trex` defaults: every per-sample field is in `trun`, so the bytes depend on
the samples only.

### Brands

`iso5` signals `default-base-is-moof`, which brands before `iso5` cannot, so none of them is listed;
`iso6` is the structural brand AV1-ISOBMFF 2.1 recommends; `av01` is required by AV1-ISOBMFF 2.1.
The list follows the boxes written: `iso5` holds only while no `traf` has an `sbgp` or `sgpd`
(ISO/IEC 14496-12 Annex E). Once an audio `traf` has an `sbgp` (a copied `roll` group), the
major brand is `iso6` and `iso5` is dropped, as ffmpeg's mov muxer does. Every `trun` is version 0
and the writer never writes a `traf` `sgpd`.

### Durations

- `mdhd`: the sum of the sample durations.
- `tkhd`: the presented duration, the sum of the `segment_duration`s of the edit list, where an
  edit with `segment_duration` 0 and a `media_time` of 0 or more (it runs to the end of the
  media) counts the media from its `media_time` to the end (the last decode time plus its
  duration; 0 if `media_time` is past it), converted to the `mvhd` timescale, rounded up; without
  edits, the `mdhd` duration converted the same way. The rule is the same for video and audio
  tracks: an audio offset edit counts from its `media_time`, a video edit list `[edit]` or
  `[empty, edit]` whose edit has `segment_duration` 0 counts the empty edit plus the run to the
  end. Vectors at `ts` 600, `mvhd_ts` 1000: `[edit(0, media_time 10)]` with media 0 to 90 gives
  `ceil(80 * 1000 / 600)` = 134; `[empty(7), edit(0, media_time 0)]` with media 0 to 80 gives
  7 + 134 = 141. A copy keeps the source empty edit, so for `[empty(E), edit(seg)]` it is
  `E + seg`, or with `seg` 0 `E` plus the media from `media_time`, rounded up. That can differ
  from the value of a writer that added the lead, rounded to whole media ticks, to the decode times.
- `mvhd` and `mehd`: the largest `tkhd` duration, audio tracks included.

### Edit list of a shifted copy

`copy_edits` gives the video edit list of a copy whose `i`-th decode time in decode order is
`q[i] - delta + S`, with `q` the kept presentation times in ascending order, where `delta` is the
copy's reorder delay, `p0` its first presentation time, `p_end` the end of the source
presentation and `S = max(0, delta - p0)` the shift that keeps the first decode time (the first
`tfdt`, unsigned) at 0 or above. All times are in the media timescale `ts`. A source lead (an
empty edit) does not shift the media: the copy keeps it as an empty edit, in front of the other
edit, because some players ignore a `tfdt` that starts above 0 in a fragmented file and would
play the media at 0:

- a source edit list `[edit]` or `[empty, edit]`: an empty edit of `E > 0` ticks of `mvhd_ts` is
  kept as it is (`media_time` -1, rate 1, `segment_duration` `E`); an empty edit of `E` = 0 is
  not written. The other edit gets `media_time + S` and keeps the source `segment_duration` (0
  stays 0), so the copy presents from 0 to `E + segment_duration` as the source does. `E > 0`
  with a source `media_time` above 0 (a trimmed head, or AAC priming) or with `S > 0` is
  `Unsupported("timing: empty edit with media_time")`: the copy would carry a lead before a
  `media_time` above 0, which is not shown in sync by every player;
- no source edit list: no edit when `S = 0`; otherwise one edit with `media_time = S` and
  `segment_duration = ceil(p_end * mvhd_ts / ts)`, so the presentation runs from 0 to `p_end`
  (a `segment_duration` of `p_end - p0` would end it early when `p0 > 0`).

`EditCopy::shift` is `S`. The writer takes decode times from the caller (the first one is
`TrackHeader::start`, then the sample durations), so the caller adds the shift: decode times
`q[i] - delta + shift` with `q` the kept presentation times in ascending order, composition times
`pts + shift`.

Vector: `ts` = `mvhd_ts` = 600, no source edit list, kept presentation times 10 to 50, `p_end` 60,
decode order 10, 50, 30, 20, 40: `delta` = 20, `S` = 10, one edit of `media_time` 10 and
`segment_duration` 60 (100 at `mvhd_ts` 1000). A copy with the source edit list `[empty(26),
edit(100, media_time 0)]`, `mvhd_ts` 1000, `ts` 600 and `S` = 10 is `Unsupported("timing: empty
edit with media_time")`. With `delta` 20, `p0` 20 and `p_end` 70 (`S` = 0) it is shift 0, edits
`[(26, -1), (100, 0)]`, decode times 0, 10, 20, 30, 40 (kept times 20 to 60) and composition
times in decode order 20, 60, 40, 30, 50. A source with `p0` -5 and `delta` 0 (`S` = 5) gives the
same refusal for `[empty(26), edit(100, 0)]`, and `[(100, 5)]` for `[edit(100, 0)]`.
`[empty(7), edit(50, 0)]` gives shift 0 and `[(7, -1), (50, 0)]`; with a `segment_duration` of
0, `[(7, -1), (0, 0)]`.
`[empty(0), edit(50, 5)]` gives `[(50, 15)]` at `S` = 10. Any other source shape, an edit whose
`media_rate` is not 1, a `media_time` below -1 is `Unsupported("edit list")`; a timescale of 0,
`p_end <= 0` without a source edit list or a result past `i64`/`u64` is `Unsupported("timing")`.
An `av01` copy has `delta` 0, so `S = 0` whenever `p0 >= 0`, and the edit list is the source's.

Copied tracks do not go through `copy_edits`: their edits are the ones below.

### Copied tracks

`CopiedTrack::read(movie, track, r, limits, cancel)` reads, from the file the track was parsed
from, an owned copy of everything the writer needs: the `tkhd` and `mdhd` payloads, the whole
`hdlr` and sample entry, for a `meta` or `tmcd` track the whole media header, the whole `sgpd`
boxes of `stbl`, the runs of its `sbgp` boxes, the edits, and the decode times of every sample (the
first one and the end of the last).

Track kinds:

- handler `soun` with one `mp4a` entry (audio);
- handler `meta` with one `mebx` entry (QuickTime timed metadata);
- handler `tmcd` with one `tmcd` entry (QuickTime time code).

For `meta` and `tmcd`, other than one `stsd` entry is `Unsupported("track entries")` and one entry
of another type (`mett`, `urim`, `tc64`, ...) is `Unsupported("track entry")`. The checks for
`tapt`, the boxes in the table below, fragment sample groups and `sbgp` hold for every kind. After
them every box that `Track::other_boxes` lists for the track must be one of these, in this parent
(`Track::other_parents`): the media header (`gmhd`, `nmhd` or `sthd` for `meta` and `tmcd`,
`smhd` for audio), `dinf` and `hdlr` (the data handler) in `minf`; `sgpd` and `sbgp` in `stbl`;
`udta`, `meta`, `uuid` and `tref` in `trak`. Any other box, a listed box in another parent, more
than one media header, or none in a `meta` or `tmcd` track is `Unsupported("track box")`: the copy
writes each box in its own place and would otherwise move it or drop it. The padding boxes `free`,
`skip` and `wide` hold nothing (ISO/IEC 14496-12 8.1.2; `wide` is QuickTime's): the copy accepts
them at any level of the track and does not write them, as at the top level and in `moov`. The
media header of a `meta` or `tmcd` track is copied as a whole box, byte for byte; an audio track
gets a new `smhd` with the balance of the source's, or 0 without one (an `smhd` that is not 16
bytes is `Malformed("smhd")`).
An `mdhd` timescale of 0 is `Unsupported("timing")` for every kind.

The copied tracks are written in the order of `MovieSpec::audio`, after the video track, in
`moov`, in `mvex` and in each `moof`. The caller gives them in source `trak` order.

The edit: a copied track carries the source's edits, at most two: an empty edit (`media_time` -1,
rate 1, the source `segment_duration`) when the source has one of more than 0 ticks, then one
offset edit (rate 1, `media_time` = the source's, the priming for audio). The media is not
shifted: the first `tfdt` is the first source decode time. A source `[empty(d), edit]` with `d`
above 0 and a `media_time` above 0 is `Unsupported("timing: empty edit with media_time")`:
priming cannot be cut.

The offset edit keeps the length of the source edit. With `seg` the source edit's
`segment_duration`, `mts` the `mvhd` timescale, `ts` the `mdhd` timescale and `sum` the media from
`media_time` to the decode end of the last sample (0 without samples): `seg` 0 stays 0; `seg`
above 0 with `sum * mts <= (seg - 1) * ts` (the media ends at least one movie tick before the
edit) is `Unsupported("edit list")`; else `segment_duration` is `seg`. So an end trim of the
source audio is kept. The `tkhd` duration is the sum over the written edits of their
`segment_duration` (the empty edit included); an edit with `segment_duration` 0 counts the media
from its `media_time` to the end of the media, in the `mvhd` timescale, rounded up; without an
edit it is the media from the first decode time to the end, in the `mvhd` timescale, rounded up.
The movie lasts as long as the longest track.

It accepts only what has been checked to play, and QuickTime `mp4a` entries (below):

| Source | Error |
|---|---|
| handler other than `soun`, `meta` or `tmcd` | `Unsupported("handler")` |
| a `tapt` in the track | `Unsupported("tapt")` |
| an audio track with other than one `stsd` entry | `Unsupported("sample entries")` |
| an audio entry other than `mp4a` or `apac` | `Unsupported("sample entry")` |
| an `apac` of sound description version 2 or higher, or in an `stsd` of a version other than 0 (below) | `Unsupported("apac version")`, `Unsupported("apac stsd version")` |
| a `meta` or `tmcd` track with other than one `stsd` entry | `Unsupported("track entries")` |
| a `meta` entry other than `mebx`, a `tmcd` entry other than `tmcd` | `Unsupported("track entry")` |
| a track with a box outside the list above or in another parent, with several media headers, or, for `meta` and `tmcd`, with none | `Unsupported("track box")` |
| an `mp4a` of QuickTime version 1 or 2 that cannot be written as version 0 (below), and any other version (the 14496-12 12.2.3.2 `AudioSampleEntryV1` included) | `Unsupported("mp4a ...")` |
| a version 0 `mp4a` with a `wave` child, one shorter than its 36 fixed bytes | `Unsupported("wave")`, `Unsupported("mp4a size")` |
| `sdtp`, `padb`, `stdp`, `subs`, `stps`, `stsh`, `saiz` or `saio` in the track or its fragments | `Unsupported("<type>")` |
| `sgpd` or `sbgp` in a `traf` of the source | `Unsupported("fragment sample groups")` |
| an `sbgp` `group_description_index` above 0xFFFF (legal in `stbl`, read as fragment-local in a `traf`) | `Unsupported("group index")` |
| an edit list other than none, `[edit]` or `[empty, edit]` at rate 1 with a last `media_time` of 0 or more; an edit longer than its media (rule above) | `Unsupported("edit list")` |
| an `mdhd` timescale of 0; an `mvhd` timescale of 0 (with or without an edit list); a decode time below 0; a gap or overlap in the decode times (a `tfdt` that is not the end of the sample before it); a decode end past `u64`; a sum of edit lengths past `u64` (at `finish`) | `Unsupported("timing")` |
| an empty edit of more than 0 ticks before an edit with `media_time` above 0, or before a video copy with `S` above 0 | `Unsupported("timing: empty edit with media_time")` |
| an `sbgp` that is not one whole box of version 0 or 1, whose runs do not fit, or that covers more samples than the track has | `Malformed("sbgp")` |

Boxes that the copy would drop with no error are rejected instead until the copy carries them.

### QuickTime `mp4a` entries

QuickTime stores AAC in a sound description of version 1 (16 more fixed bytes) or 2 (36 more), with
the `esds` inside a `wave` child. `CopiedTrack::read` writes such an entry as the version 0
`AudioSampleEntry` with a direct `esds` (`src/mp4a.rs`); `CopiedTrack::entry` gives the written
entry. No sample byte changes. Whether a player plays the result is for the caller to check.

The checks, in this order; the first that fails is the error:

| Check | Error |
|---|---|
| version (u16 at 16) 1 or 2 | `mp4a version` |
| at least the fixed part, 52 bytes (version 1) or 72 (version 2) | `mp4a size` |
| reserved (8-13) 0 | `mp4a reserved` |
| revision (18) 0 | `mp4a revision` |
| vendor (20) 0 | `mp4a vendor` |
| sample size (26) 16 | `mp4a sample size` |
| compression ID (28) -2 | `mp4a compression id` |
| packet size (30) 0 | `mp4a packet size` |
| version 2: channel count (24) 3, sample rate (32) 0x00010000, `sizeOfStructOnly` (36) 72, `always7F000000` (52) 0x7F000000, `constBitsPerChannel` (56) and `constBytesPerAudioPacket` (64) 0 | `mp4a v2 fields` |
| the children are whole boxes that fill the entry, none of type 0; at most one `wave`, which holds only `esds`, at most one `frma` (payload `mp4a`) and one `mp4a` (payload 0) and, last, an empty box of type 0 | `mp4a children` |
| exactly one `esds`, direct or in `wave` | `mp4a esds count` |
| no `wave` without an `esds` next to a direct `esds` | `mp4a children` |
| version 2: `formatSpecificFlags` (60) 0 or the first `audioObjectType` of the `esds` | `mp4a flags` |
| version 1: channel count (24) above 0; version 2: `numAudioChannels` (48) 1 to 65535 | `mp4a channel count` |
| version 1: sample rate (32) a whole number above 0; version 2: `audioSampleRate` (f64 at 40) a whole number from 1 to 65535 | `mp4a rate` |

Every `mp4a` entry (version 0 too) with a direct `chan` is checked last: its channel order must equal the default order of the `esds` `channelConfiguration` (`Unsupported("chan")` if not, if there are two `chan`, if the configuration is 0 or 8 and above, or if the `esds` does not read to it); a `chan` that is not version 0 and 24 + 20n bytes is `Malformed("chan")`; the entry keeps the `chan`. A `chan` in `wave` is `mp4a children`.

Written: `data_reference_index` 1, channel count and rate of the source, sample size 16, every other
fixed field 0, then the source children in order, byte for byte, with `wave` replaced by its
`esds`. Lost: the version, the compression ID, the packet and frame sizes of version 1 and
`constLPCMFramesPerAudioPacket` of version 2 (any value), the flags, and the `frma`, `mp4a` and
terminator of `wave`.

### `apac` entries

An `apac` track (Apple Positional Audio Codec, the second audio track of an iPhone spatial audio
video) is copied like `mp4a`, but its sample entry, children included, is never rewritten (but for
`data_reference_index`), and only its version is read. It is copied when the `stsd` version is 0 and the sound description
version is 0 or 1 (QuickTime). Another `stsd` version is `Unsupported("apac stsd version")`,
since the writer writes version 0. A sound description version of 2 or higher, or an entry too
short to hold one, is `Unsupported("apac version")`. The limit comes from AAC entries kept
under an ISO brand on macOS: AVFoundation read the version 1 entries but found no audio track
with a version 2 entry, and `afinfo` opened neither. So a copied version 1 `apac` entry can
still fail in tools that behave like `afinfo`. The `tkhd` flags and alternate group, the
`mdhd` language and, with [`RawHead`], the `tref` (for example a `fall` reference between the two
audio tracks) are the source's. `elng`, `sdtp` and other boxes outside the list above are refused
as for `mp4a`. Tested on synthetic files only, not on a camera file.

### Copied and rebuilt

The writer copies the entry (a QuickTime `mp4a` written as above), `hdlr`, `sgpd` and, for `meta` and
`tmcd`, the media header byte for byte (a size field of 0 in `hdlr` or the media header gets the
real size; the entry gets `data_reference_index` 1, as the rebuilt `dref` has one entry), rebuilds `smhd` (audio, with its balance) and `dinf`, writes
`tkhd`, `mdhd` with new durations and the edit.
A `meta` or `tmcd` track has no `smhd`; the `hdlr` and `dinf` of its `minf` are not copied
(`dinf` is rebuilt). A copied sample takes any flags
(`WriteSample::copy` gives the source's fragment flags; for a sample of `moov`, 0 when it is sync
and `sample_is_non_sync_sample` when it is not) and must have a `cto` of 0
(`Unsupported("composition offset")`). A copied track id equal to the video's or to another
copied track's is `Malformed("track id")` in `new`.

### Raw boxes

`RawHead::read(movie, r, limits, cancel)` reads, from the file `movie` was parsed from, owned
copies of the source boxes that the copy carries byte for byte: every `udta` and `uuid`, and every
`meta` that is not inside a `udta`, as whole boxes (header included), at three levels: the top
level (`Movie::top`), the children of `moov` (`Movie::moov`) and the children of each `trak`
(`Track::raw`, by source track id). Within a level the boxes keep their file order. A `meta`
inside a `udta` is part of that `udta` and is copied once, with it.

It also reads the `tref` of each track (`Track::raw.tref`) as a whole box, byte for byte. More
than one `tref` in a `trak` is `Unsupported("tref")`. Each child of a `tref` must be a whole box
with a 32-bit size of at least 8 and a payload of whole 32-bit track ids, else
`Malformed("tref")`. A non-zero id that is not the id of a track of `movie` is
`Unsupported("tref id")`, whatever the reference type. Ids of 0 are copied.

The writer places them (with `MovieSpec::raw`):

- top level: right after `ftyp`, before `moov` (also those that follow `moov` in the source);
- `moov` level: after `mvex`, the last children of `moov`;
- `trak` level: after `mdia`, in the written `trak` whose track id is the source id (the video
  track and each `CopiedTrack`); the boxes of a source track that is not written are dropped;
- `tref`: in the written `trak` whose track id is the source id, after `tkhd`, `tapt` and `edts`
  and before `mdia`. `MovieWriter::new` refuses a `tref` of a written track that has a non-zero
  id that is not the id of a written track (`Malformed("tref id")`): the caller dropped a track
  that a kept track names.

No offset in the file depends on them: every `tfhd` sets `default-base-is-moof` and `sidx` stays
the last box of the head with `first_offset` 0, so the head only grows by their size. The writer
does not look inside them, with one exception: a box whose 32-bit size is 0 (it runs to the end
of its parent, so it was last there) gets its real size, since a top-level box moves in front of
`moov`; a size past `u32` is then `Unsupported("box size")`. A `meta` whose `iloc` points at file offsets (`MetaBox::iloc_file_offset`,
`Movie::facts`) would point at the wrong bytes in the copy; that check is the caller's.

| Source | Error |
|---|---|
| a box past the end of `r` | `Truncated` |
| the copies above `max_alloc` | `LimitExceeded(Alloc)` |
| the cancel flag (checked before each box) | `Cancelled` |
| a box of size 0 (to the end of its parent) whose real size is past `u32` | `Unsupported("box size")` |
| more than one `tref` in a `trak` | `Unsupported("tref")` |
| a `tref` id other than 0 that is not a track of the movie | `Unsupported("tref id")` |
| a `tref` or a child of it that is not whole as above | `Malformed("tref")` |
| in `MovieWriter::new`, a `tref` id other than 0 that is not a written track | `Malformed("tref id")` |

### Deviations

- `gmhd` is not one of the ISO/IEC 14496-12 media headers (`vmhd`, `smhd`, `hmhd`, `nmhd`,
  `sthd`); a `meta` or `tmcd` track keeps the one the source has, copied as QuickTime writes it.
- `tref` ids of 0 are copied.

### Track aperture

A QuickTime track aperture (`tapt`, track aperture mode dimensions) is a child of the video `trak`
that holds `clef` (clean aperture), `prof` (production aperture) and `enof` (encoded pixels), each
a FullBox with a 16.16 fixed-point width and height. `TrackAperture::read(track)` takes it from
the parsed track (`Track::raw.tapt`; nothing is read from the file). The copy writes a `tapt`
exactly when the source has one (`Av1Track::tapt`), right after `tkhd`, where QuickTime writes
it, with the same children in the same order, each with its version and flags.

`TrackAperture::scaled(src, new)` takes the coded sizes (width, height) of the source and of the
copy and scales every width by `new_w / src_w` and every height by `new_h / src_h`, to the nearest
16.16 value with a half rounding up, in `u128`:

```
v' = (2 * v * new + src) / (2 * src)
```

With `new == src` the values do not change and the `tapt` equals the source's byte for byte, for
a source whose `tapt` and children carry explicit 32-bit sizes (the reader resolves a size of 0
to the space left in the parent; the writer always writes the explicit size).
Vectors: 1920x1080 to 1280x720, `clef` 1920.0 x 1080.0 (`0x07800000` x `0x04380000`) gives
1280.0 x 720.0 (`0x05000000` x `0x02D00000`), and a width of 1916.0 (`0x077C0000`) gives
`(2*0x077C0000*1280 + 1920) / 3840 = 0x04FD5555` (1277.333..., 83711317.33 rounded down).
1920x1080 to 960x540 (halves): a width of `0x00000003` gives `(2*3*960 + 1920) / 3840 = 2`
(1.5 rounded up) and a height of `0x00000001` gives `(2*1*540 + 1080) / 2160 = 1` (0.5 rounded
up).

| Source | Error |
|---|---|
| more than one `tapt` in the track; a `tapt` in a track whose handler is not `vide` or `pict` (`CopiedTrack::read` refuses a `tapt` in an audio track the same way) | `Unsupported("tapt")` |
| a child other than `clef`, `prof`, `enof`, or one of them twice | `Unsupported("tapt")` |
| a child that is not a 20-byte box (32-bit size, version and flags, width, height); a `tapt` with bytes besides its children | `Malformed("tapt")` |
| `scaled` with a source size of 0 or a result past `u32` | `Unsupported("tapt")` |

### Earliest presentation time

The `sidx` `earliest_presentation_time` is on the presentation timeline, after the edit list (14496-12
8.6.6), in the video `mdhd` timescale:

```
EPT = max(0, cts - media_time) + (2 * empty * timescale + mvhd timescale) / (2 * mvhd timescale)
```

`cts` is the least composition time of the first fragment (its first decode time: `av01` samples
have no composition offsets), `media_time` is that of the first edit that is not empty and `empty`
the sum of the empty edits before it (the second term is half up, as the copy keeps the empty
edit and does not shift the media). Without edits `EPT = cts`. When the clamp takes effect
(`media_time > cts`), the `media_time - cts` ticks before the edit come off the first
references' `subsegment_duration` (carried on when they are longer than one fragment), so each
later reference starts where the one before ends
(`EPT + subsegment_duration`) on the same timeline. One function computes both, `earliest` in
`src/movie_write.rs`.

## Rules the writer enforces

| Rule | Source | Error |
|---|---|---|
| `av01` sample flags (14496-12 8.8.3.1): `is_leading`, `has_redundancy`, padding, `degradation_priority` and the reserved bits 0; `sample_depends_on` and `sample_is_depended_on` 1 or 2; a sync sample has `sample_depends_on` 2. Key frame `0x02400000`, inter frame `0x01410000`, inter frame nothing refers to `0x01810000` (`video_flags`) | AV1-ISOBMFF 2.4 (`is_leading` 0 or 2 there; the writer writes 0) | `Malformed("sample flags")` |
| No composition offsets: `cto` 0, `trun` flag 0x800 never set | AV1-ISOBMFF 2.4 | `Malformed("composition offset")` |
| A fragment starts with a sync sample; `cut` of an empty fragment | `sidx` SAP type 1 | `Malformed("fragment start")`, `Malformed("fragment")` |
| No sample at `finish`; an empty sample | - | `Malformed("no samples")`, `Malformed("sample")` |
| A fragment under 2^31 bytes (`data_offset` is signed 32 bits, `referenced_size` 31 bits) | 14496-12 8.8.8, 8.16.3 | `Unsupported("fragment size")` |
| A fragment duration within `u32` (`subsegment_duration`) | 14496-12 8.16.3 | `Unsupported("fragment duration")` |
| At most `min(max_fragments, 65 535)` fragments (`reference_count` is 16 bits) | 14496-12 8.16.3 | `LimitExceeded(Fragments)` |
| Decode times within `i64` (what the reader takes); timescales not 0 | - | `Unsupported("timing")` |
| `mvhd`, `tkhd`, `mdhd` version 0 or 1 of the exact size; track id not 0; `hdlr` one whole box with handler `vide` or `pict`; `av1C` payload at least 4 bytes starting with `0x81`; entry size not 0; `pasp`, `mdcv`, `clli`, `amve`, `dvvC` each one whole box of its type | 14496-12 8.3.2, 8.4.2, 8.2.2; AV1-ISOBMFF 2.3 | `Malformed("mvhd")` and so on, by name |
| The sink fails | - | `Io(kind)` |

Every sum and conversion is checked; a time that needs 64 bits switches `mvhd`, `tkhd`, `mdhd`,
`mehd`, `elst` or `sidx` to version 1. A `mvhd`, `tkhd`, `mdhd` or `mehd` duration of exactly
`0xFFFFFFFF` also takes version 1, since all ones in version 0 means the duration is unknown
(14496-12 8.2.2.3).

## Memory and limits

The writer holds the open fragment (its `trun` records, 12 bytes per sample, and its sample bytes),
8 bytes per written fragment for `sidx`, the samples of the last second for `btrt` (16 bytes each)
and fixed counters. Each buffer is charged to `max_alloc` before it grows (doubling) and the
fragment buffers are given back after each `cut`. `finish` charges the head. The caller's slices
are not charged. `max_fragments` (default 43 200, 24 hours of 2-second fragments) caps the fragment
count. The cancel flag is checked in `new`, `push`, `cut` and `finish`. See docs/limits.md.

## Not written yet

- **Sample groups of `av01`, `sdtp`**: not part of the copy.

## Tests

`tests/movie_write.rs`: golden bytes of a two-fragment file built by hand; a round trip through
`parse_movie` and `read_movie` (entry, children and their bytes, `btrt`, samples, `presentation`,
`sync_sample_at`, `sync_samples`, box order, every `sidx` field); durations and the version
switches near `u32::MAX`; every error without a panic and the spent writer; `max_fragments`,
`max_alloc` at its exact bound, cancel; a property test of random streams. The unit tests in
`src/movie_write.rs` pin the fragment size at 2^31, the earliest presentation time, the `tkhd`
duration, the `btrt` window boundary and the flag rules. The audio tests: `copy_edits` on the
vector above (60 at `mvhd_ts` 600, 100 at 1000), with an empty edit added (`E` = 26: refused at
`S` = 10, kept at `S` = 0 as `[(26, -1), (100, 0)]`, decode and composition times; `p0` -5
refused with the lead, copied with `media_time` 5 without; `E` = 7, `E` = 0, `seg` 0), with a source
`media_time` of 5 and `S = 0`, and every `Unsupported` shape; a synthetic AAC source (an empty
edit and a rate-1 edit, an ffmpeg-style `roll` group of runs 2 x 1, 1 x 0, 3 x 1) copied across
three fragments and read back (entry, `hdlr` and `sgpd` bytes, the empty edit and the offset edit,
decode times (the source's), durations with the last one, flags, the `sbgp` of each `traf`, the
`iso6` brands, the exact bytes of an audio `traf`), and the `iso5` brands without groups; every
`CopiedTrack::read` error, `wave`, `traf`-level `sgpd`, `saiz` and
`sdtp`, a group index above 0xFFFF and the edit lists it refuses included; the writer's audio
errors. The raw-box tests: a source with a top-level `uuid` and `udta`, `moov`-level `udta`
(with a `meta` inside), `meta` and `uuid`, and `udta`/`uuid` in the video and audio `trak`,
copied and read back through the reader, every box byte for byte by its path and in its place,
the `meta` inside the `udta` copied once, the sample bytes and `sidx` of the copy still right;
a box past the end of the file (`Truncated`), a top-level box of size 0 given its real size,
`max_alloc` one byte short, cancel. The `mebx`, `tmcd` and `tref` tests: a `meta` + `mebx` +
`gmhd` track, a `tmcd` + `tmcd` track and one with `nmhd` copied and read back (`hdlr`, media
header and entry bytes, no `smhd`), the order of the copied tracks in `moov`, `mvex` and each
`traf`, every refused kind, box and entry count, the edit length rule (equal, shorter, one tick
short, rounded up, with an empty edit, `seg` 0, no samples), an `mdhd` timescale of 0, `tref`
placed before `mdia`, a `tref` id of 0, every `tref` error and a `tref` that names a track the
caller dropped. The `tapt` tests: unscaled byte for byte, scaled 1920x1080 to 1280x720 and to 960x540 (the vectors above),
every `Unsupported` and `Malformed` shape, `tapt` in an audio track. The audio track tests: the edit length rule for audio (shorter, rounded up, one tick too long, `seg` 0), every box of the list in its own parent, `udta`, `smhd` and `sgpd` in a wrong one, two media headers, one of another kind, a box not in the list, padding at every level and the `smhd` balance. The unit tests also pin the edit rule and the half-up earliest presentation time. A video copy with a lead goes
through the writer (`elst` bytes, `tkhd`, `sidx` EPT 16). `tests/alloc.rs` checks that 1000
fragments cost no more heap than 10 beyond their `sidx` entries. The CI oracle rewraps the `av01`
tracks of the corpus, with their `soun` tracks when all of them can be copied, and compares them
with ffprobe and ffmpeg, audio packets included (docs/parity.md, "Fragmented MP4 writer"). The
corpus has no `av01` MP4 with audio, so the oracle also muxes each `av01` MP4 with a corpus AAC
track by stream copy and rewraps that.
