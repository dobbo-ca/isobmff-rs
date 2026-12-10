//! Raw extents and the `meta`/`tapt` scan of `parse_movie` and `read_movie`: every level, every
//! layout, `tail`, limits and cancel. The files are built here from bytes; nothing comes from the
//! corpus.

mod common;

use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use common::*;
use isobmff::{
    ApertureDim, Error, Extent, FourCc, Limit, Limits, MetaBox, MetaForm, Movie, RawBoxes, Tapt,
    parse_movie, read_movie,
};

/// `parse_movie` and `read_movie` over the same bytes, which must agree (`stats` included).
fn parse(file: &[u8]) -> Movie {
    let (d, c) = (Limits::default(), AtomicBool::new(false));
    let m = parse_movie(file, &d, &c).unwrap();
    let r = read_movie(Cursor::new(file), &d, &c).unwrap();
    assert_eq!(m, r);
    assert_eq!(m.stats, r.stats);
    m
}

fn kinds(v: &[(FourCc, Extent)]) -> Vec<String> {
    v.iter().map(|(k, _)| k.to_string()).collect()
}

/// The extent of the first `whole` box in `f`.
fn ext(f: &[u8], whole: &[u8]) -> Extent {
    Extent {
        offset: find(f, whole),
        length: whole.len() as u64,
    }
}

// ---- builders ----

/// A `meta` of the FullBox form (a zero word, then the children) or the plain form.
fn meta_box(full: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let head: &[u8] = if full { &[0; 4] } else { &[] };
    bx(b"meta", &cat(&[head, &children.concat()]))
}

fn keys_box(tag: u8) -> Vec<u8> {
    let key = [b'c', b'o', b'm', b'.', tag];
    fbx(
        b"keys",
        0,
        0,
        &cat(&[&1u32.to_be_bytes(), &13u32.to_be_bytes(), b"mdta", &key]),
    )
}

fn ilst_box(tag: u8) -> Vec<u8> {
    let data = bx(
        b"data",
        &cat(&[&1u32.to_be_bytes(), &0u32.to_be_bytes(), &[tag]]),
    );
    bx(b"ilst", &bx(&[0, 0, 0, 1], &data))
}

/// An `iloc` with 4-byte offsets and lengths and no base offset. Items are (construction method,
/// extents as (offset, length)); the method is written for versions 1 and 2 only.
fn iloc(version: u8, items: &[(u16, Vec<(u32, u32)>)]) -> Vec<u8> {
    let mut b = vec![0x44, 0];
    if version < 2 {
        b.extend_from_slice(&(items.len() as u16).to_be_bytes());
    } else {
        b.extend_from_slice(&(items.len() as u32).to_be_bytes());
    }
    for (i, (method, extents)) in items.iter().enumerate() {
        let id = i as u32 + 1;
        if version < 2 {
            b.extend_from_slice(&(id as u16).to_be_bytes());
        } else {
            b.extend_from_slice(&id.to_be_bytes());
        }
        if version > 0 {
            b.extend_from_slice(&method.to_be_bytes());
        }
        b.extend_from_slice(&0u16.to_be_bytes()); // data_reference_index
        b.extend_from_slice(&(extents.len() as u16).to_be_bytes());
        for (offset, length) in extents {
            b.extend_from_slice(&offset.to_be_bytes());
            b.extend_from_slice(&length.to_be_bytes());
        }
    }
    fbx(b"iloc", version, 0, &b)
}

/// A `clef`, `prof` or `enof`: version 0, flags 0, 16.16 width and height.
fn aperture(kind: &[u8; 4], w: u32, h: u32) -> Vec<u8> {
    fbx(kind, 0, 0, &cat(&[&w.to_be_bytes(), &h.to_be_bytes()]))
}

fn tapt_box(children: &[Vec<u8>]) -> Vec<u8> {
    bx(b"tapt", &children.concat())
}

fn tables() -> [Vec<u8>; 4] {
    [stts(&[]), stsc(&[]), stsz(&[]), stco(&[])]
}

/// A video track without samples and with these extra children of `trak`.
fn trak(extra: &[Vec<u8>]) -> Trak {
    let mut t = Trak::video(1, &tables());
    t.trak_extra = extra.to_vec();
    t
}

fn file_with_trak(extra: &[Vec<u8>]) -> Vec<u8> {
    mp4(&moov(&[trak(extra).build()], &[]), 100)
}

fn ftyp() -> Vec<u8> {
    bx(b"ftyp", b"isom\0\0\0\0isom")
}

/// What a `meta` of one `hdlr` child must give.
fn expect(f: &[u8], whole: &[u8], handler: &[u8; 4], form: MetaForm, in_udta: bool) -> MetaBox {
    MetaBox {
        whole: ext(f, whole),
        handler: Some(FourCc(*handler)),
        keys: Vec::new(),
        ilst: Vec::new(),
        form,
        iloc_file_offset: Some(false),
        in_udta,
    }
}

fn dim(f: &[u8], whole: &[u8], kind: &[u8; 4], dims: Option<(u8, u32, u32, u32)>) -> ApertureDim {
    ApertureDim {
        kind: FourCc(*kind),
        whole: ext(f, whole),
        dims,
    }
}

/// A `moof` with `meta` boxes at both levels, in the places the scan must find them: the `moof`,
/// a `udta` of the `moof`, a `traf` of track 1 (a `meta` before its `tfhd`, one after, one under
/// a `udta`) and a `traf` of an unknown track (kept whole, with a `meta`). The handlers are
/// `mf01`, `mf02`, `tf00`, `tf01`, `tf02`, `tf03`, in file order.
fn frag_meta_moof() -> Vec<u8> {
    let m = |h: &[u8; 4]| meta_box(true, &[hdlr(h)]);
    moof(&[
        m(b"mf01"),
        bx(b"udta", &m(b"mf02")),
        traf(&[
            m(b"tf00"),
            tfhd(1, 0x2_0000, &[]),
            m(b"tf01"),
            bx(b"udta", &m(b"tf02")),
        ]),
        traf(&[tfhd(9, 0x2_0000, &[]), m(b"tf03")]),
    ])
}

/// Every kind of raw box at every level: top-level `meta` (before `moov`), `uuid`, `udta`; the
/// same in `moov` and in the track; `tref` and `tapt`; a fragmented `moof`; a damaged tail.
fn kitchen() -> Vec<u8> {
    let t = trak(&[
        meta_box(
            true,
            &[
                hdlr(b"tk01"),
                keys_box(1),
                ilst_box(1),
                iloc(1, &[(0, vec![(0, 0)])]),
            ],
        ),
        bx(
            b"udta",
            &cat(&[&meta_box(false, &[hdlr(b"tk02")]), &[0; 4]]),
        ),
        bx(b"uuid", &[1; 20]),
        bx(b"tref", &[0; 8]),
        tapt_box(&[
            aperture(b"clef", 64 << 16, 48 << 16),
            aperture(b"prof", 1, 2),
        ]),
    ]);
    let mv = moov(
        &[t.build()],
        &[
            meta_box(false, &[hdlr(b"mv01"), keys_box(2), ilst_box(2)]),
            bx(b"udta", &cat(&[&meta_box(true, &[hdlr(b"mv02")]), &[0; 4]])),
            bx(b"uuid", &[2; 20]),
            bx(b"mvex", &trex(1, 1, 10, 4, 0)),
        ],
    );
    cat(&[
        &ftyp(),
        &meta_box(true, &[hdlr(b"top1")]),
        &mv,
        &frag_meta_moof(),
        &bx(b"mdat", &[0; 16]),
        &bx(b"uuid", &[3; 20]),
        &bx(b"udta", &meta_box(true, &[hdlr(b"top2")])),
        &[0, 0, 0, 0x40, b'f', b'r', b'e', b'e'],
    ])
}

// ---- the levels ----

#[test]
fn file_level() {
    let before = meta_box(true, &[hdlr(b"top1")]);
    let inner = meta_box(false, &[hdlr(b"top2")]);
    // A child that is not a `meta` and the QuickTime terminator.
    let udta = bx(
        b"udta",
        &cat(&[
            &bx(&[0xa9, b'n', b'a', b'm'], &[1, 2, 3, 4]),
            &inner,
            &[0; 4],
        ]),
    );
    let uuid = bx(b"uuid", &[5; 20]);
    let f = cat(&[
        &ftyp(),
        &before,
        &moov(&[trak(&[]).build()], &[]),
        &uuid,
        &udta,
    ]);
    let m = parse(&f);
    assert_eq!(
        m.top,
        RawBoxes {
            udta: vec![ext(&f, &udta)],
            meta: vec![
                expect(&f, &before, b"top1", MetaForm::FullBox, false),
                expect(&f, &inner, b"top2", MetaForm::Plain, true),
            ],
            uuid: vec![ext(&f, &uuid)],
            tref: Vec::new(),
            tapt: Vec::new(),
        }
    );
    assert_eq!(m.moov, RawBoxes::default());
    assert_eq!(m.tracks[0].raw, RawBoxes::default());
    assert_eq!(kinds(&m.other_boxes), ["meta", "uuid", "udta"]);
    assert_eq!(m.fragment_other_from, 3);
    assert!(m.frag_meta.is_empty());
    assert_eq!(m.tail, None);
}

#[test]
fn moov_level() {
    let meta = meta_box(false, &[hdlr(b"mv01"), keys_box(1), ilst_box(1)]);
    let inner = meta_box(true, &[hdlr(b"mv02"), ilst_box(2)]);
    let udta = bx(b"udta", &cat(&[&inner, &[0; 4]]));
    let uuid = bx(b"uuid", &[6; 20]);
    let f = mp4(
        &moov(
            &[trak(&[]).build()],
            &[meta.clone(), udta.clone(), uuid.clone()],
        ),
        100,
    );
    let m = parse(&f);
    assert_eq!(
        m.moov,
        RawBoxes {
            udta: vec![ext(&f, &udta)],
            meta: vec![
                MetaBox {
                    keys: vec![ext(&f, &keys_box(1))],
                    ilst: vec![ext(&f, &ilst_box(1))],
                    ..expect(&f, &meta, b"mv01", MetaForm::Plain, false)
                },
                MetaBox {
                    ilst: vec![ext(&f, &ilst_box(2))],
                    ..expect(&f, &inner, b"mv02", MetaForm::FullBox, true)
                },
            ],
            uuid: vec![ext(&f, &uuid)],
            tref: Vec::new(),
            tapt: Vec::new(),
        }
    );
    assert_eq!(m.top, RawBoxes::default());
    assert_eq!(m.tracks[0].raw, RawBoxes::default());
    assert_eq!(kinds(&m.other_boxes), ["mdat", "meta", "udta", "uuid"]);
    assert_eq!(m.fragment_other_from, 4);
}

#[test]
fn trak_level() {
    let meta = meta_box(true, &[hdlr(b"tk01"), iloc(0, &[(0, vec![(100, 10)])])]);
    let inner = meta_box(true, &[hdlr(b"tk02")]);
    let udta = bx(b"udta", &inner);
    let uuid = bx(b"uuid", &[7; 20]);
    let tref = bx(b"tref", &bx(b"chap", &[0, 0, 0, 2]));
    let clef = aperture(b"clef", 64 << 16, 48 << 16);
    let tapt = tapt_box(std::slice::from_ref(&clef));
    let f = file_with_trak(&[
        meta.clone(),
        udta.clone(),
        uuid.clone(),
        tref.clone(),
        tapt.clone(),
    ]);
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!(
        t.raw,
        RawBoxes {
            udta: vec![ext(&f, &udta)],
            meta: vec![
                MetaBox {
                    iloc_file_offset: Some(true),
                    ..expect(&f, &meta, b"tk01", MetaForm::FullBox, false)
                },
                expect(&f, &inner, b"tk02", MetaForm::FullBox, true),
            ],
            uuid: vec![ext(&f, &uuid)],
            tref: vec![ext(&f, &tref)],
            tapt: vec![Tapt {
                whole: ext(&f, &tapt),
                children: vec![dim(&f, &clef, b"clef", Some((0, 0, 64 << 16, 48 << 16)))],
            }],
        }
    );
    assert_eq!(t.hdlr, ext(&f, &hdlr(b"vide")));
    assert_eq!(m.top, RawBoxes::default());
    assert_eq!(m.moov, RawBoxes::default());
    // The raw boxes are still in `other_boxes`.
    assert_eq!(
        kinds(&t.other_boxes),
        ["meta", "udta", "uuid", "tref", "tapt"]
    );
    assert_eq!(t.fragment_other_from, t.other_boxes.len());
}

#[test]
fn fragment_levels() {
    let moof_box = frag_meta_moof();
    let f = frag_file(1, &[trex(1, 1, 10, 4, 0)], |_, _| moof_box.clone());
    let m = parse(&f);
    // In file order: the `moof`, a `udta` of the `moof`, the `traf` of track 1 (before its
    // `tfhd`, after it, under a `udta`), the `traf` of an unknown track.
    let want: [(&[u8; 4], bool); 6] = [
        (b"mf01", false),
        (b"mf02", true),
        (b"tf00", false),
        (b"tf01", false),
        (b"tf02", true),
        (b"tf03", false),
    ];
    assert_eq!(m.frag_meta.len(), want.len());
    for (x, (h, in_udta)) in m.frag_meta.iter().zip(want) {
        let whole = meta_box(true, &[hdlr(h)]);
        assert_eq!(*x, expect(&f, &whole, h, MetaForm::FullBox, in_udta));
    }
    // The file level and the `moov` level have none; the `moof` children are not in `top`.
    assert_eq!(m.top, RawBoxes::default());
    assert_eq!(m.moov, RawBoxes::default());
    // `mvex` and `mdat` come before the boundary; the `moof` children (`mfhd`, the `meta`, the
    // `udta` and the `traf` of the unknown track) after it.
    assert_eq!(m.fragment_other_from, 2);
    assert_eq!(
        kinds(&m.other_boxes),
        ["mvex", "mdat", "mfhd", "meta", "udta", "traf"]
    );
    // The `traf` of track 1 gives its children after the boundary of the track.
    let t = &m.tracks[0];
    assert_eq!(t.fragment_other_from, 0);
    assert_eq!(kinds(&t.other_boxes), ["meta", "meta", "udta"]);
}

#[test]
fn everything_in_one_file() {
    let f = kitchen();
    let m = parse(&f);
    assert_eq!(m.top.meta.len(), 2);
    assert_eq!((m.top.udta.len(), m.top.uuid.len()), (1, 1));
    assert_eq!(m.moov.meta.len(), 2);
    assert_eq!((m.moov.udta.len(), m.moov.uuid.len()), (1, 1));
    let t = &m.tracks[0];
    assert_eq!(t.raw.meta.len(), 2);
    assert_eq!(t.raw.meta[0].keys.len(), 1);
    assert_eq!(t.raw.meta[0].ilst.len(), 1);
    // `iloc` v1, method 0, an extent of length 0.
    assert_eq!(t.raw.meta[0].iloc_file_offset, Some(true));
    assert_eq!((t.raw.tref.len(), t.raw.tapt.len()), (1, 1));
    assert_eq!(t.raw.tapt[0].children.len(), 2);
    assert_eq!(m.frag_meta.len(), 6);
    // The trailing 8 bytes are a box header that claims 64.
    assert_eq!(
        m.tail,
        Some(Extent {
            offset: f.len() as u64 - 8,
            length: 8
        })
    );
}

// ---- `meta` layouts ----

fn only_meta(children: &[Vec<u8>]) -> MetaBox {
    let f = file_with_trak(&[meta_box(true, children)]);
    parse(&f).tracks[0].raw.meta[0].clone()
}

#[test]
fn meta_forms() {
    let keys = keys_box(1);
    let ilst = ilst_box(1);
    for (full, form) in [(true, MetaForm::FullBox), (false, MetaForm::Plain)] {
        let meta = meta_box(full, &[hdlr(b"mdta"), keys.clone(), ilst.clone()]);
        let f = file_with_trak(std::slice::from_ref(&meta));
        let m = parse(&f);
        assert_eq!(
            m.tracks[0].raw.meta,
            [MetaBox {
                keys: vec![ext(&f, &keys)],
                ilst: vec![ext(&f, &ilst)],
                ..expect(&f, &meta, b"mdta", form, false)
            }]
        );
    }
    // `hdlr` handlers; a short `hdlr` gives none.
    for h in [b"mdir", b"mdta", b"abcd"] {
        assert_eq!(only_meta(&[hdlr(h)]).handler, Some(FourCc(*h)));
    }
    assert_eq!(only_meta(&[bx(b"hdlr", &[0; 5])]).handler, None);
    assert_eq!(only_meta(&[]).handler, None);
    // Several `keys` and `ilst` are all listed, other children are not.
    let m = only_meta(&[keys_box(1), keys_box(2), ilst_box(1), bx(b"xtra", &[1, 2])]);
    assert_eq!((m.keys.len(), m.ilst.len()), (2, 1));
    assert_eq!(m.iloc_file_offset, Some(false));
}

#[test]
fn meta_with_an_unreadable_first_word_is_a_fact() {
    let bad_words: [&[u8]; 8] = [
        // Version 1, and flags 0x100: words too big to be a child size.
        &[1, 0, 0, 0, 0, 0, 0, 8, b'f', b'r', b'e', b'e'],
        &[0, 0, 1, 0, 0, 0, 0, 8, b'f', b'r', b'e', b'e'],
        // Flags 0x10: a child size that fits, but the rest does not tile the payload.
        &[
            0, 0, 0, 16, b'h', b'd', b'l', b'r', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        // Version 0, flags 1.
        &[0, 0, 0, 1, 0, 0, 0, 8, b'f', b'r', b'e', b'e'],
        // 1 to 7: not a child size.
        &[0, 0, 0, 3, 1, 2, 3, 4],
        &[0, 0, 0, 7, 0, 0, 0, 0],
        // `size = 1`: a largesize first child, "never seen".
        &[0, 0, 0, 1, b'f', b'r', b'e', b'e'],
        // Under 4 bytes.
        &[0, 0],
    ];
    let mut metas: Vec<Vec<u8>> = bad_words.iter().map(|w| bx(b"meta", w)).collect();
    metas.push(bx(b"meta", &[])); // an empty 8-byte `meta`
    for meta in metas {
        let f = file_with_trak(std::slice::from_ref(&meta));
        let m = parse(&f);
        assert_eq!(
            m.tracks[0].raw.meta,
            [MetaBox {
                whole: ext(&f, &meta),
                handler: None,
                keys: Vec::new(),
                ilst: Vec::new(),
                form: MetaForm::Unknown,
                iloc_file_offset: None,
                in_udta: false,
            }]
        );
    }
}

fn iloc_fact(children: &[Vec<u8>]) -> Option<bool> {
    only_meta(children).iloc_file_offset
}

#[test]
fn iloc_file_offset_cases() {
    // No `iloc`: read, nothing to find.
    assert_eq!(iloc_fact(&[hdlr(b"mdir")]), Some(false));
    // v0 has no construction method: always file offsets.
    assert_eq!(iloc_fact(&[iloc(0, &[(0, vec![(100, 10)])])]), Some(true));
    assert_eq!(iloc_fact(&[iloc(1, &[(0, vec![(100, 10)])])]), Some(true));
    // Length 0 is "to the end of the file": still a file offset.
    assert_eq!(iloc_fact(&[iloc(1, &[(0, vec![(100, 0)])])]), Some(true));
    // Method 1 (idat) and 2 (item): no file offset.
    assert_eq!(iloc_fact(&[iloc(1, &[(1, vec![(0, 10)])])]), Some(false));
    assert_eq!(iloc_fact(&[iloc(2, &[(2, vec![(0, 10)])])]), Some(false));
    assert_eq!(iloc_fact(&[iloc(2, &[(0, vec![(100, 10)])])]), Some(true));
    // An item with no extent, whatever its method.
    assert_eq!(iloc_fact(&[iloc(0, &[(0, vec![])])]), Some(false));
    assert_eq!(iloc_fact(&[iloc(1, &[(0, vec![])])]), Some(false));
    assert_eq!(iloc_fact(&[iloc(0, &[])]), Some(false));
    // A later item decides.
    assert_eq!(
        iloc_fact(&[iloc(1, &[(1, vec![(0, 10)]), (0, vec![(5, 0)])])]),
        Some(true)
    );
    // Several `iloc`: any Some(true) wins, then any None.
    let no = iloc(1, &[(1, vec![(0, 10)])]);
    let yes = iloc(0, &[(0, vec![(1, 1)])]);
    let bad = fbx(b"iloc", 3, 0, &[0x44, 0, 0, 0]);
    assert_eq!(iloc_fact(&[no.clone(), no.clone()]), Some(false));
    assert_eq!(iloc_fact(&[no.clone(), bad.clone()]), None);
    assert_eq!(iloc_fact(&[bad.clone(), yes.clone()]), Some(true));
    assert_eq!(iloc_fact(&[yes.clone(), bad.clone()]), Some(true));
}

#[test]
fn iloc_that_does_not_parse_is_none() {
    let cases: [(&str, Vec<u8>); 9] = [
        // Version 1, method 0, one extent announced and none present.
        (
            "truncated method 0 extent",
            fbx(b"iloc", 1, 0, &[0x44, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1]),
        ),
        // 65 535 items announced, none present.
        (
            "count past the payload",
            fbx(b"iloc", 0, 0, &[0x44, 0, 0xff, 0xff]),
        ),
        (
            "v2 count past the payload",
            fbx(b"iloc", 2, 0, &[0x44, 0, 0xff, 0xff, 0xff, 0xff]),
        ),
        // offset_size 3.
        ("bad offset size", fbx(b"iloc", 0, 0, &[0x34, 0, 0, 0])),
        // base_offset_size 2.
        ("bad base size", fbx(b"iloc", 0, 0, &[0x44, 0x20, 0, 0])),
        // index_size 1 (version 1).
        ("bad index size", fbx(b"iloc", 1, 0, &[0x44, 0x01, 0, 0])),
        ("version 3", fbx(b"iloc", 3, 0, &[0x44, 0, 0, 0])),
        // One item whose id and data reference are cut.
        (
            "truncated item",
            fbx(b"iloc", 0, 0, &[0x44, 0, 0, 1, 0, 1, 0]),
        ),
        // Version 1, method 1, two extents announced and one present.
        (
            "truncated extents",
            fbx(
                b"iloc",
                1,
                0,
                &[
                    0x44, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 10,
                ],
            ),
        ),
    ];
    for (what, bad) in cases {
        let f = file_with_trak(&[meta_box(true, &[hdlr(b"mdir"), bad])]);
        let m = parse(&f);
        let meta = &m.tracks[0].raw.meta[0];
        assert_eq!(meta.iloc_file_offset, None, "{what}");
        // The rest of the `meta` is still read.
        assert_eq!(meta.handler, Some(FourCc(*b"mdir")), "{what}");
        assert_eq!(meta.form, MetaForm::FullBox, "{what}");
    }
}

// ---- `tapt` ----

#[test]
fn tapt_children() {
    let (clef, prof, enof) = (
        aperture(b"clef", 100 << 16, 50 << 16),
        aperture(b"prof", 90 << 16, 45 << 16),
        aperture(b"enof", 80 << 16, 40 << 16),
    );
    let again = aperture(b"clef", 70 << 16, 35 << 16);
    let other = bx(b"abcd", &[0; 12]);
    let short = bx(b"enof", &[0; 11]);
    let flags = fbx(
        b"prof",
        1,
        0x0102,
        &cat(&[&7u32.to_be_bytes(), &9u32.to_be_bytes()]),
    );
    let tapt = tapt_box(&[
        clef.clone(),
        prof.clone(),
        enof.clone(),
        again.clone(),
        other.clone(),
        short.clone(),
        flags.clone(),
    ]);
    let empty = bx(b"tapt", &[]);
    let f = file_with_trak(&[tapt.clone(), empty.clone()]);
    let m = parse(&f);
    assert_eq!(
        m.tracks[0].raw.tapt,
        [
            Tapt {
                whole: ext(&f, &tapt),
                children: vec![
                    dim(&f, &clef, b"clef", Some((0, 0, 100 << 16, 50 << 16))),
                    dim(&f, &prof, b"prof", Some((0, 0, 90 << 16, 45 << 16))),
                    dim(&f, &enof, b"enof", Some((0, 0, 80 << 16, 40 << 16))),
                    // A repeat, in order.
                    dim(&f, &again, b"clef", Some((0, 0, 70 << 16, 35 << 16))),
                    // Any other type found there.
                    dim(&f, &other, b"abcd", Some((0, 0, 0, 0))),
                    // A payload under 12 bytes.
                    dim(&f, &short, b"enof", None),
                    dim(&f, &flags, b"prof", Some((1, 0x0102, 7, 9))),
                ],
            },
            Tapt {
                whole: ext(&f, &empty),
                children: Vec::new(),
            },
        ]
    );
    assert!(m.tracks[0].raw.tref.is_empty());
    // None.
    assert!(parse(&file_with_trak(&[])).tracks[0].raw.tapt.is_empty());
}

#[test]
fn tapt_on_an_audio_track_is_listed() {
    let tapt = tapt_box(&[aperture(b"clef", 1, 2)]);
    let v = trak(&[]);
    let mut a = Trak::video(2, &tables());
    a.handler = *b"soun";
    a.stbl[0] = stsd_audio();
    a.trak_extra.push(tapt.clone());
    let f = mp4(&moov(&[v.build(), a.build()], &[]), 100);
    let m = parse(&f);
    assert!(m.tracks[0].raw.tapt.is_empty());
    assert_eq!(m.tracks[1].raw.tapt.len(), 1);
    assert_eq!(m.tracks[1].raw.tapt[0].whole, ext(&f, &tapt));
    assert_eq!(m.tracks[1].hdlr, ext(&f, &hdlr(b"soun")));
}

// ---- `tail` ----

#[test]
fn tail_of_the_top_level_boxes() {
    let base = movie_runs();
    let n = base.len() as u64;
    // The top-level boxes tile the file.
    assert_eq!(parse(&base).tail, None);
    // Cases after `moov`: a vendor trailer, a box that runs past the end, bytes under a header.
    let cases: [(&str, Vec<u8>); 3] = [
        ("vendor trailer", b"vendor trailer".to_vec()),
        (
            "box past the end",
            vec![0, 0, 0, 0x40, b'f', b'r', b'e', b'e'],
        ),
        ("under a header", vec![1, 2, 3]),
    ];
    for (what, junk) in cases {
        let f = cat(&[&base, &junk]);
        let m = parse(&f);
        assert_eq!(
            m.tail,
            Some(Extent {
                offset: n,
                length: junk.len() as u64
            }),
            "{what}"
        );
        // The tail is not a box of the movie.
        assert_eq!(m.other_boxes, parse(&base).other_boxes, "{what}");
    }
    // A whole box after `moov` is not a tail.
    let f = cat(&[&base, &bx(b"free", &[0; 8])]);
    assert_eq!(parse(&f).tail, None);
    // A box that runs past the end before `moov` is still `Truncated`.
    let f = cat(&[&ftyp(), &[0, 0, 1, 0, b'm', b'd', b'a', b't', 1, 2, 3]]);
    let (d, c) = (Limits::default(), AtomicBool::new(false));
    assert_eq!(parse_movie(&f, &d, &c).err(), Some(Error::Truncated));
    assert_eq!(
        read_movie(Cursor::new(&f[..]), &d, &c).err(),
        Some(Error::Truncated)
    );
}

// ---- `read_movie` equals `parse_movie` ----

#[test]
fn read_equals_parse_everywhere() {
    for (name, f) in all_movie_files() {
        let m = parse(&f);
        assert_eq!(m.tail, None, "{name}");
        assert!(m.fragment_other_from <= m.other_boxes.len(), "{name}");
    }
    let f = kitchen();
    let m = parse(&f);
    assert!(m.stats.alloc > 0);
    // A top-level `meta` and `udta` are copied by `read_movie`, so the same is found, in the same
    // order, whatever comes first.
    let a = meta_box(true, &[hdlr(b"aaaa")]);
    let b = bx(b"udta", &meta_box(false, &[hdlr(b"bbbb")]));
    let c = meta_box(true, &[hdlr(b"cccc")]);
    let mv = moov(&[trak(&[]).build()], &[]);
    let f = cat(&[&ftyp(), &a, &b, &mv, &c, &[0, 0, 0, 9]]);
    let m = parse(&f);
    let handlers: Vec<_> = m.top.meta.iter().map(|x| x.handler.unwrap().0).collect();
    assert_eq!(handlers, [*b"aaaa", *b"bbbb", *b"cccc"]);
    assert!(m.tail.is_some());
}

// ---- limits and cancel ----

#[test]
fn top_level_meta_is_capped_by_max_meta_bytes_in_read_movie() {
    let (d, c) = (Limits::default(), AtomicBool::new(false));
    let meta = meta_box(true, &[hdlr(b"top1")]);
    let udta = bx(b"udta", &meta_box(true, &[hdlr(b"top2")]));
    for (what, top) in [("meta", meta.clone()), ("udta", udta)] {
        let f = cat(&[&ftyp(), &top, &moov(&[trak(&[]).build()], &[])]);
        let n = top.len();
        let fits = Limits {
            max_meta_bytes: n,
            ..d
        };
        let small = Limits {
            max_meta_bytes: n - 1,
            ..d
        };
        assert_eq!(
            parse_movie(&f, &fits, &c).unwrap(),
            read_movie(Cursor::new(&f[..]), &fits, &c).unwrap(),
            "{what}"
        );
        // `parse_movie` slices the caller's bytes: no copy, no cap.
        assert!(parse_movie(&f, &small, &c).is_ok(), "{what}");
        assert_eq!(
            read_movie(Cursor::new(&f[..]), &small, &c).err(),
            Some(Error::LimitExceeded(Limit::MetaBytes)),
            "{what}"
        );
    }
    // A `meta` inside `moov` is in the `moov` copy, under `max_moov_bytes`, not `max_meta_bytes`.
    let inside = mp4(
        &moov(
            &[trak(&[meta_box(true, &[hdlr(b"tk01")])]).build()],
            &[meta],
        ),
        100,
    );
    let tiny = Limits {
        max_meta_bytes: 8,
        ..d
    };
    assert!(read_movie(Cursor::new(&inside[..]), &tiny, &c).is_ok());
}

#[test]
fn limits_at_the_exact_bound() {
    let f = kitchen();
    let c = AtomicBool::new(false);
    let d = Limits::default();
    let m = parse(&f);
    let both = |l: &Limits| {
        (
            parse_movie(&f, l, &c).err(),
            read_movie(Cursor::new(&f[..]), l, &c).err(),
        )
    };
    let boxes = Limits {
        max_boxes: m.stats.boxes,
        ..d
    };
    assert_eq!(both(&boxes), (None, None));
    let boxes = Limits {
        max_boxes: m.stats.boxes - 1,
        ..d
    };
    let over = Some(Error::LimitExceeded(Limit::Boxes));
    assert_eq!(both(&boxes), (over.clone(), over));
    let depth = Limits {
        max_depth: m.stats.max_depth,
        ..d
    };
    assert_eq!(both(&depth), (None, None));
    let depth = Limits {
        max_depth: m.stats.max_depth - 1,
        ..d
    };
    let over = Some(Error::LimitExceeded(Limit::Depth));
    assert_eq!(both(&depth), (over.clone(), over));

    // The raw boxes are charged to `max_alloc`: the fewest bytes that parse, with and without them.
    let need = |f: &[u8]| {
        (0..1usize << 16).find(|&a| {
            let l = Limits { max_alloc: a, ..d };
            match parse_movie(f, &l, &c) {
                Ok(_) => true,
                Err(e) => {
                    assert_eq!(e, Error::LimitExceeded(Limit::Alloc), "max_alloc {a}");
                    false
                }
            }
        })
    };
    let rich = file_with_trak(&[
        bx(b"udta", &meta_box(true, &[hdlr(b"tk02")])),
        meta_box(true, &[hdlr(b"tk01"), keys_box(1), ilst_box(1)]),
        bx(b"uuid", &[1; 20]),
        bx(b"tref", &[0; 8]),
        tapt_box(&[aperture(b"clef", 1, 2)]),
    ]);
    let plain = file_with_trak(&[]);
    let (rich_need, plain_need) = (need(&rich).unwrap(), need(&plain).unwrap());
    assert!(rich_need > plain_need);
    assert!(parse(&rich).stats.alloc > parse(&plain).stats.alloc);
    assert!(rich_need >= parse(&rich).stats.alloc);
    // The kitchen needs more than either, and fails with nothing else below it.
    assert!(need(&f).unwrap() > rich_need);

    // `max_depth` reaches the children of a `meta` (`meta` child = depth of `meta` + 1) and of a
    // `tapt`: under a `trak`, the children of the `trak` are at depth 2, those of its `meta` at 3.
    let payload = cat(&[&[0; 4], &hdlr(b"mdir")]);
    let shallow = Limits { max_depth: 2, ..d };
    assert_eq!(
        isobmff::__fuzz::meta(&payload, &shallow),
        Err(Error::LimitExceeded(Limit::Depth))
    );
    assert_eq!(
        isobmff::__fuzz::meta(&payload, &Limits { max_depth: 3, ..d }),
        Ok(())
    );
    // `max_boxes` counts the children of a `meta`: the `trak`'s `meta` and its `hdlr`.
    assert_eq!(
        isobmff::__fuzz::meta(&payload, &Limits { max_boxes: 2, ..d }),
        Ok(())
    );
    assert_eq!(
        isobmff::__fuzz::meta(&payload, &Limits { max_boxes: 1, ..d }),
        Err(Error::LimitExceeded(Limit::Boxes))
    );
    // The `keys` list is charged.
    let with_keys = cat(&[&[0; 4], &keys_box(1)]);
    assert_eq!(isobmff::__fuzz::meta(&with_keys, &d), Ok(()));
    assert_eq!(
        isobmff::__fuzz::meta(&with_keys, &Limits { max_alloc: 0, ..d }),
        Err(Error::LimitExceeded(Limit::Alloc))
    );
}

#[test]
fn cancel_set_before_the_call() {
    let f = kitchen();
    let stop = AtomicBool::new(true);
    let d = Limits::default();
    assert_eq!(parse_movie(&f, &d, &stop).err(), Some(Error::Cancelled));
    assert_eq!(
        read_movie(Cursor::new(&f[..]), &d, &stop).err(),
        Some(Error::Cancelled)
    );
}

// ---- the fuzz seeds ----

#[test]
fn meta_seeds_are_what_they_say() {
    let read = |name: &str| {
        let path = format!(
            "{}/tests/fuzz/payload-seeds/movie_meta/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(path).unwrap()
    };
    let d = Limits::default();
    for (name, form, handler, keys, ilst, iloc) in [
        (
            "meta-full",
            MetaForm::FullBox,
            Some(*b"mdir"),
            1,
            1,
            Some(true),
        ),
        (
            "meta-plain",
            MetaForm::Plain,
            Some(*b"mdta"),
            1,
            1,
            Some(false),
        ),
        (
            "iloc-v1",
            MetaForm::FullBox,
            Some(*b"mdir"),
            0,
            0,
            Some(true),
        ),
        ("iloc-v2", MetaForm::FullBox, None, 0, 0, Some(false)),
    ] {
        let seed = read(name);
        assert_eq!(isobmff::__fuzz::meta(&seed, &d), Ok(()), "{name}");
        let f = file_with_trak(&[bx(b"meta", &seed)]);
        let m = parse(&f);
        let meta = &m.tracks[0].raw.meta[0];
        assert_eq!(meta.form, form, "{name}");
        assert_eq!(meta.handler.map(|h| h.0), handler, "{name}");
        assert_eq!((meta.keys.len(), meta.ilst.len()), (keys, ilst), "{name}");
        assert_eq!(meta.iloc_file_offset, iloc, "{name}");
    }
}
