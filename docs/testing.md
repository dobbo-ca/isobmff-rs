# Testing

All builds and tests run in CI (nothing runs on a developer machine).

| Where | Covers |
|---|---|
| `src/boxes.rs` | box headers: size, largesize, size 0, uuid, bad sizes, depth and box limits |
| `src/ftyp.rs`, `src/meta/*` | brands; iinf/infe, iloc v0..v2 (extent resolution, idat, method 2, errors), iref, ipma/ipco |
| `src/props/*` | ispe, pixi, colr, irot, imir, clap (`Clap::crop` and `Clap::crop_rounded` rules), auxC, hvcC, av1C |
| `src/derived.rs` | grid, iovl, tmap: both tmap layouts, bad denominators, trailing bytes |
| `src/graph.rs`, `src/metadata.rs` | image kinds, transforms, alpha/depth/thumbnails, gain maps, top-level images, Exif/XMP bytes |
| `src/movie/*`, `tests/movie.rs` | MP4/MOV: stsc runs (an empty run, a run past the last chunk), skips against walks, `stsz`/`stz2`/`stco`/`co64` forms, `stss` rules, `stts`/`ctts` (short tables, signed offsets), `sync_sample_at` (before, exact, between, after, tie, none), overflow and end of file, external `dref`, QuickTime without `ftyp`, `NoMoov`, two `moov`, `cmov`, raw boxes kept once, the sample-entry children (`VideoEntry`: each `colr` type, `nclc`, `pasp`, `clap`, `mdcv`, `clli`, `amve`, `btrt`, `fiel` details, `dvcC`/`dvvC`, one byte short is `invalid`, trailing bytes, duplicates, unknown and `uuid` children, `gama`, `lhvC`, `vexu`, the QuickTime terminator, a non-visual entry, `config_count`), limits and cancel, `read_movie` equals `parse_movie` |
| `src/movie/walk.rs`, `tests/movie_timing.rs` | `Track::presentation`: decode order without `ctts`, groups of reorder depth 1, 2, 3, 7, 15 and 16 (slots in falling order) and a 3-level B-pyramid, equal to `samples()` sorted by `(pts, number)`, depth 17 is `Unsupported("timing")` after the samples before it, ties keep decode order, negative offsets and `pts` below 0, a `pts` past `i64` (fragment at `tfdt` near `i64::MAX`), an `stts` sum past `i64` and a `tfdt` past `i64::MAX` as `Unsupported("timing")`, a `sync_samples` walk past `i64`, an empty `stts` still `Malformed`, `timescale` 0 (one `Err`, then `None`, also with no samples), a fragmented file sorted across the `moov` and `moof` boundary, `read_movie` equals `parse_movie`, cancel before the walk |
| `src/movie/raw.rs`, `tests/movie_raw.rs` | raw extents of `udta`, `meta`, `uuid`, `tref`, `tapt` at the file, `moov`, `trak`, `moof` and `traf` levels, both `meta` forms and an unreadable first word, `hdlr`/`keys`/`ilst` extents, the `iloc` file-offset fact (v0..v2, methods, extent length 0, bad counts and widths), `tapt` children, `tail`, both `fragment_other_from`, `Track::hdlr`, limits at the exact bound, `max_meta_bytes` for `read_movie`, cancel, `read_movie` equals `parse_movie`, the `movie_meta` seeds; the heap of a movie with many raw boxes in `tests/alloc.rs` |
| `src/movie/raw.rs`, `tests/movie_facts.rs` | `Movie::facts` (`video_tracks`, `emsg`/`prft` before and after `moov`, `meta_file_offset` over every level including `moof`, `tail`, `raw_bytes` with and without `rebuilt`, a `traf` `uuid` not counted, non-video `stsd` entries and `hdlr` counted), `children` against a byte-level walk of a video sample entry (ICC `colr`, a duplicate and an unknown child, the QuickTime terminator) and against `ChildCounts`, `udta` with a terminator, both `meta` forms and every `Unknown` form, an extent past the file, a short entry, `max_boxes` and `max_alloc` at the exact bound, cancel, and a phone-like file checked field by field |
| doc-test in `src/lib.rs` | `parse`, `primary_image`, `item_bytes` and `read` on a built file, with explicit `Limits` |
| `tests/parity` | libheif and libavif against `examples/oracle.rs` on the corpus (docs/parity.md) |
| `src/mini.rs`, `tests/mini.rs` | the `mini` box: bit reader, a header decoded by hand, every flag, chunk order, orientations, gain map, errors, limits, `read` equal to `parse`, damaged files, the fuzz seeds |
| `src/transform.rs`, `tests/transform.rs` | `apply_transforms`: every rotation and mirror on 8 and 16-bit planes of every chroma format and odd and even sizes against a per-sample reference, rotate x4 and mirror x2 identity, clap offsets and the chroma rule, 4:2:2 rotation, alpha, bad layouts, limits, cancel, `transformed_size` on random lists, the `max_alloc` peak to the byte |
| `src/write.rs`, `tests/write.rs` | `write_avif`: plain 8-bit, 10-bit and 12-bit, monochrome, alpha with and without `prem`, `nclx` and ICC, every `irot` and `imir` (and none), Exif and XMP read back through `Heif::metadata` byte for byte, shared properties, item data extents, large payloads, bad input (`av1C`, depth, size, `irot`, an empty item, an alpha plane of another size or depth, Exif not at a TIFF header, empty XMP) without panics, `max_alloc`, `max_pixels`, `max_metadata_bytes` (Exif with its 4-byte prefix, XMP as it is, at the exact bound), cancel |
| `tests/parity/rewrap.sh`, `examples/avifw.rs` | the AVIF writer against libavif with dav1d on the libavif test data (docs/parity.md, "AVIF writer") |
| `src/movie_write.rs`, `tests/movie_write.rs` | `MovieWriter`: golden bytes of a two-fragment file built by hand; a round trip through `parse_movie` and `read_movie` (the `av01` entry and its children in order, `ChildCounts`, the copied `pasp`/`mdcv`/`clli`/`amve` bytes, `clap`, `btrt`, sample bytes, decode times, flags, `presentation`, `sync_sample_at`, `sync_samples`, `sidx` right before the first `moof` with every field checked); `mdhd`, `tkhd`, `mvhd` and `mehd` durations and the version switches near `u32::MAX` (`elst`, `sidx`, `tfdt`); every input and stream error without a panic and the spent writer; a failing sink (`Io`); `max_fragments` at N and N + 1 and the 65 535 cap; `max_alloc` at the exact bound of one fragment; cancel before `new`, `push`, `cut`, `finish`; a property test of random streams (samples, `sidx` sizes and durations, earliest presentation times); unit tests of the fragment size at 2^31, the earliest presentation time after the edit list, the `tkhd` duration, the `btrt` window boundary and the flag rules; `Movie::mvhd` and `Track::mdhd` on a file the writer did not make; the heap of 10 against 1000 fragments in `tests/alloc.rs` |
| `tests/parity/fmp4.sh`, `examples/fmp4w.rs` | the fragmented MP4 writer against ffprobe and ffmpeg on the `av01` tracks of the corpus (docs/parity.md, "Fragmented MP4 writer") |
| `tests/fuzz` | sixteen cargo-fuzz targets (docs/fuzzing.md) |

Parity gates (`tests/parity/run.sh full`): corpus `diff -r` with `known-differences.tsv`; mutated
files (truncations, bit flips, size edits) where both sides are `ok`; `--threads 1` and `--read`
equal the default; a minimum input count (`PARITY_MIN_INPUTS`); the MP4 tracks against ffprobe (corpus,
mutations, `--read`, a minimum count of files with a video track: `PARITY_MIN_MP4`).

## CI jobs (`.github/workflows/ci.yml`)

- `test`: fmt, clippy `-D warnings`, `cargo test`. Runs on pull requests; the required check.
- `arm64`: `cargo test --lib` on a native arm64 runner (`ubuntu-24.04-arm`). No SIMD, so it checks arithmetic on a second target.
- `parity`, `parity-arm64`: the oracle gates.
- `fuzz` (`fuzz.yml`): weekly (Monday 12:23 UTC) and on dispatch. `bench` (`bench.yml`): on push to main and on dispatch. Both are information only.

The crate is done when `arm64`, `parity` and `parity-arm64` are green on `main`.
