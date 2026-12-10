//! `Movie::facts` and `children`: the facts an allow-list reads, a phone-like file checked field
//! by field, and `children` against a byte-level walk. The files are built here from bytes;
//! nothing comes from the corpus.

mod common;

use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use common::*;
use isobmff::{
    BoxFacts, Btrt, ChildCounts, Clli, Colr, Error, Extent, FourCc, Limit, Limits, Mdcv, MetaForm,
    Movie, RawBox, children, parse_movie, read_movie,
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

fn kind(k: &[u8; 4]) -> FourCc {
    FourCc(*k)
}

fn ftyp() -> Vec<u8> {
    bx(b"ftyp", b"isom\0\0\0\0isom")
}

/// The extent of the first `whole` box in `f`.
fn ext(f: &[u8], whole: &[u8]) -> Extent {
    Extent {
        offset: find(f, whole),
        length: whole.len() as u64,
    }
}

fn tables() -> [Vec<u8>; 4] {
    [stts(&[]), stsc(&[]), stsz(&[]), stco(&[])]
}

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

/// An `iloc` with 4-byte offsets and lengths and no base offset: items are (construction
/// method, extents as (offset, length)); the method is written for versions 1 and 2 only.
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
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&(extents.len() as u16).to_be_bytes());
        for (offset, length) in extents {
            b.extend_from_slice(&offset.to_be_bytes());
            b.extend_from_slice(&length.to_be_bytes());
        }
    }
    fbx(b"iloc", version, 0, &b)
}

fn mdcv_box() -> Vec<u8> {
    let mut b = Vec::new();
    for v in [13250u16, 34500, 7500, 3000, 34000, 16000, 15635, 16450] {
        b.extend_from_slice(&v.to_be_bytes());
    }
    b.extend_from_slice(&10_000_000u32.to_be_bytes());
    b.extend_from_slice(&1u32.to_be_bytes());
    bx(b"mdcv", &b)
}

fn clli_box() -> Vec<u8> {
    bx(
        b"clli",
        &cat(&[&1000u16.to_be_bytes(), &400u16.to_be_bytes()]),
    )
}

fn btrt_box() -> Vec<u8> {
    bx(
        b"btrt",
        &cat(&[
            &0u32.to_be_bytes(),
            &20_000_000u32.to_be_bytes(),
            &15_000_000u32.to_be_bytes(),
        ]),
    )
}

fn dvvc_box() -> Vec<u8> {
    bx(b"dvvC", &cat(&[&[1, 0, 0x10, 0x01], &[0; 20]]))
}

/// The children of a video entry at `[start, end)` of `f`, by reading the sizes.
fn walk(f: &[u8], start: u64, end: u64) -> Vec<(FourCc, Extent)> {
    let (mut pos, end) = (start as usize, end as usize);
    let mut v = Vec::new();
    while end - pos >= 8 {
        let size = u32::from_be_bytes(f[pos..pos + 4].try_into().unwrap()) as usize;
        let k = FourCc(f[pos + 4..pos + 8].try_into().unwrap());
        v.push((
            k,
            Extent {
                offset: pos as u64,
                length: size as u64,
            },
        ));
        pos += size;
    }
    v
}

fn total(n: &ChildCounts) -> u32 {
    [
        n.hvcc,
        n.avcc,
        n.av1c,
        n.vvcc,
        n.dvcc,
        n.dvvc,
        n.colr_nclx,
        n.colr_nclc,
        n.colr_icc,
        n.colr_other,
        n.pasp,
        n.clap,
        n.mdcv,
        n.clli,
        n.amve,
        n.btrt,
        n.fiel,
        n.lhvc,
        n.vexu,
        n.gama,
        n.other,
    ]
    .iter()
    .sum()
}

fn all_children<R: std::io::Read + std::io::Seek>(
    r: R,
    within: Extent,
) -> Result<Vec<(FourCc, Extent)>, Error> {
    children(r, within, &Limits::default(), &AtomicBool::new(false))
}

// ---- the phone-like file ----

#[test]
fn phone_like_file_in_one_place() {
    let hlg = colr_nclx(9, 18, 9, false);
    let (mdcv, clli, btrt, dvvc) = (mdcv_box(), clli_box(), btrt_box(), dvvc_box());
    let mut video = Trak::video(1, &tables());
    video.stbl[0] = stsd_visual(
        b"hvc1",
        64,
        48,
        &cat(&[&hvcc(), &hlg, &mdcv, &clli, &btrt, &dvvc]),
    );
    let audio = |id: u32| {
        let mut a = Trak::video(id, &tables());
        a.handler = *b"soun";
        a.stbl[0] = stsd_audio();
        a.timescale = 48000;
        a.build()
    };
    let mdta = meta_box(false, &[hdlr(b"mdta"), keys_box(1), ilst_box(1)]);
    let udta = bx(b"udta", &cat(&[&bx(b"\xa9xyz", &[0; 8]), &[0; 4]]));
    let uuid = bx(b"uuid", &[9; 20]);
    let mv = moov(
        &[video.build(), audio(2), audio(3)],
        &[mdta.clone(), udta.clone()],
    );
    let f = cat(&[&mp4(&mv, 100), &uuid]);
    let m = parse(&f);

    // The tracks.
    let handlers: Vec<_> = m.tracks.iter().map(|t| t.handler.0).collect();
    assert_eq!(handlers, [*b"vide", *b"soun", *b"soun"]);
    // The video entry.
    let v = m.tracks[0].entries[0].video.unwrap();
    assert_eq!(
        v.colr,
        Some(Colr::Nclx {
            primaries: 9,
            transfer: 18,
            matrix: 9,
            full_range: false
        })
    );
    assert_eq!(
        v.mdcv,
        Some(Mdcv {
            primaries: [(13250, 34500), (7500, 3000), (34000, 16000)],
            white: (15635, 16450),
            max_luminance: 10_000_000,
            min_luminance: 1,
        })
    );
    assert_eq!(
        v.clli,
        Some(Clli {
            max_cll: 1000,
            max_fall: 400
        })
    );
    assert_eq!(
        v.btrt,
        Some(Btrt {
            buffer_size: 0,
            max_bitrate: 20_000_000,
            avg_bitrate: 15_000_000
        })
    );
    let whole = ext(&f, &dvvc);
    assert_eq!(
        v.dvvc,
        Some(RawBox {
            kind: kind(b"dvvC"),
            whole,
            payload: Extent {
                offset: whole.offset + 8,
                length: 24
            }
        })
    );
    assert_eq!(
        (v.counts.hvcc, v.counts.colr_nclx, v.counts.dvvc),
        (1, 1, 1)
    );
    assert_eq!((v.counts.other, v.counts.colr_icc, v.invalid), (0, 0, None));
    assert_eq!(m.tracks[0].entries[0].config_count(), 1);
    // The raw boxes.
    assert_eq!(m.top.uuid, [ext(&f, &uuid)]);
    assert_eq!(m.moov.udta, [ext(&f, &udta)]);
    assert_eq!(m.moov.meta.len(), 1);
    let meta = &m.moov.meta[0];
    assert_eq!(meta.whole, ext(&f, &mdta));
    assert_eq!(meta.form, MetaForm::Plain);
    assert_eq!(meta.handler, Some(kind(b"mdta")));
    assert_eq!(meta.keys, [ext(&f, &keys_box(1))]);
    assert_eq!(meta.ilst, [ext(&f, &ilst_box(1))]);
    assert_eq!(meta.iloc_file_offset, Some(false));
    assert!(!meta.in_udta);
    assert_eq!(m.tail, None);
    // The facts: what a copier writes raw, with the rebuilt types it passes.
    let rebuilt = vec![
        kind(b"mdat"),
        kind(b"free"),
        kind(b"skip"),
        kind(b"wide"),
        kind(b"pnot"),
        kind(b"mvex"),
    ];
    let raw = (uuid.len() + udta.len() + mdta.len()) as u64;
    let entries = 2 * 36;
    let hdlrs = 3 * hdlr(b"vide").len() as u64;
    let facts = m.facts(&rebuilt).unwrap();
    assert_eq!(
        facts,
        BoxFacts {
            video_tracks: 1,
            emsg: 0,
            prft: 0,
            meta_file_offset: Some(false),
            tail: None,
            raw_bytes: raw + entries + hdlrs,
        }
    );
    // `stsd` and `hdlr` rebuilt: only the boxes the crate never parses are left.
    let mut more = rebuilt.clone();
    more.extend([kind(b"stsd"), kind(b"hdlr")]);
    assert_eq!(m.facts(&more).unwrap().raw_bytes, raw);
    // Nothing rebuilt: the `mdat` counts too.
    let mdat = bx(b"mdat", &[0; 100]).len() as u64;
    assert_eq!(
        m.facts(&[]).unwrap().raw_bytes,
        raw + entries + hdlrs + mdat
    );
    // A type in `rebuilt` leaves its boxes out.
    let mut skip = more.clone();
    skip.extend([kind(b"uuid"), kind(b"udta"), kind(b"meta")]);
    assert_eq!(m.facts(&skip).unwrap().raw_bytes, 0);
}

// ---- `children` against a byte walk ----

#[test]
fn children_of_a_video_entry_match_a_byte_walk_and_the_counts() {
    let kids = [
        hvcc(),
        colr_icc(b"fake-icc"),
        colr_nclx(1, 1, 1, true),
        unknown(b"zzzz"),
        pasp(1, 1),
        pasp(2, 1),
    ];
    let mut t = Trak::video(1, &tables());
    // The QuickTime terminator after the children.
    t.stbl[0] = stsd_visual(b"hvc1", 64, 48, &cat(&[&kids.concat(), &[0; 4]]));
    let f = mp4(&moov(&[t.build()], &[]), 100);
    let m = parse(&f);
    let e = &m.tracks[0].entries[0];
    let within = e.range;
    let want = walk(&f, within.offset + 8 + 78, within.offset + within.length);
    assert_eq!(want.len(), kids.len());
    let got = all_children(Cursor::new(&f[..]), within).unwrap();
    assert_eq!(got, want);
    let order: Vec<_> = got.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(order, ["hvcC", "colr", "colr", "zzzz", "pasp", "pasp"]);
    // Each extent holds the bytes of the child it names, the duplicate `pasp` included.
    for ((_, x), k) in got.iter().zip(&kids) {
        let at = x.offset as usize;
        assert_eq!(&f[at..at + x.length as usize], &k[..]);
    }
    // The counts agree: every child is in exactly one bucket.
    let n = e.video.unwrap().counts;
    assert_eq!(total(&n), got.len() as u32);
    assert_eq!((n.hvcc, n.colr_icc, n.colr_nclx, n.pasp), (1, 1, 1, 2));
    assert_eq!((n.other, n.first_other), (1, Some(kind(b"zzzz"))));
    let colr = got.iter().filter(|(k, _)| *k == kind(b"colr")).count() as u32;
    assert_eq!(colr, n.colr_nclx + n.colr_nclc + n.colr_icc + n.colr_other);
}

// ---- `children` on containers ----

#[test]
fn children_of_udta_and_both_forms_of_meta() {
    let name = bx(b"\xa9nam", &[1, 2, 3]);
    let cmt = bx(b"\xa9cmt", &[]);
    let udta = bx(b"udta", &cat(&[&name, &cmt, &[0; 4]]));
    let kids = [hdlr(b"mdir"), keys_box(1), ilst_box(1)];
    let full = meta_box(true, &kids);
    let plain = meta_box(false, &kids);
    // `Unknown` forms: a non-zero flags word, no payload, a size past the payload, children that
    // do not tile the payload.
    let flags = bx(b"meta", &[0, 0, 0, 1]);
    let empty = bx(b"meta", &[]);
    let past = bx(b"meta", &cat(&[&20u32.to_be_bytes(), &[0; 4]]));
    let loose = bx(b"meta", &cat(&[&8u32.to_be_bytes(), b"abcd", &[0; 4]]));
    let extras = [
        udta.clone(),
        full.clone(),
        flags.clone(),
        empty.clone(),
        past.clone(),
        loose.clone(),
    ];
    let f = mp4(&moov(&[Trak::video(1, &tables()).build()], &extras), 100);
    // The plain form is a top-level box after `moov`.
    let f = cat(&[&f, &plain]);
    let m = parse(&f);
    let c = |whole: &[u8]| all_children(Cursor::new(&f[..]), ext(&f, whole)).unwrap();

    // The terminator after the children ends the walk without an error.
    let got = c(&udta);
    assert_eq!(
        got,
        [
            (kind(b"\xa9nam"), ext(&f, &name)),
            (kind(b"\xa9cmt"), ext(&f, &cmt))
        ]
    );
    // The children after the FullBox word, and from the payload for the plain form.
    for (what, whole, head) in [("full", &full, 12), ("plain", &plain, 8)] {
        let at = ext(&f, whole);
        let want = walk(&f, at.offset + head, at.offset + at.length);
        let names: Vec<_> = want.iter().map(|(k, _)| k.to_string()).collect();
        assert_eq!(names, ["hdlr", "keys", "ilst"], "{what}");
        assert_eq!(c(whole), want, "{what}");
    }
    // The scan agrees on which forms are readable.
    assert_eq!(m.moov.meta[0].form, MetaForm::FullBox);
    assert_eq!(m.top.meta[0].form, MetaForm::Plain);
    for (what, whole) in [
        ("flags", &flags),
        ("empty", &empty),
        ("past", &past),
        ("loose", &loose),
    ] {
        assert!(c(whole).is_empty(), "{what}");
    }
    let forms: Vec<_> = m.moov.meta.iter().map(|x| x.form).collect();
    assert_eq!(
        forms,
        [
            MetaForm::FullBox,
            MetaForm::Unknown,
            MetaForm::Unknown,
            MetaForm::Unknown,
            MetaForm::Unknown
        ]
    );
}

#[test]
fn children_outside_the_file_and_short_entries() {
    let f = mp4(&moov(&[Trak::video(1, &tables()).build()], &[]), 100);
    let n = f.len() as u64;
    for within in [
        Extent {
            offset: n - 4,
            length: 100,
        },
        Extent {
            offset: n,
            length: 8,
        },
        Extent {
            offset: u64::MAX,
            length: 2,
        },
    ] {
        assert_eq!(
            all_children(Cursor::new(&f[..]), within),
            Err(Error::Truncated)
        );
    }
    // A visual entry shorter than its 78 fixed bytes.
    let short = bx(b"hvc1", &[0; 10]);
    let within = Extent {
        offset: 0,
        length: short.len() as u64,
    };
    assert_eq!(
        all_children(Cursor::new(&short[..]), within),
        Err(Error::Malformed("stsd"))
    );
    // A child that runs past its parent.
    let bad = bx(b"udta", &bx(b"free", &[0; 8])[..12]);
    let within = Extent {
        offset: 0,
        length: bad.len() as u64,
    };
    assert!(matches!(
        all_children(Cursor::new(&bad[..]), within),
        Err(Error::Malformed("box size"))
    ));
}

// ---- `facts` ----

fn with_meta_in_trak(m: Vec<u8>) -> Vec<u8> {
    let mut t = Trak::video(1, &tables());
    t.trak_extra.push(m);
    mp4(&moov(&[t.build()], &[]), 100)
}

#[test]
fn meta_file_offset_over_every_scanned_meta() {
    let fact = |f: &[u8]| parse(f).facts(&[]).unwrap().meta_file_offset;
    let v0 = meta_box(true, &[iloc(0, &[(0, vec![(0, 4)])])]);
    let v1_method1 = meta_box(true, &[iloc(1, &[(1, vec![(0, 4)])])]);
    let no_extents = meta_box(true, &[iloc(1, &[(0, vec![])])]);
    let bad_count = meta_box(true, &[fbx(b"iloc", 0, 0, &[0x44, 0, 0, 200])]);
    let unknown = bx(b"meta", &[0, 0, 0, 1]);
    assert_eq!(
        fact(&mp4(&moov(&[Trak::video(1, &tables()).build()], &[]), 8)),
        Some(false)
    );
    assert_eq!(fact(&with_meta_in_trak(v0.clone())), Some(true));
    assert_eq!(fact(&with_meta_in_trak(v1_method1.clone())), Some(false));
    assert_eq!(fact(&with_meta_in_trak(no_extents)), Some(false));
    assert_eq!(fact(&with_meta_in_trak(bad_count.clone())), None);
    assert_eq!(fact(&with_meta_in_trak(unknown.clone())), None);
    // Some(true) wins over None, None over Some(false), whatever the level.
    let at = |top: &[u8], moov_meta: &[u8], trak: &[u8]| {
        let mut t = Trak::video(1, &tables());
        t.trak_extra.push(trak.to_vec());
        let mv = moov(&[t.build()], &[moov_meta.to_vec()]);
        cat(&[&mp4(&mv, 8), top])
    };
    assert_eq!(
        fact(&at(&v1_method1, &v1_method1, &v1_method1)),
        Some(false)
    );
    assert_eq!(fact(&at(&v1_method1, &bad_count, &v1_method1)), None);
    assert_eq!(fact(&at(&v0, &bad_count, &v1_method1)), Some(true));
    assert_eq!(fact(&at(&v1_method1, &unknown, &v0)), Some(true));
    assert_eq!(fact(&at(&v1_method1, &v1_method1, &unknown)), None);
    // A `meta` of a `moof` counts.
    let frag = |m: Vec<u8>| {
        frag_file(1, &[trex(1, 1, 10, 4, 0)], move |_, _| {
            moof(std::slice::from_ref(&m))
        })
    };
    assert_eq!(fact(&frag(v0)), Some(true));
    assert_eq!(fact(&frag(v1_method1)), Some(false));
    assert_eq!(fact(&frag(bad_count)), None);
}

#[test]
fn counts_and_raw_bytes_of_a_fragmented_file() {
    let emsg_before = bx(b"emsg", &[0; 12]);
    let prft = fbx(b"prft", 0, 0, &[0; 20]);
    let prft_before = fbx(b"prft", 0, 0, &[1; 20]);
    let emsg_after = bx(b"emsg", &[0; 5]);
    let uuid = bx(b"uuid", &[7; 20]);
    let mvex = bx(b"mvex", &trex(1, 1, 10, 4, 0));
    let mv = moov(
        &[Trak::video(1, &tables()).build()],
        std::slice::from_ref(&mvex),
    );
    let mdat = bx(b"mdat", &[0; 16]);
    let f = cat(&[
        &ftyp(),
        &emsg_before,
        &prft_before,
        &mv,
        &prft,
        &moof(&[traf(&[tfhd(1, 0x2_0000, &[]), uuid.clone()])]),
        &emsg_after,
        &mdat,
    ]);
    let m = parse(&f);
    let t = &m.tracks[0];
    // The `traf` `uuid` is after the boundary and is not in `raw_bytes`.
    assert_eq!(t.other_boxes, [(kind(b"uuid"), ext(&f, &uuid))]);
    assert_eq!(t.fragment_other_from, 0);
    let facts = m.facts(&[]).unwrap();
    assert_eq!((facts.video_tracks, facts.emsg, facts.prft), (1, 2, 2));
    assert_eq!(facts.tail, None);
    let top = [&emsg_before, &prft_before, &prft, &emsg_after, &mvex, &mdat];
    let sum = top.iter().map(|b| b.len()).sum::<usize>() + hdlr(b"vide").len();
    assert_eq!(facts.raw_bytes, sum as u64);
    let rebuilt = [kind(b"mdat"), kind(b"mvex")];
    let facts = m.facts(&rebuilt).unwrap();
    let sum =
        emsg_before.len() + prft_before.len() + prft.len() + emsg_after.len() + hdlr(b"vide").len();
    assert_eq!(facts.raw_bytes, sum as u64);
    // A damaged tail is repeated in the facts.
    let g = cat(&[&f, b"vendor trailer"]);
    let n = f.len() as u64;
    assert_eq!(
        parse(&g).facts(&rebuilt).unwrap().tail,
        Some(Extent {
            offset: n,
            length: 14
        })
    );
    // Two video tracks and an audio track.
    let mut a = Trak::video(3, &tables());
    a.handler = *b"soun";
    let mv = moov(
        &[
            Trak::video(1, &tables()).build(),
            Trak::video(2, &tables()).build(),
            a.build(),
        ],
        &[],
    );
    assert_eq!(parse(&mp4(&mv, 8)).facts(&[]).unwrap().video_tracks, 2);
}

// ---- limits and cancel ----

#[test]
fn children_limits_at_the_exact_bound_and_cancel() {
    let udta = bx(
        b"udta",
        &cat(&[&bx(b"\xa9nam", &[1, 2, 3]), &bx(b"\xa9cmt", &[]), &[0; 4]]),
    );
    let f = mp4(
        &moov(
            &[Trak::video(1, &tables()).build()],
            std::slice::from_ref(&udta),
        ),
        8,
    );
    let within = ext(&f, &udta);
    let (d, c) = (Limits::default(), AtomicBool::new(false));
    let run = |l: &Limits, c: &AtomicBool| children(Cursor::new(&f[..]), within, l, c);
    assert_eq!(run(&d, &c).unwrap().len(), 2);
    let boxes = |n| Limits { max_boxes: n, ..d };
    assert!(run(&boxes(2), &c).is_ok());
    assert_eq!(run(&boxes(1), &c), Err(Error::LimitExceeded(Limit::Boxes)));
    // The result is charged with the doubling pattern: room for 4 entries at once.
    let bytes = 4 * size_of::<(FourCc, Extent)>();
    let alloc = |n| Limits { max_alloc: n, ..d };
    assert!(run(&alloc(bytes), &c).is_ok());
    assert_eq!(
        run(&alloc(bytes - 1), &c),
        Err(Error::LimitExceeded(Limit::Alloc))
    );
    // Cancel set before the call.
    let stop = AtomicBool::new(true);
    assert_eq!(run(&d, &stop), Err(Error::Cancelled));
}
