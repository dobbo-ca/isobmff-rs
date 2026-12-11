//! The fragmented MP4 writer (`MovieWriter`): golden bytes, round trips through `parse_movie` and
//! `read_movie`, durations and versions, errors, limits, cancel and a property test.

mod common;

use std::io::{self, Cursor, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use isobmff::{
    Av1Track, Btrt, ChildCounts, Clap, Colr, Edit, Error, Limit, Limits, Movie, MovieSpec,
    MovieWriter, Nclx, Sample, TrackHeader, WriteSample, parse_movie, read_movie, video_flags,
};

const KEY: u32 = 0x0240_0000;
const INTER: u32 = 0x0141_0000;
const LEAF: u32 = 0x0181_0000;
const AV1C: [u8; 6] = [0x81, 0x0c, 0x4c, 0x00, 0x0a, 0x00];
const NCLX: Nclx = Nclx {
    primaries: 1,
    transfer: 13,
    matrix: 6,
    full_range: false,
};

fn words(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_be_bytes(b[i..i + 8].try_into().unwrap())
}

/// Source headers: `mvhd`, `tkhd` (track 1, flags 3), `mdhd` payloads and a `vide` `hdlr`.
struct Src {
    mvhd: Vec<u8>,
    tkhd: Vec<u8>,
    mdhd: Vec<u8>,
    hdlr: Vec<u8>,
}

fn src(mvhd_ts: u32, ts: u32) -> Src {
    Src {
        mvhd: mvhd(mvhd_ts, 0)[8..].to_vec(),
        tkhd: tkhd(1, 64, 48, IDENTITY)[8..].to_vec(),
        mdhd: mdhd(ts, 0)[8..].to_vec(),
        hdlr: hdlr(b"vide"),
    }
}

fn spec<'a>(s: &'a Src, edits: &'a [Edit], start: u64) -> MovieSpec<'a> {
    MovieSpec {
        mvhd: &s.mvhd,
        video: Av1Track {
            header: TrackHeader {
                tkhd: &s.tkhd,
                mdhd: &s.mdhd,
                hdlr: &s.hdlr,
                edits,
                start,
            },
            width: 64 << 16,
            height: 48 << 16,
            entry_width: 64,
            entry_height: 48,
            av1c: &AV1C,
            colr: NCLX,
            pasp: None,
            mdcv: None,
            clli: None,
            amve: None,
            clap: None,
        },
    }
}

fn ws(duration: u32, flags: u32) -> WriteSample {
    WriteSample {
        duration,
        cto: 0,
        flags,
    }
}

fn edit(segment_duration: u64, media_time: i64) -> Edit {
    Edit {
        segment_duration,
        media_time,
        rate_integer: 1,
        rate_fraction: 0,
    }
}

/// A sample of track 1 (duration, flags, bytes), or a cut.
enum Op {
    S(u32, u32, Vec<u8>),
    Cut,
}
use Op::{Cut, S};

fn run<W: Write>(w: &mut MovieWriter<'_, W>, ops: &[Op]) -> Result<(), Error> {
    for op in ops {
        match op {
            S(d, f, data) => w.push(1, ws(*d, *f), data)?,
            Cut => w.cut()?,
        }
    }
    Ok(())
}

/// The head and the body.
fn write(sp: &MovieSpec<'_>, ops: &[Op], limits: &Limits) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), sp, limits, &c)?;
    run(&mut w, ops)?;
    w.finish()
}

fn file(sp: &MovieSpec<'_>, ops: &[Op]) -> (Vec<u8>, usize) {
    let (head, body) = write(sp, ops, &Limits::default()).unwrap();
    (cat(&[&head, &body]), head.len())
}

fn parse(f: &[u8]) -> Movie {
    parse_movie(f, &Limits::default(), &AtomicBool::new(false)).unwrap()
}

fn samples(m: &Movie, f: &[u8]) -> Vec<Sample> {
    let c = AtomicBool::new(false);
    m.tracks[0]
        .samples(Cursor::new(f), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect()
}

/// The top-level boxes: type, offset, size.
fn top(f: &[u8]) -> Vec<([u8; 4], usize, usize)> {
    let mut v = Vec::new();
    let mut at = 0;
    while at < f.len() {
        let size = u32_at(f, at) as usize;
        v.push((f[at + 4..at + 8].try_into().unwrap(), at, size));
        at += size;
    }
    assert_eq!(at, f.len());
    v
}

struct Sidx {
    version: u8,
    id: u32,
    timescale: u32,
    ept: u64,
    first_offset: u64,
    /// (word 1, subsegment_duration, word 3) per reference.
    refs: Vec<(u32, u32, u32)>,
}

/// A `sidx` box, every field.
fn sidx(b: &[u8]) -> Sidx {
    assert_eq!(&b[4..8], b"sidx");
    assert_eq!(u32_at(b, 0) as usize, b.len());
    let version = b[8];
    assert_eq!(&b[9..12], &[0, 0, 0]);
    let (ept, first_offset, at) = if version == 1 {
        (u64_at(b, 20), u64_at(b, 28), 36)
    } else {
        (u64::from(u32_at(b, 20)), u64::from(u32_at(b, 24)), 28)
    };
    assert_eq!(&b[at..at + 2], &[0, 0]);
    let n = usize::from(u16::from_be_bytes([b[at + 2], b[at + 3]]));
    assert_eq!(b.len(), at + 4 + 12 * n);
    let refs = (0..n)
        .map(|k| {
            let r = at + 4 + 12 * k;
            (u32_at(b, r), u32_at(b, r + 4), u32_at(b, r + 8))
        })
        .collect();
    Sidx {
        version,
        id: u32_at(b, 12),
        timescale: u32_at(b, 16),
        ept,
        first_offset,
        refs,
    }
}

/// The `sidx` of a written file whose head is `head_len` bytes.
fn sidx_of(m: &Movie, f: &[u8], head_len: usize) -> Sidx {
    let (_, e) = m.other_boxes.iter().find(|(k, _)| k.0 == *b"sidx").unwrap();
    assert_eq!((e.offset + e.length) as usize, head_len);
    sidx(&f[e.offset as usize..head_len])
}

#[test]
fn golden_bytes() {
    let s = src(1000, 600);
    let pasp_box = pasp(1, 1);
    let mut sp = spec(&s, &[], 0);
    sp.video.pasp = Some(&pasp_box);
    let ops = [
        S(20, KEY, vec![1]),
        S(20, INTER, vec![2]),
        Cut,
        S(20, KEY, vec![3]),
        S(20, LEAF, vec![4]),
    ];
    let (head, body) = write(&sp, &ops, &Limits::default()).unwrap();

    // mdhd = 80 ticks at 600; tkhd = mvhd = mehd = ceil(80 * 1000 / 600) = 134 at 1000.
    let entry = bx(
        b"av01",
        &cat(&[
            &[0; 6],
            &[0, 1],
            &[0; 16],
            &[0, 64, 0, 48],
            &words(&[0x0048_0000, 0x0048_0000, 0]),
            &[0, 1],
            &[10],
            b"AOM Coding",
            &[0; 21],
            &[0, 0x18, 0xff, 0xff],
            &bx(b"av1C", &AV1C),
            &colr_nclx(1, 13, 6, false),
            &pasp_box,
            // Largest 1 byte; 4 bytes within one second: 32 bit/s; ceil(8 * 4 * 600 / 80) = 240.
            &bx(b"btrt", &words(&[1, 32, 240])),
        ]),
    );
    assert_eq!(entry.len(), 8 + 78 + 14 + 19 + 16 + 20);
    let stbl = bx(
        b"stbl",
        &cat(&[
            &fbx(b"stsd", 0, 0, &cat(&[&words(&[1]), &entry])),
            &fbx(b"stts", 0, 0, &words(&[0])),
            &fbx(b"stsc", 0, 0, &words(&[0])),
            &fbx(b"stsz", 0, 0, &words(&[0, 0])),
            &fbx(b"stco", 0, 0, &words(&[0])),
        ]),
    );
    let dref = fbx(
        b"dref",
        0,
        0,
        &cat(&[&words(&[1]), &fbx(b"url ", 0, 1, &[])]),
    );
    let minf = bx(
        b"minf",
        &cat(&[&fbx(b"vmhd", 0, 1, &[0; 8]), &bx(b"dinf", &dref), &stbl]),
    );
    let mdia = bx(b"mdia", &cat(&[&mdhd(600, 80), &hdlr(b"vide"), &minf]));
    let matrix: Vec<u8> = IDENTITY.iter().flat_map(|x| x.to_be_bytes()).collect();
    let tk = fbx(
        b"tkhd",
        0,
        3,
        &cat(&[
            &[0; 8],
            &words(&[1, 0, 134]),
            &[0; 16],
            &matrix,
            &words(&[64 << 16, 48 << 16]),
        ]),
    );
    let mvex = bx(
        b"mvex",
        &cat(&[
            &fbx(b"mehd", 0, 0, &words(&[134])),
            &fbx(b"trex", 0, 0, &words(&[1, 1, 0, 0, 0])),
        ]),
    );
    let moov = bx(
        b"moov",
        &cat(&[&mvhd(1000, 134), &bx(b"trak", &cat(&[&tk, &mdia])), &mvex]),
    );
    // Two references of 122 bytes and 40 ticks, SAP type 1.
    let sidx = fbx(
        b"sidx",
        0,
        0,
        &cat(&[
            &words(&[1, 600, 0, 0]),
            &[0, 0, 0, 2],
            &words(&[122, 40, 0x9000_0000, 122, 40, 0x9000_0000]),
        ]),
    );
    assert_eq!(sidx.len(), 32 + 12 * 2);
    let ftyp = bx(b"ftyp", b"iso5\0\0\0\0iso5iso6av01");
    assert_eq!(head, cat(&[&ftyp, &moov, &sidx]));

    let frag = |seq: u32, dts: u64, recs: &[u32], data: &[u8]| {
        let n = (recs.len() / 3) as u32;
        let traf = bx(
            b"traf",
            &cat(&[
                &fbx(b"tfhd", 0, 0x02_0000, &words(&[1])),
                &fbx(b"tfdt", 1, 0, &dts.to_be_bytes()),
                &fbx(
                    b"trun",
                    0,
                    0x701,
                    &cat(&[&words(&[n, 96 + 12 * n]), &words(recs)]),
                ),
            ]),
        );
        let moof = bx(b"moof", &cat(&[&fbx(b"mfhd", 0, 0, &words(&[seq])), &traf]));
        assert_eq!(moof.len(), 88 + 12 * n as usize);
        cat(&[&moof, &bx(b"mdat", data)])
    };
    let one = frag(1, 0, &[20, 1, KEY, 20, 1, INTER], &[1, 2]);
    let two = frag(2, 40, &[20, 1, KEY, 20, 1, LEAF], &[3, 4]);
    assert_eq!((one.len(), two.len()), (122, 122));
    assert_eq!(body, cat(&[&one, &two]));
}

#[test]
fn round_trip_through_the_reader() {
    let s = src(1000, 600);
    let edits = [edit(100, 0)];
    let pasp_box = pasp(4, 3);
    let mdcv_box = bx(b"mdcv", &(1..=24).collect::<Vec<u8>>());
    let clli_box = bx(b"clli", &[0, 1, 0, 2]);
    let amve_box = bx(b"amve", &[0, 0, 0, 1, 0, 2, 0, 3]);
    let crop = Clap {
        width_n: 60,
        width_d: 1,
        height_n: 40,
        height_d: 1,
        horiz_off_n: -2,
        horiz_off_d: 1,
        vert_off_n: 0,
        vert_off_d: 1,
    };
    let mut sp = spec(&s, &edits, 300);
    sp.video.pasp = Some(&pasp_box);
    sp.video.mdcv = Some(&mdcv_box);
    sp.video.clli = Some(&clli_box);
    sp.video.amve = Some(&amve_box);
    sp.video.clap = Some(crop);
    let data: [&[u8]; 5] = [&[1, 2, 3], &[4], &[5, 6], &[7], &[8, 9]];
    let ops = [
        S(10, KEY, data[0].to_vec()),
        S(10, INTER, data[1].to_vec()),
        S(10, LEAF, data[2].to_vec()),
        Cut,
        S(10, KEY, data[3].to_vec()),
        // The last duration may be 0.
        S(0, INTER, data[4].to_vec()),
    ];
    let (f, head_len) = file(&sp, &ops);
    let m = parse(&f);
    let c = AtomicBool::new(false);
    assert_eq!(
        read_movie(Cursor::new(&f[..]), &Limits::default(), &c).unwrap(),
        m
    );

    assert!(m.fragmented);
    assert_eq!(m.tracks.len(), 1);
    assert_eq!((m.timescale, m.duration), (1000, 100));
    assert_eq!(
        &f[m.mvhd.offset as usize..][..m.mvhd.length as usize],
        &mvhd(1000, 100)[8..]
    );
    let t = &m.tracks[0];
    assert_eq!((t.id, t.flags, t.matrix), (1, 3, IDENTITY));
    assert_eq!((t.width, t.height), (64 << 16, 48 << 16));
    assert_eq!(&t.handler.0, b"vide");
    assert_eq!((t.timescale, t.duration), (600, 40));
    assert_eq!(
        &f[t.mdhd.offset as usize..][..t.mdhd.length as usize],
        &mdhd(600, 40)[8..]
    );
    assert_eq!(t.edits, edits);
    assert_eq!(t.sample_count, 5);

    let e = &t.entries[0];
    assert_eq!(t.entries.len(), 1);
    assert_eq!(
        (&e.kind.0, e.size, e.data_reference_index),
        (b"av01", Some((64, 48)), 1)
    );
    let kinds: Vec<[u8; 4]> = e.boxes.iter().map(|p| p.kind.0).collect();
    assert_eq!(
        kinds,
        [
            *b"av1C", *b"colr", *b"clli", *b"mdcv", *b"amve", *b"pasp", *b"clap", *b"btrt"
        ]
    );
    let config = e.config().unwrap();
    assert_eq!(&config.kind.0, b"av1C");
    let payload = |r: isobmff::Extent| &f[r.offset as usize..(r.offset + r.length) as usize];
    assert_eq!(payload(config.range), &AV1C[..]);
    // The copied boxes are byte-equal (8-byte headers).
    for (b, i) in [
        (&clli_box, 2),
        (&mdcv_box, 3),
        (&amve_box, 4),
        (&pasp_box, 5),
    ] {
        let r = e.boxes[i].range;
        assert_eq!(
            &f[r.offset as usize - 8..(r.offset + r.length) as usize],
            &b[..]
        );
    }
    let v = e.video.unwrap();
    assert_eq!(
        v.counts,
        ChildCounts {
            av1c: 1,
            colr_nclx: 1,
            pasp: 1,
            clap: 1,
            mdcv: 1,
            clli: 1,
            amve: 1,
            btrt: 1,
            ..ChildCounts::default()
        }
    );
    assert_eq!(
        v.colr,
        Some(Colr::Nclx {
            primaries: 1,
            transfer: 13,
            matrix: 6,
            full_range: false
        })
    );
    assert_eq!(v.clap, Some(crop));
    assert_eq!(v.invalid, None);
    // 9 bytes within one second; ceil(8 * 9 * 600 / 40) = 1080.
    assert_eq!(
        v.btrt,
        Some(Btrt {
            buffer_size: 3,
            max_bitrate: 72,
            avg_bitrate: 1080
        })
    );

    let got = samples(&m, &f);
    let flags = [KEY, INTER, LEAF, KEY, INTER];
    for (i, s) in got.iter().enumerate() {
        assert_eq!(s.number, i as u64 + 1);
        assert_eq!(payload(s.range), data[i]);
        assert_eq!(s.dts, 300 + 10 * i as i64);
        assert_eq!((s.cto, s.entry), (0, 1));
        assert_eq!(s.flags, Some(flags[i]));
        assert_eq!(s.sync, flags[i] == KEY);
    }
    assert_eq!(got.len(), 5);
    let pres: Vec<Sample> = t
        .presentation(Cursor::new(&f[..]), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect();
    assert_eq!(pres, got);
    let at = |time: i64| {
        t.sync_sample_at(Cursor::new(&f[..]), time, &Limits::default(), &c)
            .unwrap()
            .map(|s| s.number)
    };
    assert_eq!(
        (at(0), at(305), at(329), at(330), at(1000)),
        (Some(1), Some(1), Some(1), Some(4), Some(4))
    );
    let keys = t
        .sync_samples(Cursor::new(&f[..]), 10, &Limits::default(), &c)
        .unwrap();
    assert_eq!(keys.iter().map(|s| s.number).collect::<Vec<_>>(), [1, 4]);

    // sidx after moov, right before the first moof: mvex is the moov child, then sidx; the
    // reader keeps every top-level mdat before the fragment boundary too.
    let early: Vec<[u8; 4]> = m.other_boxes[..m.fragment_other_from]
        .iter()
        .map(|(k, _)| k.0)
        .collect();
    assert_eq!(early, [*b"mvex", *b"sidx", *b"mdat", *b"mdat"]);
    let layout: Vec<[u8; 4]> = top(&f).iter().map(|b| b.0).collect();
    assert_eq!(
        layout,
        [
            *b"ftyp", *b"moov", *b"sidx", *b"moof", *b"mdat", *b"moof", *b"mdat"
        ]
    );
    let x = sidx_of(&m, &f, head_len);
    assert_eq!((x.version, x.id, x.timescale), (0, 1, 600));
    // After the edit list (media_time 0): the first cts, 300.
    assert_eq!((x.ept, x.first_offset), (300, 0));
    let tops = top(&f);
    let frags = [tops[3].2 + tops[4].2, tops[5].2 + tops[6].2];
    assert_eq!(frags, [88 + 36 + 8 + 6, 88 + 24 + 8 + 3]);
    assert_eq!(
        x.refs,
        [
            (frags[0] as u32, 30, 0x9000_0000),
            (frags[1] as u32, 10, 0x9000_0000)
        ]
    );
    let total: usize = x.refs.iter().map(|r| r.0 as usize).sum();
    assert_eq!(total, f.len() - head_len);
}

/// The first offset of `kind` as a box type in `f`.
fn find(f: &[u8], kind: &[u8; 4]) -> usize {
    f.windows(4).position(|w| w == kind).unwrap() - 4
}

#[test]
fn durations_and_versions() {
    // Two fragments of one sample of u32::MAX ticks: mdhd, tkhd, mvhd and mehd need 64 bits;
    // tfdt and the sidx time start past 32 bits.
    let s = src(600, 600);
    let start = u64::from(u32::MAX) + 1;
    let sp = spec(&s, &[], start);
    let (f, head_len) = file(
        &sp,
        &[S(u32::MAX, KEY, vec![1]), Cut, S(u32::MAX, KEY, vec![2])],
    );
    let m = parse(&f);
    let t = &m.tracks[0];
    let media = 2 * u64::from(u32::MAX);
    assert_eq!((m.duration, t.duration), (media, media));
    assert_eq!(f[m.mvhd.offset as usize], 1);
    assert_eq!(f[t.mdhd.offset as usize], 1);
    let tk = t.tkhd.offset as usize;
    assert_eq!((f[tk], u64_at(&f, tk + 28)), (1, media));
    let mehd = find(&f, b"mehd");
    assert_eq!((f[mehd + 8], u64_at(&f, mehd + 12)), (1, media));
    let x = sidx_of(&m, &f, head_len);
    assert_eq!((x.version, x.ept, x.first_offset), (1, start, 0));
    assert_eq!(
        x.refs.iter().map(|r| r.1).collect::<Vec<_>>(),
        [u32::MAX, u32::MAX]
    );
    let dts: Vec<i64> = samples(&m, &f).iter().map(|s| s.dts).collect();
    assert_eq!(dts, [start as i64, (start + u64::from(u32::MAX)) as i64]);

    // tkhd = the sum of the edits; elst version 0 while every value fits 32 bits.
    let s = src(1000, 600);
    let edits = [edit(7, -1), edit(9, 0)];
    let (f, head_len) = file(&spec(&s, &edits, 0), &[S(5, KEY, vec![1])]);
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!((m.duration, t.duration, &t.edits[..]), (16, 5, &edits[..]));
    assert_eq!(u32_at(&f, t.tkhd.offset as usize + 20), 16);
    assert_eq!(f[find(&f, b"elst") + 8], 0);
    let mehd = find(&f, b"mehd");
    assert_eq!((f[mehd + 8], u32_at(&f, mehd + 12)), (0, 16));
    // The empty edit of 7 ticks at 1000 is floor(7 * 600 / 1000) = 4 at 600.
    assert_eq!(sidx_of(&m, &f, head_len).ept, 4);

    // elst version 1 for a duration past 32 bits, or a media_time past i32.
    for edits in [
        [edit(u64::from(u32::MAX) + 5, 0)],
        [edit(10, i64::from(i32::MAX) + 1)],
    ] {
        let (f, _) = file(&spec(&s, &edits, 0), &[S(5, KEY, vec![1])]);
        let m = parse(&f);
        assert_eq!(m.tracks[0].edits, edits);
        assert_eq!(f[find(&f, b"elst") + 8], 1);
        assert_eq!(m.duration, edits[0].segment_duration);
    }

    // Without edits, mdhd 1 tick at 600 is 2 ticks at 1000 (rounded up), and 0 stays 0.
    for (d, want) in [(1, 2), (0, 0)] {
        let (f, _) = file(&spec(&s, &[], 0), &[S(d, KEY, vec![1])]);
        assert_eq!(parse(&f).duration, want);
    }

    // A duration of exactly u32::MAX takes version 1: all ones in version 0 means unknown.
    let s = src(600, 600);
    let (f, _) = file(&spec(&s, &[], 0), &[S(u32::MAX, KEY, vec![1])]);
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!(
        (m.duration, t.duration),
        (u64::from(u32::MAX), u64::from(u32::MAX))
    );
    assert_eq!(f[m.mvhd.offset as usize], 1);
    assert_eq!(f[t.mdhd.offset as usize], 1);
    assert_eq!(f[t.tkhd.offset as usize], 1);
    let mehd = find(&f, b"mehd");
    assert_eq!(
        (f[mehd + 8], u64_at(&f, mehd + 12)),
        (1, u64::from(u32::MAX))
    );
}

#[test]
fn sidx_after_a_clamped_edit() {
    // The edit starts at media time 50, after the first sample (cts 0): EPT[0] is clamped to 0,
    // and the first subsegment loses the 50 ticks before the edit, so EPT[0] + duration[0] is
    // where the second fragment shows (cts 60 - 50).
    let s = src(600, 600);
    let edits = [edit(100, 50)];
    let (f, head_len) = file(
        &spec(&s, &edits, 0),
        &[
            S(20, KEY, vec![1]),
            S(20, INTER, vec![2]),
            S(20, INTER, vec![3]),
            Cut,
            S(20, KEY, vec![4]),
        ],
    );
    let m = parse(&f);
    let x = sidx_of(&m, &f, head_len);
    assert_eq!(x.ept, 0);
    assert_eq!(x.refs.iter().map(|r| r.1).collect::<Vec<_>>(), [10, 20]);
    assert_eq!(x.ept + u64::from(x.refs[0].1), 60 - 50);
}

#[test]
fn sidx_pre_roll_longer_than_a_fragment() {
    // The 50 ticks before the edit cover the first fragment (20) and part of the second (30 of
    // 20 + 20): the third fragment (cts 60) shows at 60 - 50 = 10, the sum of the earlier ones.
    let s = src(600, 600);
    let edits = [edit(100, 50)];
    let (f, head_len) = file(
        &spec(&s, &edits, 0),
        &[
            S(20, KEY, vec![1]),
            Cut,
            S(20, KEY, vec![2]),
            S(20, INTER, vec![3]),
            Cut,
            S(20, KEY, vec![4]),
        ],
    );
    let m = parse(&f);
    let x = sidx_of(&m, &f, head_len);
    assert_eq!(x.ept, 0);
    assert_eq!(x.refs.iter().map(|r| r.1).collect::<Vec<_>>(), [0, 10, 20]);
}

#[test]
fn reader_header_extents() {
    // Movie::mvhd and Track::mdhd on a file the writer did not make.
    let f = movie_two_tracks();
    let m = parse(&f);
    let at = |e: isobmff::Extent| &f[e.offset as usize..(e.offset + e.length) as usize];
    assert_eq!(at(m.mvhd), &mvhd(1000, 5000)[8..]);
    assert_eq!(at(m.tracks[1].mdhd), &mdhd(48000, 90000)[8..]);
    let no_mvhd = mp4(&bx(b"moov", &[]), 0);
    assert_eq!(parse(&no_mvhd).mvhd, isobmff::Extent::default());
}

fn new_err(sp: &MovieSpec<'_>) -> Error {
    let c = AtomicBool::new(false);
    MovieWriter::new(Vec::new(), sp, &Limits::default(), &c)
        .err()
        .unwrap()
}

/// The error of pushing (`id`, `s`, `data`) after `pre`; the writer is spent after it.
fn push_err(pre: &[Op], id: u32, s: WriteSample, data: &[u8]) -> Error {
    let src = src(1000, 600);
    let sp = spec(&src, &[], 0);
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &Limits::default(), &c).unwrap();
    run(&mut w, pre).unwrap();
    let e = w.push(id, s, data).unwrap_err();
    let spent = Error::Malformed("writer");
    assert_eq!(w.push(1, ws(1, KEY), &[1]), Err(spent.clone()));
    assert_eq!(w.cut(), Err(spent.clone()));
    assert_eq!(w.finish().err(), Some(spent));
    e
}

/// A sink that refuses every write.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn errors_without_panics() {
    let s = src(1000, 600);
    let base = spec(&s, &[], 0);
    let bad = Error::Malformed;

    for av1c in [&[0x80u8, 0, 0, 0][..], &[0x81, 0, 0]] {
        let mut sp = base;
        sp.video.av1c = av1c;
        assert_eq!(new_err(&sp), bad("av1C"));
    }
    let mut sp = base;
    sp.video.entry_height = 0;
    assert_eq!(new_err(&sp), bad("av01"));
    let mut v2 = s.tkhd.clone();
    v2[0] = 2;
    let id0 = tkhd(0, 64, 48, IDENTITY)[8..].to_vec();
    for t in [&v2[..], &s.tkhd[..80], &id0] {
        let mut sp = base;
        sp.video.header.tkhd = t;
        assert_eq!(new_err(&sp), bad("tkhd"));
    }
    let mut sp = base;
    sp.mvhd = &s.mvhd[1..];
    assert_eq!(new_err(&sp), bad("mvhd"));
    let ts0 = mdhd(0, 0)[8..].to_vec();
    let mut sp = base;
    sp.video.header.mdhd = &ts0;
    assert_eq!(new_err(&sp), Error::Unsupported("timing"));
    let mut sp = base;
    sp.video.header.start = 1 << 63;
    assert_eq!(new_err(&sp), Error::Unsupported("timing"));
    let soun = hdlr(b"soun");
    for h in [&soun[..], &s.hdlr[..20]] {
        let mut sp = base;
        sp.video.header.hdlr = h;
        assert_eq!(new_err(&sp), bad("hdlr"));
    }
    let p = pasp(1, 1);
    let short = &p[..12];
    let mut sp = base;
    sp.video.pasp = Some(short);
    assert_eq!(new_err(&sp), bad("pasp"));
    let wrong = bx(b"clli", &[0; 4]);
    let mut sp = base;
    sp.video.mdcv = Some(&wrong);
    assert_eq!(new_err(&sp), bad("mdcv"));

    assert_eq!(
        push_err(&[], 1, ws(1, 0x0140_0000), &[1]),
        bad("sample flags")
    );
    assert_eq!(
        push_err(&[], 1, ws(1, video_flags(true, false, false)), &[1]),
        bad("sample flags")
    );
    let cto = WriteSample {
        duration: 1,
        cto: 1,
        flags: KEY,
    };
    assert_eq!(push_err(&[], 1, cto, &[1]), bad("composition offset"));
    assert_eq!(push_err(&[], 1, ws(1, INTER), &[1]), bad("fragment start"));
    assert_eq!(
        push_err(&[S(1, KEY, vec![1]), Cut], 1, ws(1, LEAF), &[1]),
        bad("fragment start")
    );
    assert_eq!(push_err(&[], 1, ws(1, KEY), &[]), bad("sample"));
    assert_eq!(push_err(&[], 2, ws(1, KEY), &[1]), bad("track id"));
    assert_eq!(
        push_err(&[S(u32::MAX, KEY, vec![1])], 1, ws(1, INTER), &[1]),
        Error::Unsupported("fragment duration")
    );

    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &base, &Limits::default(), &c).unwrap();
    assert_eq!(w.cut(), Err(bad("fragment")));
    assert_eq!(w.cut(), Err(bad("writer")));
    let w = MovieWriter::new(Vec::new(), &base, &Limits::default(), &c).unwrap();
    assert_eq!(w.finish().err(), Some(bad("no samples")));

    // Decode times past i64::MAX.
    let late = spec(&s, &[], i64::MAX as u64 - 5);
    let mut w = MovieWriter::new(Vec::new(), &late, &Limits::default(), &c).unwrap();
    assert_eq!(
        w.push(1, ws(10, KEY), &[1]),
        Err(Error::Unsupported("timing"))
    );

    // The sink fails: Io with its kind, then the writer is spent.
    let mut w = MovieWriter::new(Broken, &base, &Limits::default(), &c).unwrap();
    w.push(1, ws(1, KEY), &[1]).unwrap();
    assert_eq!(w.cut(), Err(Error::Io(io::ErrorKind::Other)));
    assert_eq!(w.push(1, ws(1, KEY), &[1]), Err(bad("writer")));
    let mut w = MovieWriter::new(Broken, &base, &Limits::default(), &c).unwrap();
    w.push(1, ws(1, KEY), &[1]).unwrap();
    assert_eq!(w.finish().err(), Some(Error::Io(io::ErrorKind::Other)));
}

#[test]
fn limits_and_cancel() {
    let s = src(1000, 600);
    let sp = spec(&s, &[], 0);
    let d = Limits::default();

    // max_fragments: N fragments are written, the cut of fragment N + 1 fails.
    let three = Limits {
        max_fragments: 3,
        ..d
    };
    let frags = |n: usize| {
        let mut ops = Vec::new();
        for i in 0..n {
            if i > 0 {
                ops.push(Cut);
            }
            ops.push(S(1, KEY, vec![1]));
        }
        ops
    };
    assert!(write(&sp, &frags(3), &three).is_ok());
    assert_eq!(
        write(&sp, &frags(4), &three).err(),
        Some(Error::LimitExceeded(Limit::Fragments))
    );
    assert_eq!(
        Error::LimitExceeded(Limit::Fragments).class(),
        "limit-fragments"
    );
    // Above 65 535 the sidx reference_count is the cap.
    let many = Limits {
        max_fragments: usize::MAX,
        ..d
    };
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(io::sink(), &sp, &many, &c).unwrap();
    for _ in 0..65_535 {
        w.push(1, ws(1, KEY), &[1]).unwrap();
        w.cut().unwrap();
    }
    w.push(1, ws(1, KEY), &[1]).unwrap();
    assert_eq!(w.cut(), Err(Error::LimitExceeded(Limit::Fragments)));

    // Cancel before new, push, cut and finish.
    let stop = AtomicBool::new(true);
    assert_eq!(
        MovieWriter::new(Vec::new(), &sp, &d, &stop).err(),
        Some(Error::Cancelled)
    );
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c).unwrap();
    c.store(true, Ordering::Relaxed);
    assert_eq!(w.push(1, ws(1, KEY), &[1]), Err(Error::Cancelled));
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c).unwrap();
    w.push(1, ws(1, KEY), &[1]).unwrap();
    c.store(true, Ordering::Relaxed);
    assert_eq!(w.cut(), Err(Error::Cancelled));
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c).unwrap();
    w.push(1, ws(1, KEY), &[1]).unwrap();
    c.store(true, Ordering::Relaxed);
    assert_eq!(w.finish().err(), Some(Error::Cancelled));
}

#[test]
fn max_alloc_bounds_one_fragment() {
    // One fragment of 100 samples of 1000 bytes: the writer holds them until the cut.
    let s = src(1000, 600);
    let sp = spec(&s, &[], 0);
    let ops: Vec<Op> = (0..100)
        .map(|i| S(10, if i == 0 { KEY } else { INTER }, vec![i as u8; 1000]))
        .collect();
    let at = |n: usize| {
        write(
            &sp,
            &ops,
            &Limits {
                max_alloc: n,
                ..Limits::default()
            },
        )
    };
    let (mut lo, mut hi) = (0, 16 << 20);
    assert!(at(hi).is_ok());
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if at(mid).is_ok() {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    assert!(at(hi).is_ok());
    assert_eq!(at(hi - 1).err(), Some(Error::LimitExceeded(Limit::Alloc)));
    // The sample bytes (with the doubling of the buffer), the records, the 1 s window, the head.
    assert!((100_000..=200_000 + (64 << 10)).contains(&hi), "{hi}");
}

struct Xorshift(u64);

impl Xorshift {
    fn rand(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.rand() % n
    }
}

#[test]
fn random_streams_read_back() {
    let s = src(1000, 600);
    let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15);
    for _ in 0..200 {
        let start = rng.below(1000);
        let sp = spec(&s, &[], start);
        let n = rng.below(60) as usize + 1;
        let mut ops = Vec::new();
        let mut want = Vec::new();
        // The decode time of the first sample of each fragment.
        let mut firsts = vec![start];
        let mut dts = start;
        for i in 0..n {
            let flags = if i == 0 {
                KEY
            } else {
                [KEY, INTER, LEAF][rng.below(3) as usize]
            };
            if i > 0 && flags == KEY && rng.below(3) == 0 {
                ops.push(Cut);
                firsts.push(dts);
            }
            let duration = if i + 1 == n && rng.below(2) == 0 {
                0
            } else {
                rng.below(100) as u32 + 1
            };
            let data: Vec<u8> = (0..rng.below(50) + 1).map(|_| rng.rand() as u8).collect();
            want.push((dts, flags, data.clone()));
            ops.push(S(duration, flags, data));
            dts += u64::from(duration);
        }
        let (f, head_len) = file(&sp, &ops);
        let m = parse(&f);
        let got = samples(&m, &f);
        assert_eq!(got.len(), n);
        for (s, (dts, flags, data)) in got.iter().zip(&want) {
            assert_eq!(s.dts, *dts as i64);
            assert_eq!(s.flags, Some(*flags));
            assert_eq!(
                &f[s.range.offset as usize..][..s.range.length as usize],
                &data[..]
            );
        }
        let x = sidx_of(&m, &f, head_len);
        assert_eq!(x.refs.len(), firsts.len());
        let sizes: u64 = x.refs.iter().map(|r| u64::from(r.0)).sum();
        assert_eq!(sizes, (f.len() - head_len) as u64);
        let durations: u64 = x.refs.iter().map(|r| u64::from(r.1)).sum();
        assert_eq!(durations, m.tracks[0].duration);
        assert_eq!(durations, dts - start);
        // EPT[k] = EPT[0] + the durations before k is the first decode time of fragment k.
        let mut ept = x.ept;
        for (r, first) in x.refs.iter().zip(&firsts) {
            assert_eq!(ept, *first);
            ept += u64::from(r.1);
        }
    }
}
