# Copy `mebx` and `tmcd` tracks: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `MovieWriter` copies QuickTime timed metadata (`meta` + `mebx`) and time code (`tmcd` + `tmcd`) tracks next to the AV1 track and the AAC tracks, copies `tref` on every track, and refuses an `mdhd` timescale of 0 in every copied track.

**Architecture:** `CopiedTrack` (today `soun` + `mp4a` only) learns two more track kinds. It also carries the source `minf` media header box (`gmhd`, `nmhd` or `sthd`) and, for the new kinds, an edit that keeps the source edit's length. `RawHead` learns the per-`trak` `tref`, which the writer puts after `tkhd`/`tapt`/`edts` and before `mdia` of each written track. `MovieSpec::audio` keeps its name; it now holds every copied track in source `trak` order.

**Tech Stack:** Rust 2024, no new dependencies. Tests are byte-builder tests in `tests/movie_write.rs` (helpers in `tests/common/mod.rs`). Parity runs in CI (`tests/parity/fmp4.sh`). Nothing runs locally.

**Spec:** the rules below (R1 to R8) are the spec for this crate. `docs/fmp4-writer.md` gets them in Task 6.

## Rules (spec)

- **R1 Track kinds.** `CopiedTrack::read` accepts handler `soun` with one `mp4a` entry (unchanged), handler `meta` with one `mebx` entry, and handler `tmcd` with one `tmcd` entry. For `meta`/`tmcd`: other than one entry is `Unsupported("track entries")`; one entry of another type (`mett`, `urim`, `tc64`, ...) is `Unsupported("track entry")`. Any other handler stays `Unsupported("handler")`. An audio track keeps `"sample entries"` and `"sample entry"`.
- **R2 Boxes of a `meta`/`tmcd` track.** The checks that hold for audio hold here too (`tapt`, `NOT_COPIED`, fragment sample groups, `sbgp`). After them, every entry of `Track::other_boxes` must be one of these boxes in this parent (`Track::other_parents`, a new public field parallel to `other_boxes`, filled by the parse walk): `gmhd`, `nmhd` or `sthd` (the media header), `dinf` and `hdlr` (the data handler) in `minf`; `sgpd` and `sbgp` in `stbl`; `udta`, `meta`, `uuid` and `tref` in `trak`. Any other box, a listed box in another parent, or other than exactly one media header is `Unsupported("track box")`. The one media header is copied as a whole box, byte for byte. An audio track is not checked against this list (unchanged) and gets `smhd` as today.
- **R3 Timescale 0.** An `mdhd` timescale of 0 is `Unsupported("timing")` from `CopiedTrack::read`, for every kind, after the R1 checks. `MovieWriter::new` keeps its own check.
- **R4 Edit of a `meta`/`tmcd` track.** The shapes and codes are those of audio: none, `[edit]` or `[empty, edit]`, rate 1, last `media_time` >= 0, else `"edit list"`; a lead above 0 with a `media_time` above 0 is `"timing: empty edit with media_time"`; the empty edit `E` becomes the lead `E'` (half up, as audio). Then, with `seg` the source edit's `segment_duration`, `mts` the `mvhd` timescale, `ts` the `mdhd` timescale and `sum = end - media_time` (`end` the decode end of the last sample, 0 when no samples; saturating):
  - `seg > 0` and `sum * mts <= (seg - 1) * ts` (computed in `u128`) is `Unsupported("edit list")`: the media ends at least one movie tick before the edit.
  - Else the copy's edit is `segment_duration = seg + E` (`seg` 0 stays 0; an overflow is `"timing"`), rate 1, the source `media_time`.
  - Audio keeps its rule (`segment_duration` 0) in this change.
- **R5 `tref`.** `RawHead::read` reads each `trak`'s `tref` as a whole box. More than one `tref` in a `trak` is `Unsupported("tref")`. A `tref` child that is not a whole box with a 32-bit size of at least 8 and a payload of whole `u32` ids is `Malformed("tref")`. A non-zero id that is not the id of a track of `movie` is `Unsupported("tref id")`, for every reference type. Ids of 0 are copied.
- **R6 Where `tref` goes.** The writer writes the source `tref` of a written track (by source track id) after `tkhd`, `tapt` and `edts` and before `mdia`, for the video track and every copied track. `MovieWriter::new` refuses a `tref` whose non-zero id is not the id of a written track (`Malformed("tref id")`): the caller dropped a track that a kept track names.
- **R7 Order.** The copied tracks are written in `MovieSpec::audio` order, after the video track, in `moov`, `mvex` and each `moof`. The caller gives them in source `trak` order.
- **R8 Stated deviations.** `gmhd` is not one of the ISO/IEC 14496-12 media headers; it is copied as QuickTime writes it. `tref` ids of 0 are copied. Both are written in `docs/fmp4-writer.md`.

## Global Constraints

- Pure Rust; no new dependency; no `unsafe`; no `unwrap`, `expect`, panics or unchecked size arithmetic outside tests.
- Every allocation goes through `Budget` (`max_alloc`); cancel is checked per box and in the sample walk.
- Public text names no private project, person or host.
- No local `cargo`, `rustfmt` or interpreters: CI runs build, tests, `cargo fmt --check`, clippy and parity.

## Review Focus

- A `meta` track with `nmhd` or `sthd` and no `gmhd`: copied with that header (Task 2 test `meta_with_nmhd_copied`).
- A `tmcd` track with no samples: copied empty with no edit or a `seg` of 0; under an edit with `seg > 0`, R4 refuses it (`sum` 0) (Task 3 tests `empty_track_copied`, `empty_track_under_edit`).
- A video `tref` that names a track the caller did not copy: `Malformed("tref id")` from `new`, not a file with a dangling reference (Task 4 test).
- A `tref` whose child has size 0 or 1 (to the end / 64-bit): `Malformed("tref")` (Task 4 test).
- `mvhd` duration with a `tmcd` edit longer than the video: the largest `tkhd` (already true by `longest`; Task 3 test checks it).

---

### Task 1: Timescale 0 refused for every copied track (R3)

**Files:**
- Modify: `src/movie_write.rs` (`CopiedTrack::read`, its doc)
- Test: `tests/movie_write.rs`

- [ ] **Step 1: Test.** `copied_track_timescale_0`: `audio_source(2, b"soun", stsd_of(&[mp4a()]), &[], None)` with the track timescale set to 0 (add a `timescale` parameter or patch the built `mdhd`), then `copy_track(&f, 0)` is `Err(Error::Unsupported("timing"))`. The same with `Some(edts_v0(&[(100, -1), (120, 0)]))`.
- [ ] **Step 2: Code.** In `CopiedTrack::read`, after the entry checks: `if track.timescale == 0 { return Err(TIMING); }`. Add `"timing"` for an `mdhd` timescale of 0 to the `# Errors` text.
- [ ] **Step 3: Commit** `movie_write: CopiedTrack::read refuses an mdhd timescale of 0`.

### Task 2: `meta`/`mebx` and `tmcd` tracks read and written (R1, R2, R7)

**Files:**
- Modify: `src/movie_write.rs` (`CopiedTrack`, `CopiedTrack::read`, `audio_trak`, head cap)
- Test: `tests/movie_write.rs`

**Interfaces:**
- Produces: `CopiedTrack` private field `mhd: Option<Vec<u8>>` (the whole media header; `None` for audio). Error details `"track entries"`, `"track entry"`, `"track box"`.

- [ ] **Step 1: Test helpers.** `mebx_entry()`: a `mebx` sample entry box (6 reserved bytes, `data_reference_index` 1, one `keys` child with one `keyd` key). `tmcd_entry()`: a `tmcd` entry (6 reserved, dri 1, reserved u32, flags u32, timescale 30000 u32, frame duration 1001 u32, number of frames 30 u8, reserved u8). `gmhd_box()`: `gmhd` with `gmin` (QTFF fields) and, for time code, `tmcd`/`tcmi`. `other_source(handler, entry, minf_extra, edts)`: as `audio_source` with `Trak::minf_extra`.
- [ ] **Step 2: Tests.**
  - `mebx_round_trip`: copy a `meta` + `mebx` + `gmhd` track next to the video (as `aac_copy`); the written `trak` children are `tkhd`, `mdia` (with `edts` when the source has one); `mdia/hdlr`, `minf/gmhd` and `stsd` entry bytes equal the source; `minf` holds `gmhd`, `dinf`, `stbl` and no `smhd`; the samples read back equal the source samples.
  - `tmcd_round_trip`: the same for `tmcd` + `tmcd` + `gmhd` with `tcmi`.
  - `meta_with_nmhd_copied`: `nmhd` instead of `gmhd` is copied as `nmhd`.
  - `copied_track_kinds_refused`: `meta` with `mett` is `"track entry"`; `tmcd` with `tc64` is `"track entry"`; `meta` with two `mebx` is `"track entries"`; `vide` is `"handler"`; `soun` with two entries is still `"sample entries"`; a `meta` track with `gmhd` and `nmhd`, with no media header, or with a `clip` box under `trak` is `"track box"`; a `meta` track with `sdtp` is still `"sdtp"`.
  - `copied_tracks_keep_order`: two copied tracks given as `[tmcd id 3, meta id 2]` are written in that order in `moov`, `mvex/trex` and each `traf`.
- [ ] **Step 3: Code.** In `CopiedTrack::read`: branch on the handler. `soun` keeps every current check. `meta`/`tmcd`: R1 entry checks, then the R2 list over `other_boxes` (after the `NOT_COPIED` and fragment sample group checks), then read the one media header with `read_extent`. In `audio_trak`: write `mhd` when `Some`, else `smhd`. Add `mhd` to the head cap. Update the struct and `read` docs: "A track copied from the source: `mp4a` audio, `mebx` timed metadata or `tmcd` time code".
- [ ] **Step 4: Commit** `movie_write: copy meta/mebx and tmcd tracks`.

### Task 3: Edit length of `meta`/`tmcd` tracks (R4)

**Files:**
- Modify: `src/movie_write.rs` (`audio_edit` becomes `track_edit`, the sample walk in `read`)
- Test: `tests/movie_write.rs`

**Interfaces:**
- Produces: `fn track_edit(source: &[Edit], ts: u32, mvhd_ts: u32, end: Option<u64>) -> Result<(Option<Edit>, u64), Error>`. `end: None` is the audio rule (`segment_duration` 0); `Some(end)` is R4. A later change can pass `Some` for audio.

- [ ] **Step 1: Tests** (mvhd timescale 600, `tmcd`/`mebx` timescale 600 unless said):
  - `tmcd_edit_shorter_than_media`: one sample of 6000 (10 s) under `[edit(3000, 0)]` (5 s): copied, the written `elst` is `(3000, 0)`, `tkhd` duration 3000.
  - `mebx_edit_equal_to_media`: samples summing 1200 under `[edit(1200, 0)]`: copied, `segment_duration` 1200.
  - `tmcd_one_tick_under_long_edit`: `tmcd` timescale 30000, one sample of duration 1, `[edit(6000, 0)]`: `"edit list"`.
  - `mebx_2s_under_10s`: samples summing 1200 under `[edit(6000, 0)]`: `"edit list"`.
  - `edit_rounded_up_accepted`: `ts` 1000, `mts` 600, media 1001 ticks; `seg = ceil(1001 * 600 / 1000) = 601`: copied, `segment_duration` 601.
  - `empty_edit_added`: `[(100, -1), (1200, 0)]` with media 1200: `segment_duration` 1300, lead 100, `tkhd` 1300, `mvhd` duration 1300 when the video is shorter.
  - `seg_0_stays_0`: `[edit(0, 0)]`: `segment_duration` 0.
  - `audio_edit_unchanged`: the AAC source still gets `segment_duration` 0.
  - `empty_track_copied`: a `tmcd` track with no samples and no edit is copied with no samples and no `elst`.
  - `empty_track_under_edit`: the same track under `[edit(600, 0)]` is `"edit list"`.
- [ ] **Step 2: Code.** Rename `audio_edit` to `track_edit` with the `end` parameter and the R4 check. In `read`, for `meta`/`tmcd`, walk every sample once (`track.samples`), with the first `dts` as `start` and the decode end as `end` (`dts + duration`, checked, `"timing"` on overflow or a negative `dts`). Audio keeps its first-sample read.
- [ ] **Step 3: Commit** `movie_write: meta/tmcd edits keep the source length`.

### Task 4: `tref` read and written (R5, R6)

**Files:**
- Modify: `src/movie_write.rs` (`RawHead`, `RawHead::read`, `head`, `audio_trak`, `MovieWriter::new`)
- Test: `tests/movie_write.rs`

**Interfaces:**
- Produces: `RawHead` private field `trefs: Vec<(u32, Vec<u8>)>` and `fn tref(&self, id: u32) -> &[u8]`; private `fn tref_ids(b: &[u8]) -> Result<Vec<u32>, Error>` (charged), used by `read` and `new`.

- [ ] **Step 1: Tests.**
  - `tref_copied_before_mdia`: a video `tref` with `tmcd` -> 3 and a `meta` track (id 2) `tref` with `cdsc` -> 1; in the copy each `trak` lists `tkhd`, (`edts`), `tref`, `mdia` and the `tref` bytes equal the source.
  - `tref_zero_id_copied`: a `cdsc` with id 0 is copied.
  - `tref_errors`: two `tref` in one `trak` is `Unsupported("tref")`; an id 9 with no track 9 is `Unsupported("tref id")`; a child of size 0, size 1, size 10 (payload not whole ids) or past the box end is `Malformed("tref")`.
  - `tref_names_dropped_track`: the source has tracks 1, 2, 3, the video names 3, the spec copies only 2: `MovieWriter::new` is `Malformed("tref id")`.
- [ ] **Step 2: Code.** In `RawHead::read`, per track: R5 checks, then `read_extent` of the one `tref`. In `head`: `o.bytes(raw.map(|r| r.tref(id)).unwrap_or_default())` after `edts` for the video and in `audio_trak`. Add the `tref` lengths to the cap (they are in `traks` today only through `trak`; add them). In `new`: for each written id, every non-zero id of its `tref` is a written id. Update the `RawHead` docs: `tref` is now copied.
- [ ] **Step 3: Commit** `movie_write: copy tref on every track`.

### Task 5: Parity (CI)

**Files:**
- Modify: `examples/fmp4w.rs`, `tests/parity/fmp4.sh`, `docs/parity.md`

- [ ] **Step 1.** `fmp4w`: copy `meta` and `tmcd` tracks too (all copied tracks in source `trak` order, or none when one fails, as for `soun`); pass the `RawHead` so `tref` is written.
- [ ] **Step 2.** `fmp4.sh`: a small ffmpeg-made file gets a time code track (`ffmpeg -timecode 01:00:00:00`, stream copy, MP4: ffmpeg refuses AV1 in `.mov`). Gate: ffprobe reads the same `tmcd` packets from the source and the rewrap; the `tmcd` tag of the video stream is the same; the `hdlr` box bytes of each track are the same (compare the boxes, not `handler_name`: FFmpeg keeps the Pascal length byte of a QuickTime `hdlr` name when the major brand is not `qt  `).
- [ ] **Step 3.** `docs/parity.md`: the new gate line.
- [ ] **Step 4: Commit** `parity: tmcd track and tref in the fmp4 rewrap`.

### Task 6: Docs

**Files:**
- Modify: `docs/fmp4-writer.md`, `README.md` (when it lists what the writer copies), `CHANGELOG.md` (when present)

- [ ] **Step 1.** `docs/fmp4-writer.md`: "Audio tracks" becomes "Copied tracks" with R1 to R4 and the new error rows; "Raw boxes" drops "`tref` is not copied" and gains R5/R6; "Not written yet" drops `tref`; add R8 as "Deviations".
- [ ] **Step 2: Commit** `docs: copied mebx/tmcd tracks and tref`.

## Not in this change

- The audio edit length (`segment_duration = seg + E` for `mp4a`): a separate change, through `track_edit(.., Some(end))`.
- Whether `tmcd` keeps `gmhd` or moves to `nmhd`: decided later by a player check; this change copies the source header.
