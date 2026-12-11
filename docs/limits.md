# Limits

`parse`, `read`, `item_bytes`, `metadata`, `parse_movie`, `read_movie`, the sample walks of `Track`, `write_avif`, `MovieWriter::new`, `CopiedTrack::read` and `RawHead::read` take `&Limits` and a cancel flag; the `Heif` graph accessors do not (they work on the bounded graph). Each cap has its own `Limit` variant;
exceeding it gives `Error::LimitExceeded(Limit::X)` (`Error::class()`: `limit-` plus the kebab-case
name, for example `limit-grid-tiles`). Allocations from input sizes are charged to `max_alloc`
before they happen (`Budget::vec`).

| Field | Default | Counts | libheif 1.23.7 default |
|---|---|---|---|
| `max_alloc` | 256 MiB | peak bytes of every input-sized allocation of one call (for MP4/MOV also the raw-box lists of `RawBoxes`/`MetaBox`/`Tapt` and the result of `children`) | max_total_memory 4 GiB |
| `max_threads` | `available_parallelism()` | never spawns (docs/threading.md) | - |
| `max_boxes` | 1 000 000 | boxes visited in one call, all levels | max_children_per_box 100 (per box) |
| `max_depth` | 32 | box nesting depth, top level = 0 | - |
| `max_items` | 65 535 | `infe` entries, `iloc` items, `ipma` entries (each count) | max_items 1000 |
| `max_properties` | 65 535 | `ipco` children (`parse`/`read`), or sample entry children of all tracks together (`parse_movie`/`read_movie`); associations per call / 16 | max_children_per_box 100 |
| `max_references` | 1 000 000 | all `to` ids of all `iref` boxes plus all `grpl` entity ids | max_items 1000 per iref box |
| `max_extents` | 1 000 000 | iloc extents, all items together; also the work of resolving construction method 2 (every extent visited and every `iref` entry scanned for an `iloc` reference) | max_iloc_extents_per_item 32 |
| `max_grid_tiles` | 65 536 | rows x columns of a grid; inputs of an iovl | max_number_of_tiles 4096 x 4096 |
| `max_pixels` | 1 << 30 | ispe, grid and iovl width x height | max_image_size_pixels 32768 x 32768 |
| `max_meta_bytes` | 64 MiB | size of the `meta` or `mini` box (and of the `ftyp` payload) that `read` copies, and of each top-level `meta` or `udta` box that `read_movie` copies to scan; `parse` and `parse_movie` have no such cap | - |
| `max_metadata_bytes` | 64 MiB | one Exif or XMP item returned by `metadata()` | max_memory_block_size 4 GiB |
| `max_moov_bytes` | 64 MiB | size of the `moov` box, of each `moof` box (and of the `ftyp` payload) that `read_movie` copies; `parse_movie` has no such cap | - |
| `max_fragments` | 43 200 | fragments (`moof` + `mdat`) one `MovieWriter` writes; never more than 65 535 | - |

## Why these values

- Real phone files are big graphs: an iPhone 48 MP photo has one grid with 48 `dimg` references
  (8 x 6 tiles of 512), plus thumbnails, depth, a gain map and its own grid. 200 MP phone files
  have about 200 tiles.
- The defaults are far above every corpus file (see "Corpus maxima") and bound memory: 65 535 items
  at about 200 bytes each is about 13 MiB.
- `max_pixels` equals libheif's default: 32768 x 32768.

## What a result keeps: `Stats::alloc`

`Heif::stats.alloc` and `Movie::stats.alloc` are the bytes still charged to `max_alloc` when
`parse`, `read`, `parse_movie` or `read_movie` returned. A temporary buffer is given back
(`Budget::release`) before that, so the figure is what the result keeps: a caller that holds the
result under its own memory budget charges `stats.alloc` for it.

- It counts the buffers whose size comes from the input, by their size in memory: `count x
  size_of::<T>()` for a Vec (so an empty `hvcC` NAL array costs the 32 bytes of its `NalArray`, not
  its 3 bytes in the file), the length of a string, and for an `Arc` the two counters in front of
  the value. That covers the `ftyp` brands, items (with names, content types and URI types),
  extents, associations, properties (payload copies, `hvcC` arrays, `rref` types), references,
  groups, `other_boxes` and `iprp_other`, the derived payloads (`iovl` inputs), the four lookup
  indexes of `Heif`, and for a movie the tracks, sample entries, edit lists, tables, `dref` flags
  and fragment runs.
- A Vec that grows by doubling (`other_boxes`, tracks, runs) counts its whole capacity.
- The `Heif` or `Movie` struct itself is not counted, nor is anything `Heif::image` or the sample
  walks allocate later: those take their own `max_alloc` budget per call.
- `read` and `parse` of one file give the same `alloc`: the copy of `meta` (or `moov`, `moof`) that
  `read` makes is given back before it returns.
- `alloc` is at most `max_alloc`, and is below the peak the call needed: the temporary lists of the
  join (the `infe` list, the `iloc` items, the resolver slots) and the property parses that ended
  as `Invalid` are not part of it.

`tests/alloc.rs` measures the heap the result of `parse` keeps with a counting allocator and
asserts it is at most `stats.alloc` plus 8 KiB (the slack for the threads of the test harness).

## MP4/MOV tracks

- `max_moov_bytes` (64 MiB) is an estimate: a 2-hour 60 fps file with B-frames and AAC has about 10 MB of
  `moov`. Only `read_movie` copies the boxes, `moov`, then each `moof` in turn, and each top-level `meta`/`udta` (at most `max_meta_bytes`) (the copy is given back
  after its parse); `parse_movie` works on the caller's bytes.
- The sample tables are not decoded: a track costs the same memory whatever its sample count. A walk
  (`samples`, `sync_samples`, `sync_sample_at`) charges up to 7 windows of 4 KiB to `max_alloc` (the seventh
  reads the `trun` records of the current fragment run), and `sync_samples` charges its result Vec as it
  grows (doubling). The growing `Vec`s of the parse (tracks, entries, `other_boxes`, `trex`
  list, `moof` headers, fragment runs of about 80 bytes each) use the doubling charge of `meta/mod.rs`.
- `max_properties` counts the children of the sample entries of all tracks together (`parse_movie`,
  `read_movie`), whether or not the crate types them (`VideoEntry` reads the same children and allocates nothing); `parse` and `read` count `ipco` children.
- Samples may overlap (chunk offsets may repeat, fragment runs may overlap), so the file size does not
  bound the sample count. The `samples` iterator, `sync_sample_at` (the `moov` loop without `stss`, and the fragment loop) and
  the fragment loop and the `moov` loop without `stss` of `sync_samples` stop with `Malformed("stsz")` or
  `Malformed("trun")` at a sample number above twice the file length (a sample costs at least half a byte of table, a 4-bit `stz2`
  field; a constant-size `stsz` that counts decoded audio samples, as in QuickTime v1 sound, can exceed it). The cancel flag is
  checked at each window refill and every 4096 samples. Parsing sums each `trun` once, checking the
  cancel flag every 4096 records.

## Transforms

`apply_transforms` (docs/transforms.md) charges every new plane buffer to `max_alloc` before it is
allocated: a crop charges the cropped planes, a rotation by 90 or 270 charges all rotated planes
(4:2:2 becomes three full planes). The buffer a step replaces is given back after that step, so the
peak is the planes of two consecutive steps; mirrors and rotation by 180 work in place and charge
nothing. The planes the caller passes in are not charged. `max_pixels` is checked against the output
size and the input size before any work; the plane list of each new step is charged too. The cancel flag is checked between steps and at least every 64 rows.

## AVIF writer

`write_avif` (docs/writer.md) charges to `max_alloc`, before they are allocated: the caller's `av1C`
and ICC bytes twice (the property boxes, then the `meta` box), the fixed part of `meta` (2048 bytes,
more than it ever uses), and the output `Vec`, whose capacity is the whole file. The input slices
are not charged. So `max_alloc` must be above the file size plus about twice the ICC profile and
`av1C` bytes plus 2 KiB. `max_pixels` is checked against `width * height` of the colour and the
alpha item, and `max_metadata_bytes` against the Exif (with its 4-byte prefix) and XMP bytes, so a
file the writer writes reads back with the same `Limits`. The cancel flag is checked at the start,
after the plan and before each item is copied.

## Fragmented MP4 writer

`MovieWriter` (docs/fmp4-writer.md) takes `&Limits` and the cancel flag in `new`, and keeps one
`max_alloc` ledger for its whole life. It charges, before they grow (doubling): the open
fragment's `trun` records (12 bytes per sample) and sample bytes of every track, given back after
each `cut`; the
`moof` of a fragment while it is written; one 8-byte `sidx` entry per written fragment; the samples
of the last second for `btrt` (16 bytes each). `finish` charges the head (the caller's header and
entry-child bytes, 12 bytes per fragment and 2 KiB). The caller's slices are not charged. So
`max_alloc` must be above about twice the largest fragment plus the head. `max_fragments`
(default 43 200, 24 hours of 2-second fragments) caps the fragments; the writer also caps them at
65 535, the 16-bit `sidx` `reference_count`. The cancel flag is checked in `new`, `push`, `cut`
and `finish`.

`CopiedTrack::read` takes `&Limits` and the cancel flag: it charges its copies of the audio
track's headers, entry, `sgpd` boxes and `sbgp` runs (8 bytes each) to `max_alloc`, and
walks every sample once with `Track::samples`. That walk has its own `max_alloc`
budget, not charged with the copies, so the call's peak can reach the copies plus one walk's
`max_alloc`. The cancel flag is checked per `sgpd`/`sbgp` box, every 4096 `sbgp` runs and in the walk. The
result is the caller's; the writer reads it and does not charge it again.

`RawHead::read` takes `&Limits` and the cancel flag: it charges every byte it copies, and the
list of extents of each level while it reads them, to `max_alloc`, and checks the cancel flag per
box. `finish` charges those bytes again as part of the head. `TrackAperture::read` reads only the
parsed `Movie` and allocates nothing, so it takes neither.

## Compared with libheif

libheif's per-box caps (100 children per box, 32 extents per item, 1000 references per iref box)
are lower than ours on purpose: a valid file with more must parse. libvips 16 sets the iref
reference cap to 16, which rejects iPhone files with many `dimg` references (libheif issue
#1845). We keep the cap high and bound memory with `max_alloc` and the total counts instead.

## Corpus maxima

The parity run (`summary.md`, from `oracle stats`) prints the largest value in the corpus for each
count (parity run, 643 files).

| Count | Corpus maximum | Limit |
|---|---|---|
| items | 51 | 65 535 |
| references (one iref entry) | 48 | 1 000 000 (all boxes together) |
| grid tiles | 48 | 65 536 |
| extents (one item) | 2 | 1 000 000 (all items together) |
| boxes | 77 | 1 000 000 |
| box depth | 3 | 32 |
| properties | 14 | 65 535 |
