# Fragmented MP4 writer

`isobmff::MovieWriter` (`src/movie_write.rs`) writes an `av01` video track as a fragmented MP4 file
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
    pub clap: Option<Clap>,                        // written from the values
}
pub struct MovieSpec<'a> { pub mvhd: &'a [u8], pub video: Av1Track<'a> }  // mvhd: Movie::mvhd payload
pub struct WriteSample { pub duration: u32, pub cto: i32, pub flags: u32 }
pub fn video_flags(sync: bool, intra: bool, unreferenced: bool) -> u32;

impl<'a, W: Write> MovieWriter<'a, W> {
    pub fn new(body: W, spec: &'a MovieSpec<'a>, limits: &Limits, cancel: &'a AtomicBool) -> Result<Self, Error>;
    pub fn push(&mut self, track_id: u32, s: WriteSample, data: &[u8]) -> Result<(), Error>; // into the open fragment
    pub fn cut(&mut self) -> Result<(), Error>;          // writes moof + mdat of the open fragment to `body`
    pub fn finish(self) -> Result<(Vec<u8>, W), Error>;  // cuts the last fragment; returns the head and the sink
}
```

The reader gives the source headers: `Movie::mvhd` and `Track::mdhd` are payload extents, like
`Track::tkhd`; `Track::hdlr` is the whole box.

## Caller contract

- **Track ids are the source's.** The writer reads the track id from `tkhd` and writes it in `tfhd`,
  `trex` and `sidx`; `push` takes it and refuses another.
- **Durations come with the samples**, not decode times: the caller pushes a sample once the next
  one is known (one frame of look-ahead). Decode times are `start` plus the running sum. The last
  duration is what is left of the presentation and may be 0.
- **Fragments are the caller's**: `cut` ends the open fragment. Each fragment starts with a sync
  sample (SAP type 1, so a reader can seek to any `sidx` reference).
- **The headers are copied**: `mvhd`, `tkhd` and `mdhd` keep every field of the source (flags,
  creation and modification times, matrix, timescales, language, next track id) except the
  duration, and `tkhd` the width and height. `hdlr` is copied whole.
- **The writer adds no metadata** of its own: no `udta`, no software name, no timestamps.

After any `Err` the writer is spent: every later call returns `Malformed("writer")`.

## Layout

Head:

```
ftyp  major 'iso5', minor 0, compatible 'iso5' 'iso6' 'av01'
moov
  mvhd   source payload, duration = the largest tkhd duration (version 1 only when a time needs 64 bits)
  trak   tkhd (source payload; duration; width and height; version by value)
         edts/elst only when edits is not empty (version 1 if a segment_duration needs 64 bits
               or a media_time does not fit i32)
         mdia: mdhd (source payload; duration = sum of the sample durations; version by value),
               hdlr (copied),
               minf: vmhd (version 0, flags 1, graphicsmode and opcolor 0),
                     dinf/dref (1 entry)/'url ' (flags 1: the data is in this file),
                     stbl: stsd (1 entry), stts, stsc, stsz, stco (all empty)
  mvex   mehd (fragment_duration = the mvhd duration, version by value),
         trex per track (default_sample_description_index 1, other defaults 0)
sidx  version 0 (1 when the earliest presentation time needs 64 bits), reference_ID = the video
      track id, timescale = the video mdhd timescale, first_offset 0, one reference per fragment:
      reference_type 0, referenced_size = moof + mdat bytes, subsegment_duration = the sum of the
      fragment's durations (the first less any media before the first edit), starts_with_SAP 1, SAP_type 1, SAP_delta_time 0
```

Body, per fragment:

```
moof  mfhd (sequence_number from 1), one traf:
        tfhd   flags 0x020000 (default-base-is-moof only)
        tfdt   version 1, baseMediaDecodeTime = start + the durations before the fragment
        trun   version 0, flags 0x000701: data_offset, then duration, size and flags per sample
mdat  32-bit size, the sample bytes in order
```

One `traf` with `n` samples gives a `moof` of `88 + 12n` bytes and a `data_offset` of `96 + 12n`. A
`sidx` is `32 + 12k` bytes for `k` fragments (version 0), `40 + 12k` (version 1).

The `av01` sample entry (AV1-ISOBMFF 2.2.4): `data_reference_index` 1, `entry_width` and
`entry_height`, resolution 72 dpi (`0x00480000`), `frame_count` 1, compressorname `"\012AOM Coding"`,
depth `0x0018`, `pre_defined` -1. Then its children in this order: `av1C`, `colr` `nclx`, `clli`,
`mdcv`, `amve`, `pasp`, `clap`, `btrt`. Neither specification fixes an order; this is the order
ffmpeg's mov muxer writes.

`btrt` (14496-12 8.5.2.2): `bufferSizeDB` is the largest sample; `maxBitrate` is 8 times the most
bytes of the samples whose decode time is in a 1-second window `(p - timescale, p]` ending at a
sample; `avgBitrate` is `ceil(8 * bytes * timescale / mdhd duration)` (0 when the duration is 0).

There are no `tfhd` or `trex` defaults: every per-sample field is in `trun`, so the bytes depend on
the samples only.

### Brands

`iso5` signals `default-base-is-moof`, which brands before `iso5` cannot, so none of them is listed;
`iso6` is the structural brand AV1-ISOBMFF 2.1 recommends; `av01` is required by AV1-ISOBMFF 2.1.

### Durations

- `mdhd`: the sum of the sample durations.
- `tkhd`: the sum of the `segment_duration`s of the edit list; without edits, the `mdhd` duration
  converted to the `mvhd` timescale, rounded up.
- `mvhd` and `mehd`: the largest `tkhd` duration.

### Earliest presentation time

The `sidx` `earliest_presentation_time` is on the presentation timeline, after the edit list (14496-12
8.6.6), in the video `mdhd` timescale:

```
EPT = max(0, cts - media_time) + floor(empty * timescale / mvhd timescale)
```

`cts` is the least composition time of the first fragment (its first decode time: `av01` samples
have no composition offsets), `media_time` is that of the first edit that is not empty and `empty`
the sum of the empty edits before it. Without edits `EPT = cts`. When the clamp takes effect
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
| `mvhd`, `tkhd`, `mdhd` version 0 or 1 of the exact size; track id not 0; `hdlr` one whole box with handler `vide` or `pict`; `av1C` payload at least 4 bytes starting with `0x81`; entry size not 0; `pasp`, `mdcv`, `clli`, `amve` each one whole box of its type | 14496-12 8.3.2, 8.4.2, 8.2.2; AV1-ISOBMFF 2.3 | `Malformed("mvhd")` and so on, by name |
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

- **Other tracks**: an AAC audio track copied from the source (its sample entry, `sgpd` and
  `sbgp`, edit list) and the edit-list rule for a copy whose decode times are shifted.
- **Raw metadata**: `udta`, `meta` and `uuid` boxes of the source at the file, `moov` and `trak`
  levels.
- **`tref`, `tapt`, sample groups of `av01`, `sdtp`**: not part of the copy.

## Tests

`tests/movie_write.rs`: golden bytes of a two-fragment file built by hand; a round trip through
`parse_movie` and `read_movie` (entry, children and their bytes, `btrt`, samples, `presentation`,
`sync_sample_at`, `sync_samples`, box order, every `sidx` field); durations and the version
switches near `u32::MAX`; every error without a panic and the spent writer; `max_fragments`,
`max_alloc` at its exact bound, cancel; a property test of random streams. The unit tests in
`src/movie_write.rs` pin the fragment size at 2^31, the earliest presentation time, the `tkhd`
duration, the `btrt` window boundary and the flag rules. `tests/alloc.rs` checks that 1000
fragments cost no more heap than 10 beyond their `sidx` entries. The CI oracle rewraps the `av01`
tracks of the corpus and compares them with ffprobe and ffmpeg (docs/parity.md, "Fragmented MP4
writer").
