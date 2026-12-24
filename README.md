# isobmff-rs

Parses ISO-BMFF: HEIF (HEIC), AVIF (with the `mini` box) and the tracks of MP4/MOV/3GP/AVIS files. It decodes no pixels.
It gives the item graph of a file (primary image, tiles, alpha, depth, thumbnails, gain map, Exif/XMP) and the keyframe
byte ranges of a track; every coded item is a codec configuration record plus byte ranges of the file. hevc-rs and
av1-rs decode those bytes; exif-rs parses the Exif and XMP bytes. It writes still AVIF files and fragmented MP4 files
of an `av01` track. Pure Rust, no dependencies, `#![forbid(unsafe_code)]`,
bounded on hostile input. libheif, libavif and ffprobe are the parity oracles in CI.

```toml
isobmff = { git = "https://github.com/dobbo-ca/isobmff-rs", rev = "3a6579a61b4a4b5eb535f297afa4a0899ed1afd6" }
```

## Quick start

```rust
use std::sync::atomic::AtomicBool;
use isobmff::{Error, ImageKind, Limits};

let limits = Limits { max_threads: 1, max_alloc: 64 << 20, ..Limits::default() };
let cancel = AtomicBool::new(false);
let heif = isobmff::parse(&file, &limits, &cancel)?;       // or isobmff::read(reader, ..)
let image = heif.primary_image()?;
println!("{}x{} shown as {:?}", image.width, image.height, image.display_size());
match &image.kind {
    ImageKind::Coded { codec, config } => {                 // config: hvcC or av1C
        let extents = &heif.item(image.id).ok_or(Error::NoSuchItem(image.id))?.data;
        println!("{codec:?} {config:?} {extents:?}");        // absolute file ranges
        let bytes = heif.item_bytes(&file, image.id, &limits, &cancel)?; // the coded bytes
    }
    ImageKind::Grid(grid) => println!("{} tiles: {:?}", grid.tiles.len(), grid.tiles), // row-major
    _ => {}
}
let meta = heif.metadata(&file, image.id, &limits, &cancel)?; // meta.exif (TIFF bytes), meta.xmp
// MP4/MOV keyframes (parse_movie, Track::sync_samples): docs/design.md, "MP4/MOV tracks"
```

## Writing AVIF

`write_avif` wraps AV1 coded data from an encoder (the `av1C` payload and the OBUs of one frame) in a still-image `.avif`: a colour item, an optional alpha item (`auxl`, `prem`), Exif and XMP items only when you pass them, `colr`, `irot` and `imir`. It adds no metadata of its own and does not look inside the bitstream. The output is charged to `max_alloc`. Contract, layout and what is not written: [docs/writer.md](docs/writer.md).

```rust
use isobmff::{AvifColour, AvifImage, Orientation, write_avif};

let image = AvifImage {
    width: 4000, height: 3000, av1c: &av1c, data: &obus, depth: 8, monochrome: false,
    colour: AvifColour::default(), orientation: Orientation::NONE,
    alpha: None, exif: None, xmp: None,
};
let file = write_avif(&image, &limits, &cancel)?;
```

## Writing fragmented MP4

`MovieWriter` writes an `av01` track as a fragmented MP4 (ISO/IEC 14496-12 movie fragments, AV1-ISOBMFF): each fragment (`moof` + `mdat`) goes to a `Write` sink as soon as you cut it, and `finish` returns the head (`ftyp`, `moov`, `sidx`); the file is the head, then the body. The track headers are the source's (`Movie::mvhd`, `Track::tkhd`, `Track::mdhd`, `Track::hdlr`) with the durations written anew. AAC (`mp4a`), Apple Positional Audio (`apac`, sound description version 0 or 1), timed metadata (`mebx`) and time code (`tmcd`) tracks of the source are copied next to the video: `CopiedTrack::read` takes their entry, `hdlr`, media header, sample groups and edit list, and `WriteSample::copy` converts each source sample. `copy_edits` gives the video edit list when the copy's decode times are shifted. `RawHead::read` takes the source `udta`, `meta` and `uuid` boxes (file, `moov` and `trak` levels) and the `tref` of each track, which the writer copies byte for byte, and `TrackAperture` the QuickTime `tapt` of the video track, scaled to the coded size of the copy. The writer holds one fragment (all tracks) plus 8 bytes per fragment, charged to `max_alloc`. Contract, layout and rules: [docs/fmp4-writer.md](docs/fmp4-writer.md).

```rust
use isobmff::{MovieWriter, WriteSample, video_flags};

let mut w = MovieWriter::new(body_sink, &spec, &limits, &cancel)?;   // spec: MovieSpec, from the source
w.push(track_id, WriteSample { duration, cto: 0, flags: video_flags(true, true, false) }, &obus)?;
// ... more samples; w.cut()? before each keyframe that starts a fragment
let (head, body_sink) = w.finish()?;                                   // store head, then the body
```

## Resource limits

`parse`, `read`, `item_bytes`, `metadata`, `parse_movie`, `read_movie`, the sample walks of `Track`, `apply_transforms`, `write_avif`, `MovieWriter::new`, `CopiedTrack::read` and `RawHead::read` take `&Limits` and a cancel flag (`&AtomicBool`); there is no unlimited entry point. Each limit returns `Error::LimitExceeded(Limit::...)`; no thread is ever spawned; the cancel flag makes a call return `Error::Cancelled`. Details: [docs/limits.md](docs/limits.md).

| Field | Default | Unit | Error (`Limit::...`) |
|---|---|---|---|
| `max_alloc` | 256 MiB | bytes, enforced peak | `Alloc` |
| `max_threads` | `available_parallelism` | threads | none |
| `max_boxes` | 1 000 000 | boxes per call | `Boxes` |
| `max_depth` | 32 | box nesting | `Depth` |
| `max_items` | 65 535 | items (infe, iloc, ipma) | `Items` |
| `max_properties` | 65 535 | ipco children, or sample entry children of all tracks | `Properties` |
| `max_references` | 1 000 000 | iref `to` ids + grpl entities | `References` |
| `max_extents` | 1 000 000 | iloc extents; work of construction method 2 | `Extents` |
| `max_grid_tiles` | 65 536 | tiles of a grid, inputs of an iovl | `GridTiles` |
| `max_pixels` | 1 << 30 | width x height | `Pixels` |
| `max_meta_bytes` | 64 MiB | bytes of `meta` (or `mini`) copied by `read`, and of each top-level `meta`/`udta` copied by `read_movie` | `MetaBytes` |
| `max_metadata_bytes` | 64 MiB | bytes of one Exif or XMP item | `MetadataBytes` |
| `max_moov_bytes` | 64 MiB | bytes of `moov`, and of each `moof`, copied by `read_movie` | `MoovBytes` |
| `max_fragments` | 43 200 | fragments written by one `MovieWriter` (at most 65 535) | `Fragments` |

## Docs
[design](docs/design.md), [parity](docs/parity.md), [limits](docs/limits.md), [threading](docs/threading.md), [safety](docs/safety.md),
[fuzzing](docs/fuzzing.md), [benchmarks](docs/benchmarks.md), [dependencies](docs/dependencies.md), [testing](docs/testing.md),
[gain maps](docs/gainmap.md), [corpus](docs/corpus.md), [transforms](docs/transforms.md), [AVIF writer](docs/writer.md),
[fragmented MP4 writer](docs/fmp4-writer.md).
