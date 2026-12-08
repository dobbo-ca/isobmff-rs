//! `write_avif`: files for several cases, read back with `parse`, `Heif::image`, `item_bytes` and
//! `metadata`, and the errors of bad input. The AV1 payloads are fake bytes: the writer does not
//! look inside them.

use std::sync::atomic::AtomicBool;

use isobmff::{
    AvifAlpha, AvifColour, AvifImage, Axis, Codec, CodecConfig, Colour, Error, FourCc, Heif,
    ImageKind, Limit, Limits, Nclx, Orientation, Transform, write_avif,
};

/// `av1C`: profile 0, level 0, 8 bit 4:2:0, then the `configOBUs` `[0x0a, 0x00]`.
const AV1C: [u8; 6] = [0x81, 0x00, 0x0c, 0x00, 0x0a, 0x00];
const DATA: [u8; 9] = [0x12, 0x00, 0x0a, 0x0a, 0, 0, 0, 1, 0xff];
const ALPHA_DATA: [u8; 5] = [0x12, 0x00, 0x0a, 0x01, 0x07];
const ALPHA_URN: &str = "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";
const EXIF: &[u8] = b"MM\0*\0\0\0\x08fake exif";
const XMP: &[u8] = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>";
const ICC: &[u8] = b"fake-icc-profile";

fn base() -> AvifImage<'static> {
    AvifImage {
        width: 64,
        height: 48,
        av1c: &AV1C,
        data: &DATA,
        depth: 8,
        monochrome: false,
        colour: AvifColour::default(),
        orientation: Orientation::NONE,
        alpha: None,
        exif: None,
        xmp: None,
    }
}

fn alpha(premultiplied: bool) -> AvifAlpha<'static> {
    AvifAlpha {
        width: 64,
        height: 48,
        av1c: &AV1C,
        data: &ALPHA_DATA,
        depth: 8,
        premultiplied,
    }
}

fn write(image: &AvifImage<'_>) -> Vec<u8> {
    write_avif(image, &Limits::default(), &AtomicBool::new(false)).unwrap()
}

fn parse(file: &[u8]) -> Heif {
    isobmff::parse(file, &Limits::default(), &AtomicBool::new(false)).unwrap()
}

fn item_bytes(heif: &Heif, file: &[u8], id: u32) -> Vec<u8> {
    heif.item_bytes(file, id, &Limits::default(), &AtomicBool::new(false))
        .unwrap()
        .into_owned()
}

fn kinds(heif: &Heif) -> Vec<[u8; 4]> {
    heif.items.iter().map(|i| i.item_type.0).collect()
}

fn has_property(heif: &Heif, kind: &[u8; 4]) -> bool {
    heif.properties.iter().any(|p| p.kind == FourCc(*kind))
}

#[test]
fn plain_8_bit() {
    let file = write(&base());
    let heif = parse(&file);
    assert_eq!(heif.ftyp.major, FourCc(*b"avif"));
    assert_eq!(heif.ftyp.minor_version, 0);
    assert!(heif.ftyp.has_brand(b"mif1") && heif.ftyp.has_brand(b"miaf"));
    assert_eq!(heif.primary, 1);
    assert_eq!(kinds(&heif), [*b"av01"]);
    let img = heif.primary_image().unwrap();
    assert_eq!((img.width, img.height), (64, 48));
    assert_eq!(img.pixi, Some(vec![8, 8, 8]));
    let ImageKind::Coded {
        codec: Codec::Av1,
        config: CodecConfig::Av1(c),
    } = &img.kind
    else {
        panic!("not an av01 image: {:?}", img.kind)
    };
    assert_eq!((c.seq_profile, c.depth(), c.yuv_format()), (0, 8, 420));
    assert_eq!(Heif::slice(&file, c.raw), Some(&AV1C[..]));
    assert_eq!(Heif::slice(&file, c.config_obus), Some(&AV1C[4..]));
    assert_eq!(item_bytes(&heif, &file, 1), DATA);
    assert!(img.colour.is_empty() && img.transforms.is_empty());
    assert!(img.alpha.is_none() && img.aux.is_empty() && !img.premultiplied);
    assert!(img.exif.is_empty() && img.xmp.is_empty());
    assert!(heif.references.is_empty());
    assert_eq!(heif.top_level_images(), [1]);
    // av1C is essential, ispe and pixi are not.
    let item = heif.item(1).unwrap();
    let essential: Vec<bool> = item.associations.iter().map(|a| a.essential).collect();
    assert_eq!(essential, [false, false, true]);
    let av1c = &heif.properties[usize::from(item.associations[2].index) - 1];
    assert_eq!(av1c.kind, FourCc(*b"av1C"));
    let m = heif
        .metadata(&file, 1, &Limits::default(), &AtomicBool::new(false))
        .unwrap();
    assert!(m.exif.is_none() && m.xmp.is_none());
}

#[test]
fn monochrome_10_bit() {
    // av1C byte 2: high_bitdepth and monochrome.
    let av1c = [0x81, 0x00, 0x5c, 0x00];
    let file = write(&AvifImage {
        depth: 10,
        monochrome: true,
        av1c: &av1c,
        ..base()
    });
    let img = parse(&file).primary_image().unwrap();
    assert_eq!(img.pixi, Some(vec![10]));
    let ImageKind::Coded {
        config: CodecConfig::Av1(c),
        ..
    } = &img.kind
    else {
        panic!("not an av01 image")
    };
    assert_eq!((c.depth(), c.yuv_format()), (10, 400));
    let file = write(&AvifImage {
        depth: 12,
        ..base()
    });
    assert_eq!(
        parse(&file).primary_image().unwrap().pixi,
        Some(vec![12, 12, 12])
    );
}

#[test]
fn alpha_and_premultiplied() {
    for premultiplied in [false, true] {
        let file = write(&AvifImage {
            alpha: Some(alpha(premultiplied)),
            ..base()
        });
        let heif = parse(&file);
        assert_eq!(kinds(&heif), [*b"av01", *b"av01"]);
        assert_eq!(heif.top_level_images(), [1]);
        let img = heif.primary_image().unwrap();
        assert_eq!(img.alpha, Some(2));
        assert_eq!(img.aux.len(), 1);
        assert_eq!((img.aux[0].id, &*img.aux[0].aux_type), (2, ALPHA_URN));
        assert_eq!(img.premultiplied, premultiplied);
        assert_eq!(item_bytes(&heif, &file, 1), DATA);
        assert_eq!(item_bytes(&heif, &file, 2), ALPHA_DATA);
        let a = heif.image(2).unwrap();
        assert_eq!((a.width, a.height), (64, 48));
        assert_eq!(a.pixi, Some(vec![8]));
        assert!(matches!(
            a.kind,
            ImageKind::Coded {
                codec: Codec::Av1,
                ..
            }
        ));
        let av1c = heif.item(2).unwrap().associations[2];
        assert!(av1c.essential);
        let auxc = heif.item(2).unwrap().associations[3];
        assert!(!auxc.essential);
        assert_eq!(
            heif.properties[usize::from(auxc.index) - 1].kind,
            FourCc(*b"auxC")
        );
    }
}

#[test]
fn alpha_must_match_the_colour_image() {
    let go = |a: AvifAlpha<'static>| {
        write_avif(
            &AvifImage {
                alpha: Some(a),
                ..base()
            },
            &Limits::default(),
            &AtomicBool::new(false),
        )
        .unwrap_err()
    };
    let a = alpha(false);
    for bad in [
        AvifAlpha { width: 32, ..a },
        AvifAlpha { height: 24, ..a },
        AvifAlpha { depth: 10, ..a },
    ] {
        assert_eq!(go(bad), Error::Malformed("alpha"));
    }
}

#[test]
fn empty_items_and_bad_exif_are_refused() {
    let go = |image: &AvifImage<'_>| {
        write_avif(image, &Limits::default(), &AtomicBool::new(false)).unwrap_err()
    };
    assert_eq!(
        go(&AvifImage {
            data: &[],
            ..base()
        }),
        Error::Malformed("item data")
    );
    let a = AvifAlpha {
        data: &[],
        ..alpha(false)
    };
    assert_eq!(
        go(&AvifImage {
            alpha: Some(a),
            ..base()
        }),
        Error::Malformed("item data")
    );
    assert_eq!(
        go(&AvifImage {
            xmp: Some(&[]),
            ..base()
        }),
        Error::Malformed("XMP")
    );
    for exif in [
        &b""[..],
        b"MM\0*",
        b"Exif\0\0MM\0*\0\0\0\x08",
        b"\0\0\0\0\0\0\0\0",
    ] {
        assert_eq!(
            go(&AvifImage {
                exif: Some(exif),
                ..base()
            }),
            Error::Malformed("Exif")
        );
    }
}

#[test]
fn equal_properties_are_shared() {
    let file = write(&AvifImage {
        alpha: Some(alpha(false)),
        ..base()
    });
    let heif = parse(&file);
    let colour = &heif.item(1).unwrap().associations;
    let alpha = &heif.item(2).unwrap().associations;
    // ispe and av1C are the same bytes for both items; pixi and auxC are not.
    assert_eq!(colour[0].index, alpha[0].index);
    assert_ne!(colour[1].index, alpha[1].index);
    assert_eq!(colour[2].index, alpha[2].index);
    // ispe, pixi (3), pixi (1), av1C, auxC
    assert_eq!(heif.properties.len(), 5);
}

#[test]
fn nclx_and_icc() {
    let nclx = Nclx {
        primaries: 1,
        transfer: 13,
        matrix: 6,
        full_range: true,
    };
    let file = write(&AvifImage {
        colour: AvifColour {
            nclx: Some(nclx),
            icc: Some(ICC),
        },
        ..base()
    });
    let heif = parse(&file);
    let img = heif.primary_image().unwrap();
    assert_eq!(img.colour.len(), 2);
    assert_eq!(
        img.colour[0],
        Colour::Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: true
        }
    );
    let Colour::Icc(e) = img.colour[1] else {
        panic!("not an ICC profile: {:?}", img.colour[1])
    };
    assert_eq!(Heif::slice(&file, e), Some(ICC));

    let only = |colour| {
        let file = write(&AvifImage { colour, ..base() });
        parse(&file).primary_image().unwrap().colour
    };
    let not_full = Nclx {
        full_range: false,
        ..nclx
    };
    assert_eq!(
        only(AvifColour {
            nclx: Some(not_full),
            icc: None
        }),
        [Colour::Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: false
        }]
    );
    assert!(only(AvifColour::default()).is_empty());
    assert_eq!(
        only(AvifColour {
            nclx: None,
            icc: Some(ICC)
        })
        .len(),
        1
    );
}

#[test]
fn orientation_carried_from_the_source() {
    let o = Orientation {
        irot: 1,
        imir: Some(Axis::TopBottom),
    };
    let file = write(&AvifImage {
        orientation: o,
        alpha: Some(alpha(false)),
        ..base()
    });
    let heif = parse(&file);
    let want = [Transform::Rotate(90), Transform::Mirror(Axis::TopBottom)];
    assert_eq!(heif.primary_image().unwrap().transforms, want);
    // The alpha item has the transforms of the colour item.
    assert_eq!(heif.image(2).unwrap().transforms, want);
    // irot and imir are essential, and come after av1C.
    let item = heif.item(1).unwrap();
    let tail: Vec<(bool, [u8; 4])> = item.associations[2..]
        .iter()
        .map(|a| {
            (
                a.essential,
                heif.properties[usize::from(a.index) - 1].kind.0,
            )
        })
        .collect();
    assert_eq!(tail, [(true, *b"av1C"), (true, *b"irot"), (true, *b"imir")]);

    for (irot, angle) in [(1, 90), (2, 180), (3, 270)] {
        let o = Orientation { irot, imir: None };
        let file = write(&AvifImage {
            orientation: o,
            ..base()
        });
        let heif = parse(&file);
        assert_eq!(
            heif.primary_image().unwrap().transforms,
            [Transform::Rotate(angle)]
        );
        assert!(!has_property(&heif, b"imir"));
    }
    let o = Orientation {
        irot: 0,
        imir: Some(Axis::LeftRight),
    };
    let file = write(&AvifImage {
        orientation: o,
        ..base()
    });
    let heif = parse(&file);
    assert_eq!(
        heif.primary_image().unwrap().transforms,
        [Transform::Mirror(Axis::LeftRight)]
    );
    assert!(!has_property(&heif, b"irot"));
}

#[test]
fn orientation_none_writes_no_box() {
    let file = write(&AvifImage {
        alpha: Some(alpha(false)),
        ..base()
    });
    let heif = parse(&file);
    assert!(!has_property(&heif, b"irot") && !has_property(&heif, b"imir"));
    assert!(heif.primary_image().unwrap().transforms.is_empty());
    assert!(heif.image(2).unwrap().transforms.is_empty());
}

#[test]
fn exif_and_xmp() {
    let file = write(&AvifImage {
        exif: Some(EXIF),
        xmp: Some(XMP),
        ..base()
    });
    let heif = parse(&file);
    assert_eq!(kinds(&heif), [*b"av01", *b"Exif", *b"mime"]);
    assert_eq!(heif.item(3).unwrap().content_type, "application/rdf+xml");
    let img = heif.primary_image().unwrap();
    assert_eq!(
        (img.exif.as_slice(), img.xmp.as_slice()),
        (&[2][..], &[3][..])
    );
    let m = heif
        .metadata(&file, 1, &Limits::default(), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(m.exif.as_deref(), Some(EXIF));
    assert_eq!(m.xmp.as_deref(), Some(XMP));
    // The Exif item is the offset field (0) and the caller's bytes.
    assert_eq!(item_bytes(&heif, &file, 2), [&[0u8; 4][..], EXIF].concat());
    assert_eq!(item_bytes(&heif, &file, 3), XMP);
    assert_eq!(item_bytes(&heif, &file, 1), DATA);
    assert_eq!(heif.top_level_images(), [1]);

    for (exif, xmp, items) in [(Some(EXIF), None, 2), (None, Some(XMP), 2), (None, None, 1)] {
        let file = write(&AvifImage {
            exif,
            xmp,
            ..base()
        });
        let heif = parse(&file);
        assert_eq!(heif.items.len(), items);
        let m = heif
            .metadata(&file, 1, &Limits::default(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(m.exif.as_deref(), exif);
        assert_eq!(m.xmp.as_deref(), xmp);
    }
}

#[test]
fn everything_at_once() {
    let file = write(&AvifImage {
        colour: AvifColour {
            nclx: Some(Nclx {
                primaries: 9,
                transfer: 16,
                matrix: 9,
                full_range: false,
            }),
            icc: Some(ICC),
        },
        orientation: Orientation {
            irot: 3,
            imir: Some(Axis::LeftRight),
        },
        alpha: Some(AvifAlpha {
            depth: 10,
            ..alpha(true)
        }),
        exif: Some(EXIF),
        xmp: Some(XMP),
        depth: 10,
        ..base()
    });
    let heif = parse(&file);
    assert_eq!(kinds(&heif), [*b"av01", *b"av01", *b"Exif", *b"mime"]);
    let img = heif.primary_image().unwrap();
    assert_eq!(img.alpha, Some(2));
    assert!(img.premultiplied);
    assert_eq!(
        (img.exif.as_slice(), img.xmp.as_slice()),
        (&[3][..], &[4][..])
    );
    assert_eq!(img.colour.len(), 2);
    assert_eq!(img.transforms.len(), 2);
    // (type, from, to), as the writer lists them.
    let want: [(&[u8; 4], u32, u32); 4] = [
        (b"auxl", 2, 1),
        (b"prem", 1, 2),
        (b"cdsc", 3, 1),
        (b"cdsc", 4, 1),
    ];
    let mut got: Vec<(FourCc, u32, Vec<u32>)> = heif
        .references
        .iter()
        .map(|r| (r.kind, r.from, r.to.clone()))
        .collect();
    got.sort();
    let mut want: Vec<(FourCc, u32, Vec<u32>)> = want
        .iter()
        .map(|&(k, f, t)| (FourCc(*k), f, vec![t]))
        .collect();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(item_bytes(&heif, &file, 1), DATA);
    assert_eq!(item_bytes(&heif, &file, 2), ALPHA_DATA);
}

#[test]
fn larger_payloads_read_back_exactly() {
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let icc: Vec<u8> = (0..70_000u32).map(|i| (i % 13) as u8).collect();
    let exif: Vec<u8> = EXIF
        .iter()
        .copied()
        .chain((0..5_000u32).map(|i| (i % 7) as u8))
        .collect();
    let file = write(&AvifImage {
        data: &data,
        colour: AvifColour {
            nclx: None,
            icc: Some(&icc),
        },
        exif: Some(&exif),
        ..base()
    });
    let heif = parse(&file);
    assert_eq!(item_bytes(&heif, &file, 1), data);
    let Colour::Icc(e) = heif.primary_image().unwrap().colour[0] else {
        panic!("not an ICC profile")
    };
    assert_eq!(Heif::slice(&file, e), Some(&icc[..]));
    let m = heif
        .metadata(&file, 1, &Limits::default(), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(m.exif.as_deref(), Some(&exif[..]));
}

#[test]
fn the_same_input_gives_the_same_file() {
    let image = AvifImage {
        alpha: Some(alpha(true)),
        exif: Some(EXIF),
        xmp: Some(XMP),
        ..base()
    };
    assert_eq!(write(&image), write(&image));
}

#[test]
fn bad_input_is_an_error() {
    let go = |image: &AvifImage<'_>| {
        write_avif(image, &Limits::default(), &AtomicBool::new(false)).unwrap_err()
    };
    for av1c in [
        &[][..],
        &[0x81, 0, 0][..],
        &[0x80, 0, 0x0c, 0][..],
        &[0x01, 0, 0x0c, 0][..],
    ] {
        assert_eq!(go(&AvifImage { av1c, ..base() }), Error::Malformed("av1C"));
        let a = AvifAlpha {
            av1c,
            ..alpha(false)
        };
        assert_eq!(
            go(&AvifImage {
                alpha: Some(a),
                ..base()
            }),
            Error::Malformed("av1C")
        );
    }
    for depth in [0, 1, 7, 9, 11, 13, 16, 255] {
        assert_eq!(
            go(&AvifImage { depth, ..base() }),
            Error::Malformed("depth")
        );
        let a = AvifAlpha {
            depth,
            ..alpha(false)
        };
        assert_eq!(
            go(&AvifImage {
                alpha: Some(a),
                ..base()
            }),
            Error::Malformed("depth")
        );
    }
    for (width, height) in [(0, 48), (64, 0), (0, 0)] {
        let bad = AvifImage {
            width,
            height,
            ..base()
        };
        assert_eq!(go(&bad), Error::Malformed("ispe"));
        let a = AvifAlpha {
            width,
            height,
            ..alpha(false)
        };
        assert_eq!(
            go(&AvifImage {
                alpha: Some(a),
                ..base()
            }),
            Error::Malformed("ispe")
        );
    }
    for irot in [4, 5, 255] {
        let orientation = Orientation { irot, imir: None };
        assert_eq!(
            go(&AvifImage {
                orientation,
                ..base()
            }),
            Error::Malformed("irot")
        );
    }
    // A size above `max_pixels` would not parse back.
    let limits = Limits {
        max_pixels: 64 * 48 - 1,
        ..Limits::default()
    };
    assert_eq!(
        write_avif(&base(), &limits, &AtomicBool::new(false)),
        Err(Error::LimitExceeded(Limit::Pixels))
    );
    let limits = Limits {
        max_metadata_bytes: XMP.len() - 1,
        ..Limits::default()
    };
    let image = AvifImage {
        xmp: Some(XMP),
        ..base()
    };
    assert_eq!(
        write_avif(&image, &limits, &AtomicBool::new(false)),
        Err(Error::LimitExceeded(Limit::MetadataBytes))
    );
    // The limit counts the whole item: XMP as it is, Exif with its 4-byte offset field.
    let at = |max_metadata_bytes: usize, image: &AvifImage<'_>| {
        let limits = Limits {
            max_metadata_bytes,
            ..Limits::default()
        };
        write_avif(image, &limits, &AtomicBool::new(false))
    };
    assert!(at(XMP.len(), &image).is_ok());
    let image = AvifImage {
        exif: Some(EXIF),
        ..base()
    };
    assert_eq!(
        at(EXIF.len() + 3, &image),
        Err(Error::LimitExceeded(Limit::MetadataBytes))
    );
    assert!(at(EXIF.len() + 4, &image).is_ok());
}

#[test]
fn max_alloc_is_enforced() {
    let image = AvifImage {
        alpha: Some(alpha(false)),
        exif: Some(EXIF),
        xmp: Some(XMP),
        colour: AvifColour {
            nclx: None,
            icc: Some(ICC),
        },
        ..base()
    };
    let cancel = AtomicBool::new(false);
    let size = write(&image).len();
    for max_alloc in [0, 1, 100, size - 1] {
        let limits = Limits {
            max_alloc,
            ..Limits::default()
        };
        assert_eq!(
            write_avif(&image, &limits, &cancel),
            Err(Error::LimitExceeded(Limit::Alloc)),
            "max_alloc {max_alloc}"
        );
    }
    // The output, the properties and `meta` are all charged: a few KiB above the file is enough
    // for this small image.
    let limits = Limits {
        max_alloc: size + (4 << 10),
        ..Limits::default()
    };
    assert!(write_avif(&image, &limits, &cancel).is_ok());
}

#[test]
fn cancel_flag() {
    let cancel = AtomicBool::new(true);
    assert_eq!(
        write_avif(&base(), &Limits::default(), &cancel),
        Err(Error::Cancelled)
    );
}
