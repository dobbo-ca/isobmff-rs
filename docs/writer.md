# AVIF writer

`isobmff::write_avif` (`src/write.rs`) wraps AV1 coded data that an encoder made in a still-image
`.avif` file (ISO/IEC 23008-12 HEIF, AV1 Image File Format v1.1, MIAF). It is pure Rust, std only,
and takes the same `Limits` and cancel flag as the parser. It does not encode and does not look
inside the AV1 bitstream.

```rust
pub fn write_avif(image: &AvifImage<'_>, limits: &Limits, cancel: &AtomicBool)
    -> Result<Vec<u8>, Error>
```

| Type | Fields |
|---|---|
| `AvifImage` | `width`, `height` (`ispe` of the colour item), `av1c` (the whole `av1C` payload), `data` (the coded OBUs of the frame), `depth` (8, 10, 12), `monochrome`, `colour`, `orientation`, `alpha`, `exif`, `xmp` |
| `AvifAlpha` | `width`, `height`, `av1c`, `data`, `depth`, `premultiplied` |
| `AvifColour` | `nclx: Option<Nclx>`, `icc: Option<&[u8]>` |
| `Nclx` | `primaries`, `transfer`, `matrix`, `full_range` |
| `Orientation` | `irot` (0 to 3 anticlockwise quarter turns), `imir: Option<Axis>`; `Orientation::NONE` |

`Axis` is the type of the parser (`TopBottom` is `imir` axis 0, `LeftRight` is axis 1). The colour
type is `AvifColour` and not `Colour` because the parser already has a `Colour` (the value read from
a `colr` box, with the ICC profile as a file extent).

## Caller contract

- **The writer adds nothing and copies nothing it was not given.** An `Exif` item is written only
  when `exif` is `Some`, a `mime` XMP item only when `xmp` is `Some`, each with exactly the bytes
  passed (Exif behind its 4-byte `exif_tiff_header_offset`, which is 0). No timestamp, no software
  name, no metadata of the writer's own. `Heif::metadata` of the output returns the input bytes.
- **`exif` is the Exif from the TIFF header on**, the form `Heif::metadata` returns. **`xmp` is the
  packet as is.**
- **`colour`**: each of `nclx` and `icc` that is `Some` is written as its own `colr` box, `nclx`
  first. When both are `None` no `colr` box is written and the decoder's default applies; the
  writer does not guess one.
- **`av1c`** is the whole `av1C` payload as an encoder returns it: the 4 fixed bytes, then the
  `configOBUs`. **`data`** is the item data: the coded OBUs of the one frame, a temporal unit with
  the sequence header, as AVIF requires.
- **The writer checks only**: `av1c` has at least 4 bytes and its first byte is `0x81` (marker 1,
  version 1); `depth` is 8, 10 or 12 (colour and alpha); `width` and `height` are at least 1 and
  `width * height` is at most `max_pixels`; no item data is empty (an `iloc` extent length of 0
  means "to the end of the file"); the alpha plane has the width, height and depth of the colour
  image (libavif refuses another); `irot` is at most 3; Exif is at least the 8-byte TIFF header
  and starts with `II*\0` or `MM\0*`, since the writer puts offset 0 before it; Exif (with its 4-byte prefix) and XMP are at
  most `max_metadata_bytes`, so the file reads back with the same limits. Bad input is
  `Error::Malformed` with the field name (`"av1C"`, `"depth"`, `"ispe"`, `"item data"`, `"alpha"`,
  `"irot"`, `"Exif"`, `"XMP"`), or
  `Error::LimitExceeded`. `pixi` is written from `depth` and `monochrome`; they are not compared
  with the `av1C` or the bitstream.

### Orientation

`irot` and `imir` are properties of the item: the pixels stay as stored and the viewer applies the
transform (`irot` first, then `imir`). There are two modes.

**(a) Carry the orientation of a source file.** The pixels are the source's stored pixels; pass its
transforms.

```rust
// A source with irot 90 (anticlockwise) and imir axis 1, e.g. from Heif::primary_image().transforms.
let orientation = Orientation { irot: 1, imir: Some(Axis::LeftRight) };
let file = write_avif(&AvifImage { orientation, ..image }, &limits, &cancel)?;
```

**(b) The caller already rotated the pixels.** Pass `Orientation::NONE`: no `irot` and no `imir` box
is written, so a viewer shows the pixels as they are.

```rust
let file = write_avif(&AvifImage { orientation: Orientation::NONE, ..image }, &limits, &cancel)?;
```

Do not mix the two: pixels that were rotated and a copy of the source's `irot` rotate twice. The
Exif orientation tag is not touched either way, since the Exif bytes are the caller's: a caller that
rotated the pixels must also pass Exif with the tag reset (or none).

## Layout

```
ftyp   major 'avif', minor 0, compatible 'avif' 'mif1' 'miaf'
meta   FullBox v0
  hdlr   'pict', empty name
  pitm   v0, item 1
  iloc   v0, offset and length 4 bytes (8 bytes when a value needs more than 32 bits),
         base_offset_size 0, one extent per item, construction method 0, absolute offsets
  iinf   v0, one infe v2 per item, empty names
  iref   v0, only if there is an alpha, Exif or XMP item
  iprp   ipco (deduplicated properties), ipma v0 with flags 0 (7-bit indices)
mdat   32-bit size, or largesize (size = 1) when the payload is 4 GiB or more
```

Items, in this order, with ids from 1: the colour item (`av01`), the alpha item (`av01`, if any),
the Exif item (`Exif`, if any), the XMP item (`mime`, content type `application/rdf+xml`, if any).
The `mdat` payload holds their data in the same order. The Exif item data is 4 zero bytes and then
the caller's bytes.

References: `auxl` from alpha to the colour item; `cdsc` from the Exif item and from the XMP item to
the colour item; `prem` from the colour item to the alpha item when `premultiplied`.

Properties of the colour item, in `ipma` order: `ispe`, `pixi` (3 channels, or 1 when
`monochrome`), `av1C` (essential), `colr` `nclx`, `colr` `prof`, `irot` (essential, if `irot` is not
0), `imir` (essential, if `Some`). The transformative properties come last, `irot` before `imir`.
Properties of the alpha item: `ispe`, `pixi` (1 channel), `av1C` (essential), `auxC` with the type
`urn:mpeg:mpegB:cicp:systems:auxiliary:alpha` (not essential), then the same `irot` and `imir` as
the colour item, as libavif writes them. Properties with equal bytes (the `ispe` and `av1C` of
colour and alpha, usually) share one `ipco` entry.

`meta` is built with fixed-size `iloc` fields, so its length does not depend on the offsets: it is
built once to learn its length, the offsets are computed, and it is built again.

## Limits

`max_alloc` is charged before each allocation: the property boxes and the `meta` box (the caller's
`av1C` and ICC bytes are copied into both), then the output `Vec`, whose capacity is the file size,
reserved once with `try_reserve_exact` (`Error::OutOfMemory` when the allocator refuses). The
caller's input slices are not charged. The cancel flag is checked at the start, after the plan and
before each item is copied. See docs/limits.md.

## Not written

- **grid** (`grid` items, tiles): the caller has one AV1 frame. A tiled file is a different
  structure (a derived image and `dimg` references), left to a caller that has tiles.
- **thumbnails** (`thmb`): another image to encode. A caller that wants one can write it as a
  second file.
- **`clap`**: crop is the caller's pixels; `clap` has rounding rules that libavif and libheif read
  differently (docs/transforms.md), so a writer that emitted one would need a rule per reader.
- **`pasp`**: pixel aspect ratio other than 1:1 is rare for AV1 stills, and the source's value is
  not part of the contract above.
- **gain maps** (`tmap`): a gain map is an HDR image pair with its own metadata (docs/gainmap.md),
  not one still.
- **image sequences** (`moov`, `avis`): a different file structure (tracks), not a still. `MovieWriter` writes an `av01` track as a fragmented MP4 (docs/fmp4-writer.md).
- **`mini`**: the compact header is a draft that readers support unevenly; the `meta` form is read
  everywhere.
- **depth maps, layers (`a1op`, `lsel`, `a1lx`), HDR properties (`clli`, `mdcv`)**: not in the
  contract; add them when a caller needs them.

## Tests

`tests/write.rs` writes files for the cases of the contract and reads them back with `parse`. The
CI oracle rewraps the libavif test files and compares decodes (docs/parity.md, "AVIF writer").
