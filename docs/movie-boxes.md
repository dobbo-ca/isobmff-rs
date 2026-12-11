# Movie boxes: sample-entry children and raw metadata extents (build spec)

Part of "MP4/MOV tracks" in docs/design.md. A caller that copies or re-encodes a video must know, before it
decodes anything, which boxes a source carries: the children of the video sample entry, `tapt`, and the
metadata boxes it has to copy byte for byte. This page adds those facts to `Movie`. isobmff-rs reports
facts and decides nothing: which children are allowed, and what to do with a second `colr`, belongs to the
caller. Nothing here writes a file. It is built in three PRs (end of page).

Specs: ISO/IEC 14496-12 (ISOBMFF, "14496-12"), QuickTime File Format (QTFF), ISO/IEC 23091-2 (CICP, formerly
23001-8) = ITU-T H.273 for colour code points, SMPTE ST 2086 (`mdcv`), CTA-861.3 (`clli`), Dolby Vision
streams within the ISO base media file format (`dvcC`, `dvvC`).

## What is new

```
src/movie/
  entry.rs   VideoEntry, Colr, Pasp, Mdcv, Clli, Amve, Btrt, Fiel, RawBox, ChildCounts: parsers of the listed children
  raw.rs     RawBoxes, MetaBox, Tapt, ApertureDim: udta/meta/uuid/tref/tapt per level; the meta scan; BoxFacts; children()
```

Types are re-exported from the crate root. Every struct is plain data: numbers, `FourCc`, `Extent`. No payload
bytes are copied and none appear in `Debug` output beyond what these fields hold (the ICC bytes of a `colr`
are never read; only the colour type is kept).

## Sample-entry children (`SampleEntry::video`)

`SampleEntry` gains `pub video: Option<VideoEntry>`, `Some` for every visual entry (handler `vide`, `pict` or
`auxv`, as today), built in `parse_entry` from the same children walk that fills `boxes`. `boxes` is unchanged
and stays the ordered list of every child, so a caller can check order and position.

```rust
pub struct VideoEntry {
    // The FIRST child of each type; None when absent or when that first child does not parse.
    pub colr: Option<Colr>, pub pasp: Option<Pasp>, pub clap: Option<Clap>,   // Clap: the existing struct
    pub mdcv: Option<Mdcv>, pub clli: Option<Clli>, pub amve: Option<Amve>,
    pub btrt: Option<Btrt>, pub fiel: Option<Fiel>,
    pub dvcc: Option<RawBox>, pub dvvc: Option<RawBox>,   // raw: the Dolby Vision parser lives in dovi-rs
    pub counts: ChildCounts,
    pub invalid: Option<FourCc>,   // type of the first child (of the types above) whose payload did not parse
}
pub struct RawBox { pub kind: FourCc, pub whole: Extent, pub payload: Extent }

/// How many children of each type the entry has (saturating u32), in the crate's own known set.
pub struct ChildCounts {
    pub hvcc: u32, pub avcc: u32, pub av1c: u32, pub vvcc: u32, pub dvcc: u32, pub dvvc: u32,
    pub colr_nclx: u32, pub colr_nclc: u32, pub colr_icc: u32, pub colr_other: u32,   // by colour_type
    pub pasp: u32, pub clap: u32, pub mdcv: u32, pub clli: u32, pub amve: u32, pub btrt: u32, pub fiel: u32,
    pub lhvc: u32, pub vexu: u32,     // layered / stereo (spatial) video: a fact, not an error here
    pub gama: u32,                    // QTFF gamma
    pub other: u32,                   // every child of any other type, `uuid` and vendor boxes included
    pub first_other: Option<FourCc>,
}
impl SampleEntry { pub fn config_count(&self) -> u32; } // hvcc + avcc + av1c + vvcc
```

Reading it: a caller whose allow-list is "one codec config, `dvcC`/`dvvC`, `colr` nclx/nclc, `pasp`, `clap`,
`mdcv`, `clli`, `amve`, `btrt`, `fiel`, each at most once, nothing else" checks `counts.other == 0`, `gama == 0`,
`lhvc == 0`, `vexu == 0`, `colr_icc == 0`, `colr_other == 0`, every other count at most 1, `config_count() == 1`.
That list is the caller's; the crate's "known set" is only the types it parses or names.

### Layouts

All children are plain `Box` (no version/flags) except where noted. Integers are big endian. Trailing bytes after
the fields are ignored, like the tables in "How tables are stored". A payload shorter than the fields is
reported (below), never an error.

| Child | Payload | Type | Spec |
|---|---|---|---|
| `colr` | `colour_type` fourcc, then `nclx`: `u16 colour_primaries, u16 transfer_characteristics, u16 matrix_coefficients, u8 full_range_flag` (bit 7; 7 reserved bits); `nclc`: `u16, u16, u16` (primaries, transfer, matrix, QuickTime indexes, no range bit); `prof`/`rICC`: ICC bytes (not read) | `Colr::{Nclx{primaries, transfer, matrix, full_range}, Nclc{primaries, transfer, matrix}, Icc(FourCc), Other(FourCc)}` | 14496-12 clause 12.1.5; code points ISO/IEC 23091-2 and H.273; QTFF "Color parameter atom" for `nclc` |
| `pasp` | `u32 hSpacing, u32 vSpacing` | `Pasp { h_spacing, v_spacing }` | 14496-12 12.1.4 |
| `clap` | `u32 widthN, widthD, heightN, heightD; i32 horizOffN; u32 horizOffD; i32 vertOffN; u32 vertOffD` (32 bytes) | the existing `Clap`, same parser as HEIF; zero denominators are kept | 14496-12 12.1.4 |
| `mdcv` | `u16 display_primaries_x, display_primaries_y` for each of 3 colours (in the order of H.265 D.3.28: green, blue, red for RGB; units 0.00002), `u16 white_x, white_y`, `u32 max_luminance` (0.0001 cd/m2), `u32 min_luminance` (24 bytes) | `Mdcv { primaries: [(u16, u16); 3], white: (u16, u16), max_luminance: u32, min_luminance: u32 }` | SMPTE ST 2086; 14496-12 12.1.5 |
| `clli` | `u16 max_content_light_level, u16 max_pic_average_light_level` (4 bytes, cd/m2) | `Clli { max_cll, max_fall }` | CTA-861.3; 14496-12 12.1.5 |
| `amve` | `u32 ambient_illuminance` (0.0001 lux), `u16 ambient_light_x, u16 ambient_light_y` (0.00002, CIE 1931) (8 bytes) | `Amve { illuminance, x, y }` | 14496-12 amendment for `AmbientViewingEnvironmentBox`; H.265 D.3.39 |
| `btrt` | `u32 bufferSizeDB, u32 maxBitrate, u32 avgBitrate` (12 bytes) | `Btrt { buffer_size, max_bitrate, avg_bitrate }` | 14496-12 8.5.2 |
| `fiel` | `u8 fields` (1 progressive, 2 interlaced), `u8 detail` (fields = 1: 0 only one field; fields = 2: 1 T displayed and stored first, 6 B displayed and stored first, 9 B displayed earliest and T stored first, 14 T displayed earliest and B stored first) (2 bytes) | `Fiel { fields, detail }`; `Fiel::is_progressive()` is `fields == 1` | QTFF "Field/Frame Information" |
| `dvcC`, `dvvC` | 24 bytes (Dolby Vision configuration record: `dv_version_major/minor`, profile, level, `rpu_present`, `el_present`, `bl_present`, `dv_bl_signal_compatibility_id`, reserved) | `RawBox`: not parsed here; a payload under 24 bytes is `None` and sets `invalid` | Dolby Vision ISOBMFF binding |
| `lhvC`, `vexu`, `gama`, `hvcC`, `avcC`, `av1C`, `vvcC` | not parsed here beyond what `Property` already does | counted only | 14496-15; QTFF; AV1-ISOBMFF |

A fixed-size payload is the minimum, not the exact length.

### Parse error, or reported

| Situation | Result |
|---|---|
| A child header past the entry end (box structure) | `Malformed("stsd")`, as today; the whole parse fails |
| `max_properties`, `max_boxes`, `max_alloc`, cancel | the existing `LimitExceeded` / `Cancelled`, as today |
| A listed child whose payload is shorter than its fields | the typed field is `None`, `invalid` is set, the count still counts it |
| A `colr` shorter than 4 bytes (no `colour_type`) | counted in `colr_other`, `invalid` is `colr` |
| A second child of a listed type | counted (`counts.x == 2`); the typed field holds the first |
| A child of an unknown type, `uuid`, vendor box | `counts.other`, `first_other` |
| ICC `colr`, MOV `gama`, `lhvC`, `vexu` | counted in their own field |
| An entry with no children, or children after a QuickTime 4-byte terminator | as today (`lenient_tail`) |

`VideoEntry` allocates nothing from the input: fixed-size fields only. The children walk is the one that exists,
so `max_properties` keeps counting every child of every entry, listed or not.

## Raw extents at three levels

Every box below is also still in `other_boxes` (unchanged). The new lists give the boxes by type with the
structure a caller needs, so it need not scan `other_boxes`. Extents are whole boxes (header included), in file
order, absolute file offsets, so a copier can stream them.

```rust
pub struct RawBoxes {                     // one per level
    pub udta: Vec<Extent>,                // every udta (more than one is a fact the caller may reject)
    pub meta: Vec<MetaBox>,
    pub uuid: Vec<Extent>,
    pub tref: Vec<Extent>,                // trak level only; empty at the others
    pub tapt: Vec<Tapt>,                  // trak level only; empty at the others
}
pub struct MetaBox {
    pub whole: Extent,
    pub handler: Option<FourCc>,          // the `hdlr` child's handler_type (`mdta`, `mdir`, ...); None without one
    pub keys: Vec<Extent>,                // `keys` children (QTFF metadata keys), whole boxes
    pub ilst: Vec<Extent>,                // `ilst` children, whole boxes
    pub form: MetaForm,                   // FullBox, Plain, or Unknown (first word fits neither; see Layouts)
    /// Some(true): an `iloc` item has an extent with construction_method 0, whatever its length (length 0 =
    /// "to the end of the file", 14496-12 8.11.3, so still a file offset). Some(false): `iloc` read, no such
    /// extent (including extent_count 0), or no `iloc`. None: the box could not be read (see Layouts).
    pub iloc_file_offset: Option<bool>,
    pub in_udta: bool,                    // the `meta` is a child of a `udta` at that level, not of the level itself
}
pub enum MetaForm { FullBox, Plain, Unknown }
pub struct Tapt { pub whole: Extent, pub children: Vec<ApertureDim> }   // children in file order
pub struct ApertureDim {
    pub kind: FourCc,                     // `clef`, `prof`, `enof`, or any other type found there
    pub whole: Extent,
    pub dims: Option<(u8, u32, u32, u32)>, // (version, flags, width, height); None if the payload is too short
}
```

New public fields: `Movie::top: RawBoxes` (top-level boxes; `tref`, `tapt` empty), `Movie::moov: RawBoxes` (children
of `moov`), `Track::raw: RawBoxes`, `Movie::fragment_other_from: usize`, the index in `Movie::other_boxes` where
the children of `moof` boxes start (everything before it is top level or a `moov` child), and
`Track::fragment_other_from: usize`, the same boundary in `Track::other_boxes` (entries from it on come from
`traf` children of every fragment). `Track::hdlr: Extent` keeps the whole `mdia/hdlr` box. Fragment-level `meta`
(a child of `moof` or `traf`, or of a `udta` there) is scanned too and listed in `Movie::frag_meta: Vec<MetaBox>`;
fragment-level `udta`/`uuid` stay in `other_boxes` only.

`meta` boxes scanned (and so covered by `meta_file_offset`): a direct child of the file, `moov`, `trak`, `moof`
or `traf`, and a `meta` that is a direct child of a `udta` that is a direct child of one of those (`in_udta`).
Deeper nesting is not scanned; such a `meta` is inside a listed extent and the caller can run `children` on it.
No `meta` outside these positions is read by the crate at all.

`Movie::tail: Option<Extent>`: the bytes after the last complete top-level box, `None` when the top-level boxes
end exactly at the file length. The walk that ends on a damaged tail after `moov` (a box header or size that
runs past EOF, trailing vendor bytes shorter than a header) sets it to the rest of the file. A top-level
box that runs past EOF before `moov` stays `Truncated`, as today. The caller's container rule (top-level boxes
tile the file, nothing trails) is `tail.is_none()`.

`Movie::mvhd: Extent` (empty, offset and length 0, without `mvhd`) and `Track::mdhd: Extent` are the payloads of
`mvhd` and `mdhd`, like `Track::tkhd`. A copy that keeps the source headers passes these bytes to the fragmented
MP4 writer (docs/fmp4-writer.md), which writes the durations anew; the `tkhd` duration is the presented
duration, an edit with `segment_duration` 0 counted from its `media_time` to the end of the media.

### Layouts

- `udta`, `uuid`, `tref`: not parsed; the extent is the product. A `moov/udta` or `trak/udta` is walked by the
  caller (`children`, below) when it must compare items.
- `meta`, two forms. ISO (14496-12 8.11.1) and iTunes: FullBox, so a zero `u32` (version 0, flags 0) precedes
  the children. QuickTime `mdta` metadata (QTFF "Metadata"): a plain box, children start at the payload. The rule:
  first `u32` of the payload equal to 0 is `MetaForm::FullBox`; 8 or more, at most the payload length, and
  with children that tile the payload (a first pass that counts nothing) is a child size (`Plain`); anything
  else (a non-zero version or flags, 1 to 7, or a payload shorter than 4 bytes, which includes an empty `meta`)
  is `Unknown`: no children are read, `handler` is `None`, `keys` and `ilst` are empty and `iloc_file_offset` is
  `None`. It is a fact, not an error. A `meta` with a `size = 1` first child is likewise `Unknown` in the plain
  form (never seen).
  Children read: `hdlr` (FullBox: version/flags, `u32 pre_defined`, `u32 handler_type`) gives `handler`; `keys`
  and `ilst` give extents; other children are not listed (they are inside `whole`). Their payloads are not
  parsed: `keys` (FullBox: `u8 version, u24 flags, u32 entry_count`, then per entry `u32 key_size`,
  `u32 key_namespace`, key value) and `ilst` items (box type = 1-based key index, holding a `data` box) are
  compared byte for byte by the caller.
- `iloc` inside `meta` (14496-12 8.11.3), only to set `iloc_file_offset`: v0 has no `construction_method`
  (always file offsets), v1 and v2 read it from the item (low 4 bits of the `u16`). Parsed with checked
  arithmetic and no allocation: `item_count` is checked against the payload size before the loop, each item is
  stepped with `offset_size`, `length_size`, `base_offset_size`, `index_size`, the cancel flag is checked every
  4096 items. Any item with at least one method-0 extent (v0, or v1/v2 with `construction_method` 0), of any
  length, gives `Some(true)`; `extent_count` 0 alone gives `Some(false)`. An `iloc` that does not parse (bad field
  width, count past the payload, truncated item) gives `None`, never `Some(false)`, and the parse goes on: the
  crate reports facts about boxes it only lists, so a damaged `meta` must not fail files that parse today. Only
  limits, cancel and box-structure overruns are errors. With several `iloc` in one `meta`, any `Some(true)` wins,
  then any `None`, else `Some(false)`.
- `tapt` (QTFF "Track Aperture Mode Dimensions"): children `clef`, `prof`, `enof`, each a FullBox:
  `u8 version, u24 flags, u32 width, u32 height`, width and height 16.16 fixed point (12-byte payload). Kept raw
  as integers; the caller scales them. Order and repeats are kept (`children` is a list). A `tapt` under any
  track is listed; "video track only" is the caller's rule (`Track::handler`).

### Where each is searched

| Box | Level | Searched in |
|---|---|---|
| `udta`, `meta`, `uuid` | file | top-level boxes |
| `udta`, `meta`, `uuid` | moov | children of `moov` |
| `udta`, `meta`, `uuid`, `tref`, `tapt` | trak | children of `trak` |
| `keys`, `ilst` | file, moov, trak | children of that level's `meta` |

`udta/meta` (the iTunes `moov/udta/meta/ilst`) is inside the `udta` extent; it is listed in the same level's
`meta` with `in_udta = true`, with its `keys` and `ilst`. Fragment `meta` is in `Movie::frag_meta`.

## Facts for the allow-list

```rust
impl Movie {
    pub fn facts(&self, rebuilt: &[FourCc]) -> Result<BoxFacts, Error>;
}
pub struct BoxFacts {
    pub video_tracks: u32,        // tracks with handler `vide`
    pub emsg: u32, pub prft: u32, // boxes of those types in the top-level scan (before and after `moov`); a misplaced `moov` child of that type counts too
    pub meta_file_offset: Option<bool>, // over every scanned MetaBox (file, moov, trak, moof, traf, and their udta):
                                        // Some(true) if any is Some(true); else None if any is None; else Some(false)
    pub tail: Option<Extent>,     // Movie::tail, repeated so the allow-list reads one struct
    pub raw_bytes: u64,           // see below
}
```

`raw_bytes` is the sum of the whole-box lengths of every box in `other_boxes[..fragment_other_from]` and in
every `Track::other_boxes[..fragment_other_from]` whose type is not in `rebuilt` (`traf` children never count),
plus, for the boxes the crate parses but a copier writes raw, the `SampleEntry::range` of every entry of every
non-video track and `Track::hdlr` of every track (a type in `rebuilt` skips the matching part, `stsd` or `hdlr`). The caller passes the types it writes itself
(`mdat free skip wide pnot mvex sidx styp mfra mfro ssix` and the track tables) and compares the result with
its own cap (16 MiB for the video copier). The sum is `u64` with `checked_add`; an overflow, which a real file
cannot reach, is `Malformed("moov")`. isobmff-rs has no cap of its own for it: the extents cost memory
proportional to the box count only, which `max_boxes` and `max_alloc` already bound; the bytes themselves are
never read. `video_tracks` counts tracks, not tracks with samples ("empty track counts as none" is the
caller's rule, it has `Track::sample_count`).

`children` lists one level of an extent, so the caller can walk `moov/udta/meta/ilst` item by item without a
second box reader:

```rust
pub fn children<R: Read + Seek>(r: R, within: Extent, limits: &Limits, cancel: &AtomicBool)
    -> Result<Vec<(FourCc, Extent)>, Error>;   // the boxes in the payload of `within`, whole-box extents
```

`within` is the whole box of a container (it skips the header and, for `meta`, the FullBox word by the same
rule; a `meta` of form `Unknown` lists nothing; a video sample entry, `SampleEntry::range` of a track
whose handler is `vide`, skips the 78 bytes of SampleEntry and VisualSampleEntry fields after the header,
14496-12 12.1.3, so the list is the children that `ChildCounts` counts, in file order); it must lie in the
file (else `Truncated`). `children` has no `Movie`, so it knows a video sample entry by its box type (a fixed list:
`avc1`-`avc4`, `hvc1`, `hev1`, `av01`, `vvc1`, `vvi1`, `dvh1`, `dvhe`, `dvav`, `dva1`, `dav1`, `mp4v`, `encv`, `resv`, the ProRes
types, `jpeg`, `mjp2`, `s263`, `vp08`, `vp09`, `VP80`, `VP90`, `aprn`, `aprh`, `apv1`, `hvc2`, `hev2`, `lhv1`, `lhe1`, `avs3`, `uncv`, `mjpa`, `mjpb`, `dvc `, `dvcp`, `raw `,
`2vuy`, `v210`, `h263`, `H263`, `AVdn`, `xdvc`); a video entry of a type not on the list is walked from its payload and returns a wrong list
(one bogus child, or an error), not the `ChildCounts` children. A checker that walks the same bytes with its own reader can compare its list
(types, order, extents) with this one. The walk uses
`lenient_tail`: a trailing 4-byte zero (the QuickTime `udta` terminator) ends it without error. Headers are read up to 32 bytes at a time (so a `uuid` header decodes); the Vec is charged;
`max_boxes` and cancel apply.

## Limits, arithmetic, cancel

No new `Limits` field and no new `Limit` variant.

- `max_properties`: unchanged, still every sample-entry child.
- `max_boxes`: the `meta` scan and the `tapt` walk count their boxes like every other walk; `max_depth` applies
  (`meta` child = depth of `meta` + 1).
- `max_alloc`: `RawBoxes` vectors, `MetaBox` lists, `Tapt::children` and the result of `children` are charged
  with the doubling pattern of `meta/mod.rs`, and stay in `Stats::alloc`. `VideoEntry` is fixed size and is
  counted with `SampleEntry`.
- `max_moov_bytes`: the `moov` copy of `read_movie` already holds everything the new scan reads for the
  `moov` and `trak` levels.
- `max_meta_bytes` (64 MiB, existing): `read_movie` copies each top-level `meta` under it, charged, scans it,
  and gives the copy back (as it does for `moov`); `parse_movie` slices the caller's bytes. A top-level `meta`
  above the cap is `LimitExceeded(MetaBytes)`. Fragment-level `meta` is inside the `moof` copy
  (`max_moov_bytes`). The rustdoc of `Limits::max_meta_bytes` and the docs/limits.md row now say it also bounds
  `read_movie`'s top-level `meta` copy.
- Arithmetic: every offset, length and sum is `u64` with `checked_*`; `iloc` field widths come from the
  `offset_size` family (0, 4, 8) and an other value makes `iloc_file_offset` `None`. The crate lints (`indexing_slicing`,
  `arithmetic_side_effects`) apply as everywhere.
- Cancel: checked at each box of the scan (existing `Boxes`) and every 4096 `iloc` items.
- Errors carry a token and nothing from the file: no new `Malformed` token: an unreadable `meta`/`iloc`/`tapt` child is a fact (`Unknown`, `None`), not an error. No key, value,
  name or payload byte reaches an error, `Debug` output or a test failure message.

## Fuzz and tests

Fuzz: `movie` and `movie_read` (whole files) already reach every new path through `parse_movie`/`read_movie`; their
body is extended to call `facts(&[])` and `children` on every extent of every `RawBoxes`, `read_movie` equality now
covers the new fields and the top-level `meta` copy. One new target `movie_entry` (`__fuzz::entry`): a raw visual
sample-entry payload (the 78 fixed bytes then children), through `parse_entry` with small `Limits`; checks no panic
and that `counts` (the `colr_*` buckets, with a type-less `colr` in `colr_other`, included) sum to the number of children walked. One new target `movie_meta` (`__fuzz::meta`): a `meta`
payload through the scan with a `trak`-level wrapper. Payload seeds in `tests/fuzz/payload-seeds/movie_entry` and
`movie_meta`: one entry per listed child, a plain and a FullBox `meta` with `hdlr`, `keys`, `ilst`, `iloc` v0, v1,
v2. The fuzz.yml matrix and docs/fuzzing.md gain the two targets.

Tests (`tests/movie.rs`, small builders `entry_box(kind, payload)`, `meta_box(full: bool, children)`,
`tapt_box(children)` that make the bytes in the test; no external fixture, nothing from the corpus):

- each listed child: exact values from hand-computed bytes; a payload one byte short sets `invalid` and leaves
  the field `None`; trailing bytes ignored.
- `colr`: `nclx` with and without the range bit, `nclc`, `prof`, `rICC`, an unknown type, a 2-byte payload
  (`colr_other`, `invalid`).
- `fiel`: details 0, 1, 6, 9, 14 keep their raw values.
- counts: two `colr` of different types, two `mdcv`, `uuid` and a vendor type in `other`, `gama`, `lhvC`,
  `vexu`, the QuickTime terminator after the children, a non-visual entry (`video` is `None`).
- `tapt`: all three children, a repeated child, an unknown child, a short child, a `tapt` on an audio track,
  none.
- `meta`: FullBox and plain forms, a bad first word, an empty 8-byte `meta` and one with a non-zero flags word
  (`Unknown`, `None`, parse succeeds), `hdlr` handlers, `keys`/`ilst` extents equal to the box ranges, a `meta` at
  file, moov, trak, moof and traf level and under a `udta` at each (`in_udta`), `iloc` v0 (`Some(true)`), v1 method 0,
  v1 method 0 with extent length 0 (`Some(true)`), v1 method 1 (`Some(false)`), v2, an item with zero extents
  (`Some(false)`), a count that does not fit (`None`, parse succeeds); `facts().meta_file_offset` for each.
- `udta`, `uuid`, `tref` extents at each level and both `fragment_other_from`; `facts` with and without `rebuilt`,
  `raw_bytes` with a `traf` `uuid` (not counted), a non-video `stsd` entry and `hdlr` (counted),
  `emsg` and `prft` before and after `moov`.
- `tail`: `None` for a file that tiles exactly; `Some` for a vendor trailer after `moov` and for a box
  truncated after `moov`; `Truncated` still for a box truncated before `moov`.
- `children` on a `udta` that ends with the 4-byte zero terminator.
- `read_movie` equals `parse_movie` on all of the above, `stats` included; a top-level `meta` above
  `max_meta_bytes`; `max_properties`, `max_boxes`, `max_depth` and `max_alloc` at the exact bound; cancel set
  before the call; `children` on a `meta` of both forms, on an extent past the file.
- an end-to-end test over a built phone-like file (HLG `colr`, `mdcv`, `clli`, `btrt`, `dvvC`, moov `meta` with
  `mdta`/`keys`/`ilst`, `udta`, `uuid` at top level, two audio tracks) that checks every field in one place.
- `tests/alloc.rs`: the heap the result keeps stays within `stats.alloc` plus the slack, for a file with many
  `udta`/`meta`.

Parity: the ffprobe gate compares samples only and is unchanged; this work adds no oracle line.

## PRs

1. **Sample-entry children** (S). `entry.rs`, `SampleEntry::video`, `ChildCounts`, `config_count`; tests for the
   child layouts and counts; `__fuzz::entry`, the `movie_entry` target and seeds; the table above into
   docs/design.md ("Boxes parsed and boxes kept raw"), docs/testing.md, docs/fuzzing.md, docs/limits.md.
2. **Raw extents and `meta`/`tapt` scan** (M). `raw.rs`: `RawBoxes` at the three levels, the `meta` scan (both
   forms, `hdlr`, `keys`, `ilst`, `iloc` flag), `tapt`; the top-level `meta` copy in `read_movie`;
   both `fragment_other_from`, `Track::hdlr`, `Movie::frag_meta`, `Movie::tail`; `__fuzz::meta`, `movie_meta`,
   seeds; `read_movie` equals `parse_movie`; limit and cancel tests; alloc test; the `Limits::max_meta_bytes`
   rustdoc and docs/limits.md row for the `read_movie` copy.
3. **Facts and `children`** (S). `Movie::facts`, `BoxFacts`, `children`; the end-to-end test; a test that
   `children` over a video `SampleEntry::range` (with an ICC `colr`, a duplicate and an unknown child) lists
   every child in file order with the extents a byte-level walk finds, and agrees with `ChildCounts`; the `movie` fuzz
   body extended; doc updates for the whole page (design.md pointer and module layout).

PR 1 and PR 2 are independent (PR 2 touches `Movie`/`Track`, PR 1 `SampleEntry`); PR 3 needs both. Timing
(presentation order, `Timing`) is a separate change that adds its own method and fields; nothing here reserves a
name it needs.
