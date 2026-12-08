//! The rewrap side of the writer oracle (docs/parity.md, "AVIF writer"). CI only.
//!
//! ```text
//! avifw <in.avif> <out.avif>
//! ```
//!
//! Reads a single-image AVIF with `isobmff::parse`, takes the primary item (its `av1C` payload,
//! item data, `ispe`, bit depth and chroma format from the `av1C`, `colr`, `irot` and `imir`), its
//! alpha item (`auxl`, `prem`) and the Exif and XMP bytes of `Heif::metadata`, and writes them
//! again with `isobmff::write_avif`.
//!
//! Exit status: 0 written; 10 skipped, with `skip<TAB><reason>` on stdout, for a file that the
//! writer does not represent (grid, sequence, `mini`, `clap`, gain map, depth map, more than one
//! auxiliary image, layers, `pasp`, an unparsable file); 1 for a failure of the writer or of an
//! I/O call.

use std::borrow::Cow;
use std::fs;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use isobmff::{
    AvifAlpha, AvifColour, AvifImage, Codec, CodecConfig, Colour, Error, Heif, Image, ImageKind,
    Limits, Nclx, Orientation, Transform, write_avif,
};

enum Outcome {
    Written,
    Skip(&'static str),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = args.as_slice() else {
        eprintln!("usage: avifw <in.avif> <out.avif>");
        return ExitCode::from(2);
    };
    match run(input, output) {
        Ok(Outcome::Written) => ExitCode::SUCCESS,
        Ok(Outcome::Skip(reason)) => {
            println!("skip\t{reason}");
            ExitCode::from(10)
        }
        Err(e) => {
            eprintln!("avifw: {input}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The `av1C` payload, item data and format of an `av01` item.
struct Coded<'a> {
    av1c: &'a [u8],
    data: Cow<'a, [u8]>,
    depth: u8,
    monochrome: bool,
}

/// The `av01` item `img`, or the reason it is skipped.
fn coded<'a>(
    heif: &Heif,
    file: &'a [u8],
    img: &Image,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Coded<'a>, &'static str> {
    let ImageKind::Coded {
        codec: Codec::Av1,
        config: CodecConfig::Av1(c),
    } = &img.kind
    else {
        return Err(match img.kind {
            ImageKind::Grid(_) => "grid",
            ImageKind::Overlay(_) => "overlay",
            _ => "not-av1",
        });
    };
    let av1c = Heif::slice(file, c.raw).ok_or("av1c-range")?;
    let data = heif
        .item_bytes(file, img.id, limits, cancel)
        .map_err(|_| "item-data")?;
    Ok(Coded {
        av1c,
        data,
        depth: c.depth(),
        monochrome: c.monochrome,
    })
}

fn run(input: &str, output: &str) -> Result<Outcome, String> {
    let file = fs::read(input).map_err(|e| format!("read: {e}"))?;
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(heif) = isobmff::parse(&file, &limits, &cancel) else {
        return Ok(Outcome::Skip("unparsable"));
    };
    if heif.mini.is_some() {
        return Ok(Outcome::Skip("mini"));
    }
    if heif.has_moov {
        return Ok(Outcome::Skip("sequence"));
    }
    let Ok(img) = heif.primary_image() else {
        return Ok(Outcome::Skip("no-primary"));
    };
    let item = match coded(&heif, &file, &img, &limits, &cancel) {
        Ok(v) => v,
        Err(reason) => return Ok(Outcome::Skip(reason)),
    };
    if img.width == 0 || img.height == 0 {
        return Ok(Outcome::Skip("no-ispe"));
    }
    if img.gain_map.is_some() {
        return Ok(Outcome::Skip("gain-map"));
    }
    if img.depth.is_some() {
        return Ok(Outcome::Skip("depth-map"));
    }
    if img.layer.is_some() {
        return Ok(Outcome::Skip("layered"));
    }
    if img.pasp.is_some() {
        return Ok(Outcome::Skip("pasp"));
    }
    if img.exif.len() > 1 || img.xmp.len() > 1 {
        return Ok(Outcome::Skip("multiple-metadata"));
    }
    // An `auxl` or `cdsc` reference to more than one item: readers differ on which image it
    // belongs to (libavif drops it), and the writer gives each one target.
    if heif
        .references
        .iter()
        .any(|r| matches!(&r.kind.0, b"auxl" | b"cdsc") && r.to.len() > 1)
    {
        return Ok(Outcome::Skip("multi-target-ref"));
    }

    // irot, then imir: the only order the writer has.
    let mut orientation = Orientation::NONE;
    let mut seen_mirror = false;
    for t in &img.transforms {
        match *t {
            Transform::Clap(_) => return Ok(Outcome::Skip("clap")),
            Transform::Rotate(angle) => {
                if seen_mirror || orientation.irot != 0 {
                    return Ok(Outcome::Skip("transform-order"));
                }
                orientation.irot = u8::try_from(angle / 90 % 4).unwrap_or(0);
            }
            Transform::Mirror(axis) => {
                if seen_mirror {
                    return Ok(Outcome::Skip("transform-order"));
                }
                seen_mirror = true;
                orientation.imir = Some(axis);
            }
        }
    }

    // The first colr of each kind.
    let mut colour = AvifColour::default();
    for c in &img.colour {
        match *c {
            Colour::Nclx {
                primaries,
                transfer,
                matrix,
                full_range,
            } => {
                if colour.nclx.is_none() {
                    colour.nclx = Some(Nclx {
                        primaries,
                        transfer,
                        matrix,
                        full_range,
                    });
                }
            }
            Colour::Icc(extent) => {
                if colour.icc.is_none() {
                    let Some(icc) = Heif::slice(&file, extent) else {
                        return Ok(Outcome::Skip("icc-range"));
                    };
                    colour.icc = Some(icc);
                }
            }
        }
    }

    let alpha_data;
    let alpha = match (img.aux.as_slice(), img.alpha) {
        ([], _) => None,
        ([aux], Some(id)) if aux.id == id => {
            let Ok(a) = heif.image(id) else {
                return Ok(Outcome::Skip("alpha-image"));
            };
            if a.transforms != img.transforms {
                return Ok(Outcome::Skip("alpha-transforms"));
            }
            if a.width == 0 || a.height == 0 {
                return Ok(Outcome::Skip("alpha-no-ispe"));
            }
            let plane = match coded(&heif, &file, &a, &limits, &cancel) {
                Ok(v) => v,
                Err(reason) => return Ok(Outcome::Skip(reason)),
            };
            alpha_data = plane.data;
            Some(AvifAlpha {
                width: a.width,
                height: a.height,
                av1c: plane.av1c,
                data: &alpha_data,
                depth: plane.depth,
                premultiplied: img.premultiplied,
            })
        }
        ([_], _) => return Ok(Outcome::Skip("other-aux")),
        _ => return Ok(Outcome::Skip("multiple-aux")),
    };

    let Ok(meta) = heif.metadata(&file, img.id, &limits, &cancel) else {
        return Ok(Outcome::Skip("metadata"));
    };
    let image = AvifImage {
        width: img.width,
        height: img.height,
        av1c: item.av1c,
        data: &item.data,
        depth: item.depth,
        monochrome: item.monochrome,
        colour,
        orientation,
        alpha,
        exif: meta.exif.as_deref(),
        xmp: meta.xmp.as_deref(),
    };
    // Input that a reader refuses anyway (alpha of another size or depth, Exif not at a TIFF
    // header, an empty item) is skipped, not a writer failure.
    let out = match write_avif(&image, &limits, &cancel) {
        Err(Error::Malformed("alpha")) => return Ok(Outcome::Skip("alpha-size")),
        Err(Error::Malformed("Exif")) => return Ok(Outcome::Skip("exif-header")),
        Err(Error::Malformed("item data" | "XMP")) => return Ok(Outcome::Skip("empty-item")),
        r => r.map_err(|e| format!("write_avif: {e}"))?,
    };
    fs::write(output, out).map_err(|e| format!("write: {e}"))?;
    Ok(Outcome::Written)
}
