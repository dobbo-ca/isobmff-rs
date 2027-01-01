//! The fragmented MP4 writer (`MovieWriter`): golden bytes, round trips through `parse_movie` and
//! `read_movie`, durations and versions, errors, limits, cancel and a property test.

mod common;

use std::io::{self, Cursor, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use isobmff::{
    Av1Track, Btrt, ChildCounts, Clap, Colr, CopiedTrack, Edit, EditCopy, Error, Extent, Limit,
    Limits, Movie, MovieSpec, MovieWriter, Nclx, RawBoxes, RawHead, Sample, TrackAperture,
    TrackHeader, WriteSample, copy_edits, parse_movie, read_movie, video_flags,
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
            dvvc: None,
            clap: None,
            tapt: None,
        },
        audio: &[],
        raw: None,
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
    // A Dolby Vision 10.4 record, level 9 (24 bytes).
    let record = [&[1u8, 0, 0x14, 0x4D, 0x40, 0][..], &[0; 18]].concat();
    let dvvc_box = bx(b"dvvC", &record);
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
    sp.video.dvvc = Some(&dvvc_box);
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
    assert_eq!(kinds.concat(), b"av1CdvvCcolrcllimdcvamvepaspclapbtrt");
    let config = e.config().unwrap();
    assert_eq!(&config.kind.0, b"av1C");
    let payload = |r: isobmff::Extent| &f[r.offset as usize..(r.offset + r.length) as usize];
    assert_eq!(payload(config.range), &AV1C[..]);
    // The copied boxes are byte-equal (8-byte headers).
    for (b, i) in [
        (&dvvc_box, 1),
        (&clli_box, 3),
        (&mdcv_box, 4),
        (&amve_box, 5),
        (&pasp_box, 6),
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
            dvvc: 1,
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
    let d = v.dvvc.unwrap();
    assert_eq!(&d.kind.0, b"dvvC");
    assert_eq!(payload(d.whole), &dvvc_box[..]);
    assert_eq!(payload(d.payload), &dvvc_box[8..]);
    assert_eq!(v.dvcc, None);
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
    // The empty edit of 7 ticks at 1000 is 4.2 at 600, rounded half up to 4.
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
fn video_lead_as_empty_edit() {
    // A copy of a source with a lead: [empty 26, edit 100 with media_time 0] at mvhd 1000, ts
    // 600, the first sample at cts 0 (S = 0). The empty edit is written as it is (no shift of the
    // media), tkhd = 26 + 100, and the sidx EPT = (0 - 0) + 26 * 600 / 1000 (15.6, half up
    // 16) = 16.
    let s = src(1000, 600);
    let edits = [edit(26, -1), edit(100, 0)];
    let (f, head_len) = file(&spec(&s, &edits, 0), &[S(20, KEY, vec![1])]);
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!(t.edits, edits);
    let e = find(&f, b"elst");
    assert_eq!((f[e + 8], u32_at(&f, e + 12)), (0, 2));
    assert_eq!(
        [16, 20, 24, 28, 32].map(|i| u32_at(&f, e + i)),
        [26, u32::MAX, 0x0001_0000, 100, 0]
    );
    assert_eq!(u32_at(&f, t.tkhd.offset as usize + 20), 126);
    assert_eq!(m.duration, 126);
    assert_eq!(samples(&m, &f)[0].dts, 0);
    assert_eq!(sidx_of(&m, &f, head_len).ept, 16);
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
    let mut sp = base;
    sp.video.dvvc = Some(&wrong);
    assert_eq!(new_err(&sp), bad("dvvC"));
    let dvcc = bx(b"dvcC", &[0; 24]);
    let mut sp = base;
    sp.video.dvvc = Some(&dvcc);
    assert_eq!(new_err(&sp), bad("dvvC"));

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

// ---- edit list of a shifted copy (ISO/IEC 14496-12 8.6.6) ----

fn empty_edit(segment_duration: u64) -> Edit {
    edit(segment_duration, -1)
}

#[test]
fn copy_edits_vectors() {
    // ts = 600, no source edit list, kept pts 10..=50, p_end 60, decode order 10, 50, 30, 20,
    // 40: delta = 20, S = 10, one edit from 0 to p_end.
    let c = copy_edits(&[], 20, 10, 60, 600, 600).unwrap();
    assert_eq!(
        c,
        EditCopy {
            shift: 10,
            edits: vec![edit(60, 10)]
        }
    );
    // The same at mvhd 1000: ceil(60 * 1000 / 600) = 100.
    let c = copy_edits(&[], 20, 10, 60, 600, 1000).unwrap();
    assert_eq!(c.edits, [edit(100, 10)]);
    // Rounded up: p_end 61 at 600 is 101.67 at 1000.
    assert_eq!(
        copy_edits(&[], 20, 10, 61, 600, 1000).unwrap().edits,
        [edit(102, 10)]
    );
    // The vector with an empty edit E = 26 at mvhd 1000, ts 600 and S = 10 (delta 20, p0 10) is
    // refused: a lead before a media_time above 0 (0 + S).
    assert_eq!(
        copy_edits(&[empty_edit(26), edit(100, 0)], 20, 10, 60, 600, 1000),
        Err(Error::Unsupported("timing: empty edit with media_time"))
    );
    // With S = 0 (delta 20, p0 20, p_end 70) the lead is kept, the edit keeps the source's 100
    // and media_time 0.
    let c = copy_edits(&[empty_edit(26), edit(100, 0)], 20, 20, 70, 600, 1000).unwrap();
    assert_eq!(c.shift, 0);
    assert_eq!(c.edits, [empty_edit(26), edit(100, 0)]);
    // dts = q - delta + shift in decode order, cts = pts + shift.
    let (q, r) = ([20u64, 30, 40, 50, 60], [20u64, 60, 40, 30, 50]);
    let dts: Vec<u64> = q.iter().map(|p| p + c.shift - 20).collect();
    let cts: Vec<u64> = r.iter().map(|p| p + c.shift).collect();
    assert_eq!(dts, [0, 10, 20, 30, 40]);
    assert_eq!(cts, [20, 60, 40, 30, 50]);
    // A negative p0 gives S = 5 with delta 0: the lead is refused, and the same source without
    // an empty edit is copied with media_time 5.
    assert_eq!(
        copy_edits(&[empty_edit(26), edit(100, 0)], 0, -5, 60, 600, 1000),
        Err(Error::Unsupported("timing: empty edit with media_time"))
    );
    let c = copy_edits(&[edit(100, 0)], 0, -5, 60, 600, 1000).unwrap();
    assert_eq!((c.shift, c.edits), (5, vec![edit(100, 5)]));
    // Source media_time 5 and S = 0: the copy's edit list is the source's.
    let c = copy_edits(&[edit(50, 5)], 0, 10, 60, 600, 600).unwrap();
    assert_eq!(c.shift, 0);
    assert_eq!(c.edits, [edit(50, 5)]);
    // An empty edit of 7 is kept as it is, before the edit: no shift.
    let c = copy_edits(&[empty_edit(7), edit(50, 0)], 0, 10, 60, 600, 1000).unwrap();
    assert_eq!(c.shift, 0);
    assert_eq!(c.edits, [empty_edit(7), edit(50, 0)]);
    // A segment_duration of 0 (to the end of the media) stays 0.
    let c = copy_edits(&[empty_edit(7), edit(0, 0)], 0, 10, 60, 600, 1000).unwrap();
    assert_eq!(c.edits, [empty_edit(7), edit(0, 0)]);
    // The empty-edit vector with media_time 5: E > 0 is Unsupported, even where E rounds to 0
    // media ticks; with E = 0 the empty edit is not written and the edit is copied with
    // media_time 5 + S = 15.
    assert_eq!(
        copy_edits(&[empty_edit(26), edit(50, 5)], 20, 10, 60, 600, 1000),
        Err(Error::Unsupported("timing: empty edit with media_time"))
    );
    assert_eq!(
        copy_edits(&[empty_edit(1), edit(50, 5)], 20, 10, 60, 1, 1000),
        Err(Error::Unsupported("timing: empty edit with media_time"))
    );
    let c = copy_edits(&[empty_edit(0), edit(50, 5)], 20, 10, 60, 600, 1000).unwrap();
    assert_eq!((c.shift, c.edits), (10, vec![edit(50, 15)]));
    // No edit list and S = 0: none; p0 below delta only by a negative delta: none either.
    assert!(
        copy_edits(&[], 0, 0, 60, 600, 600)
            .unwrap()
            .edits
            .is_empty()
    );
    assert_eq!(copy_edits(&[], -5, 0, 60, 600, 600).unwrap().shift, 0);
    // An edit list keeps its shape whatever p_end is.
    assert_eq!(
        copy_edits(&[edit(50, 0)], 20, 10, -5, 600, 600)
            .unwrap()
            .edits,
        [edit(50, 10)]
    );
}

#[test]
fn copy_edits_unsupported() {
    let shape = Err(Error::Unsupported("edit list"));
    let timing = Err(Error::Unsupported("timing"));
    let rate = |e: Edit, i: i16, f: i16| Edit {
        rate_integer: i,
        rate_fraction: f,
        ..e
    };
    for source in [
        vec![edit(1, 0), edit(1, 0)],
        vec![edit(1, 0), empty_edit(1)],
        vec![empty_edit(1)],
        vec![empty_edit(1), empty_edit(1), edit(1, 0)],
        vec![empty_edit(1), edit(1, 0), edit(1, 0)],
        vec![edit(1, -2)],
        vec![rate(edit(1, 0), 2, 0)],
        vec![rate(edit(1, 0), 1, 1)],
        vec![rate(empty_edit(1), 0, 0), edit(1, 0)],
    ] {
        assert_eq!(copy_edits(&source, 0, 0, 10, 600, 600), shape, "{source:?}");
    }
    // Timescales of 0; nothing presented without an edit list.
    assert_eq!(copy_edits(&[], 0, 0, 10, 0, 600), timing);
    assert_eq!(copy_edits(&[], 0, 0, 10, 600, 0), timing);
    assert_eq!(copy_edits(&[], 0, 0, 0, 600, 600), timing);
    assert_eq!(copy_edits(&[], 20, 10, -10, 600, 600), timing);
    // Results that do not fit.
    assert_eq!(copy_edits(&[], i128::MIN, 1, 10, 600, 600), timing);
    assert_eq!(
        copy_edits(&[], i128::from(i64::MAX) + 1, 0, 10, 600, 600),
        timing
    );
    assert_eq!(copy_edits(&[edit(1, i64::MAX)], 1, 0, 10, 600, 600), timing);
    assert_eq!(copy_edits(&[], 1, 0, i128::from(u64::MAX), 1, 2), timing);
}

// ---- AAC track copy ----

/// An audio sample entry of type `kind`: sound description `version`, 2 channels, 16 bits,
/// 48 kHz, then `children`.
fn audio_entry(kind: &[u8; 4], version: u16, children: &[u8]) -> Vec<u8> {
    bx(
        kind,
        &cat(&[
            &[0; 6],
            &[0, 1],
            &version.to_be_bytes(),
            &[0; 6],
            &[0, 2, 0, 16],
            &[0; 4],
            &(48000u32 << 16).to_be_bytes(),
            children,
        ]),
    )
}

fn esds() -> Vec<u8> {
    fbx(b"esds", 0, 0, &[3, 4, 0, 1, 0, 0])
}

fn mp4a() -> Vec<u8> {
    audio_entry(b"mp4a", 0, &esds())
}

fn stsd_of(entries: &[Vec<u8>]) -> Vec<u8> {
    fbx(
        b"stsd",
        0,
        0,
        &cat(&[&words(&[entries.len() as u32]), &entries.concat()]),
    )
}

/// The `roll` group ffmpeg writes for AAC: version 1, one entry, roll_distance -1.
fn roll_sgpd() -> Vec<u8> {
    fbx(
        b"sgpd",
        1,
        0,
        &cat(&[b"roll", &words(&[2, 1]), &(-1i16).to_be_bytes()]),
    )
}

/// A version 0 `roll` `sbgp` with these (sample_count, group_description_index) runs.
fn sbgp_box(runs: &[(u32, u32)]) -> Vec<u8> {
    let e: Vec<u32> = runs.iter().flat_map(|&(c, i)| [c, i]).collect();
    fbx(
        b"sbgp",
        0,
        0,
        &cat(&[b"roll", &words(&[runs.len() as u32]), &words(&e)]),
    )
}

const AUDIO_SIZES: [u32; 6] = [3, 4, 5, 6, 7, 8];

/// A file whose one track (id `id`, `handler`, timescale 48000) has `stsd`, six samples (`stts`
/// 5 x 1024 then 500) in one chunk, then `extra` in `stbl`, and `edts` when given.
fn audio_source(
    id: u32,
    handler: &[u8; 4],
    stsd: Vec<u8>,
    extra: &[Vec<u8>],
    edts: Option<Vec<u8>>,
) -> Vec<u8> {
    let mut t = Trak::video(id, &[]);
    t.handler = *handler;
    t.timescale = 48000;
    t.stbl = vec![
        stsd,
        stts(&[(5, 1024), (1, 500)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
    ];
    t.stbl.extend_from_slice(extra);
    t.trak_extra.extend(edts);
    mp4(&moov(&[t.build()], &[]), 64)
}

/// The AAC source: an empty edit and a rate-1 edit (mvhd 1000), the `roll` group with the runs
/// 2 x 1, 1 x 0, 3 x 1.
fn aac() -> Vec<u8> {
    audio_source(
        2,
        b"soun",
        stsd_of(&[mp4a()]),
        &[roll_sgpd(), sbgp_box(&[(2, 1), (1, 0), (3, 1)])],
        Some(edts_v0(&[(100, -1), (118, 0)])),
    )
}

fn copy_track(f: &[u8], index: usize) -> Result<CopiedTrack, Error> {
    let m = parse(f);
    let c = AtomicBool::new(false);
    CopiedTrack::read(&m, &m.tracks[index], Cursor::new(f), &Limits::default(), &c)
}

fn bytes(f: &[u8], e: Extent) -> &[u8] {
    &f[e.offset as usize..(e.offset + e.length) as usize]
}

fn push_audio(w: &mut MovieWriter<'_, Vec<u8>>, f: &[u8], samples: &[Sample]) {
    for s in samples {
        w.push(2, WriteSample::copy(s), bytes(f, s.range)).unwrap();
    }
}

/// The AAC source copied next to three one-sample video fragments, its samples split 1 | 3 | 2
/// (the last two pushed before the video sample of their fragment).
fn aac_copy(source: &[u8]) -> (Vec<u8>, usize) {
    let sm = parse(source);
    let ss = samples(&sm, source);
    let audio = [copy_track(source, 0).unwrap()];
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &audio;
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &Limits::default(), &c).unwrap();
    w.push(1, ws(20, KEY), &[1]).unwrap();
    push_audio(&mut w, source, &ss[..1]);
    w.cut().unwrap();
    w.push(1, ws(20, KEY), &[2]).unwrap();
    push_audio(&mut w, source, &ss[1..4]);
    w.cut().unwrap();
    push_audio(&mut w, source, &ss[4..]);
    w.push(1, ws(20, KEY), &[3]).unwrap();
    let (head, body) = w.finish().unwrap();
    (cat(&[&head, &body]), head.len())
}

#[test]
fn aac_round_trip() {
    let source = aac();
    let sm = parse(&source);
    let st = &sm.tracks[0];
    let ss = samples(&sm, &source);
    // Sample::duration: the stts deltas, the last one included.
    let durations: Vec<u32> = ss.iter().map(|s| s.duration).collect();
    assert_eq!(durations, [1024, 1024, 1024, 1024, 1024, 500]);

    let (f, head_len) = aac_copy(&source);
    // A traf has an sbgp: major brand iso6, no iso5.
    assert_eq!(&f[..24], b"\0\0\0\x18ftypiso6\0\0\0\0iso6av01");
    let m = parse(&f);
    assert_eq!(m.tracks.len(), 2);
    let a = &m.tracks[1];
    assert_eq!(
        (a.id, a.handler.0, a.timescale, a.duration),
        (2, *b"soun", 48000, 5 * 1024 + 500)
    );
    // The copy keeps the source's empty edit (100 at mvhd 1000) and its rate-1 edit (118); the
    // tkhd duration is their sum, 218, longer than the video (60 ticks at 600 = 100).
    assert_eq!(st.edits, [edit(100, -1), edit(118, 0)]);
    assert_eq!(a.edits, [edit(100, -1), edit(118, 0)]);
    assert_eq!(m.duration, 218);
    assert_eq!(&f[find(&f, b"mehd") + 12..][..4], &218u32.to_be_bytes());
    // Entry and hdlr as in the source.
    assert_eq!(
        bytes(&f, a.entries[0].range),
        bytes(&source, st.entries[0].range)
    );
    assert_eq!(bytes(&f, a.entries[0].range), &mp4a()[..]);
    assert_eq!(bytes(&f, a.hdlr), bytes(&source, st.hdlr));
    // The sgpd of stbl byte for byte; smhd and dinf rebuilt; one trex per track.
    let head_boxes: Vec<([u8; 4], Vec<u8>)> = a.other_boxes[..a.fragment_other_from]
        .iter()
        .map(|(k, e)| (k.0, bytes(&f, *e).to_vec()))
        .collect();
    assert!(head_boxes.contains(&(*b"sgpd", roll_sgpd())));
    assert!(head_boxes.contains(&(*b"smhd", fbx(b"smhd", 0, 0, &[0; 4]))));
    let trex = fbx(b"trex", 0, 0, &words(&[2, 1, 0, 0, 0]));
    assert!(f.windows(trex.len()).any(|w| w == trex));
    // Samples: bytes, decode times (the source's), durations (the last included), flags.
    let c = AtomicBool::new(false);
    let got: Vec<Sample> = a
        .samples(Cursor::new(&f[..]), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect();
    assert_eq!(got.len(), 6);
    for (g, s) in got.iter().zip(&ss) {
        assert_eq!(
            (g.dts, g.duration, g.cto, g.sync, g.flags),
            (s.dts, s.duration, 0, true, Some(0))
        );
        assert_eq!(bytes(&f, g.range), bytes(&source, s.range));
    }
    // One sbgp per traf, cut from the runs 2 x 1, 1 x 0, 3 x 1 by sample number: samples 1 | 2-4
    // | 5-6. Membership 1, 1, 0, 1, 1, 1 as in the source.
    let sbgps: Vec<Vec<u8>> = a.other_boxes[a.fragment_other_from..]
        .iter()
        .filter(|(k, _)| k.0 == *b"sbgp")
        .map(|(_, e)| bytes(&f, *e).to_vec())
        .collect();
    assert_eq!(
        sbgps,
        [
            sbgp_box(&[(1, 1)]),
            sbgp_box(&[(1, 1), (1, 0), (1, 1)]),
            sbgp_box(&[(2, 1)]),
        ]
    );
    // The video is unchanged; sidx covers the audio too.
    let v = samples(&m, &f);
    assert_eq!(v.len(), 3);
    assert_eq!(bytes(&f, v[2].range), &[3]);
    let x = sidx_of(&m, &f, head_len);
    let total: usize = x.refs.iter().map(|r| r.0 as usize).sum();
    assert_eq!(total, f.len() - head_len);
    assert_eq!(x.refs.iter().map(|r| r.1).collect::<Vec<_>>(), [20, 20, 20]);
    // read_movie gives the same.
    let rm = read_movie(Cursor::new(&f[..]), &Limits::default(), &c).unwrap();
    assert_eq!(rm, m);
    // Without sample groups the brands stay iso5, iso6, av01.
    let (g, _) = aac_copy(&audio_source(2, b"soun", stsd_of(&[mp4a()]), &[], None));
    assert_eq!(&g[..28], b"\0\0\0\x1cftypiso5\0\0\0\0iso5iso6av01");
}

#[test]
fn aac_traf_layout() {
    // The second fragment: mfhd, the video traf of one sample, the audio traf of three samples
    // with its sbgp of three runs; mdat holds the video byte, then the audio bytes.
    let source = aac();
    let (f, _) = aac_copy(&source);
    let moofs: Vec<_> = top(&f).into_iter().filter(|b| b.0 == *b"moof").collect();
    let (_, at, size) = moofs[1];
    let mdat: Vec<u8> = (0..64).map(|i| (i % 251) as u8).collect();
    let sbgp = sbgp_box(&[(1, 1), (1, 0), (1, 1)]);
    let moof_len = 8 + 16 + (64 + 12) + (64 + 3 * 12 + sbgp.len());
    assert_eq!(size, moof_len);
    let audio_traf = bx(
        b"traf",
        &cat(&[
            &fbx(b"tfhd", 0, 0x02_0000, &words(&[2])),
            &fbx(b"tfdt", 1, 0, &1024u64.to_be_bytes()),
            &fbx(
                b"trun",
                0,
                0x701,
                &cat(&[
                    &words(&[3, (moof_len + 8 + 1) as u32]),
                    &words(&[1024, 4, 0, 1024, 5, 0, 1024, 6, 0]),
                ]),
            ),
            &sbgp,
        ]),
    );
    assert_eq!(&f[at + size - audio_traf.len()..at + size], &audio_traf[..]);
    assert_eq!(
        &f[at + size..at + size + 8 + 1 + 15],
        &cat(&[&words(&[8 + 1 + 15]), b"mdat", &[2], &mdat[3..18]])[..]
    );
}

#[test]
fn copied_track_unsupported() {
    let unsupported = |f: &[u8], what| assert_eq!(copy_track(f, 0), Err(Error::Unsupported(what)));
    let src = |stsd: Vec<u8>, extra: &[Vec<u8>]| audio_source(2, b"soun", stsd, extra, None);
    unsupported(
        &audio_source(2, b"text", stsd_of(&[mp4a()]), &[], None),
        "handler",
    );
    unsupported(&src(stsd_of(&[mp4a(), mp4a()]), &[]), "sample entries");
    unsupported(&src(stsd_of(&[]), &[]), "sample entries");
    unsupported(
        &src(stsd_of(&[audio_entry(b"Opus", 0, &[])]), &[]),
        "sample entry",
    );
    // QuickTime sound descriptions without the compression ID of AAC (versions 1 and 2), and a
    // `wave` child in a version 0 entry.
    unsupported(
        &src(stsd_of(&[audio_entry(b"mp4a", 1, &[0; 16])]), &[]),
        "mp4a compression id",
    );
    unsupported(
        &src(stsd_of(&[audio_entry(b"mp4a", 2, &[0; 36])]), &[]),
        "mp4a compression id",
    );
    let wave = bx(b"wave", &cat(&[&bx(b"frma", b"mp4a"), &esds()]));
    unsupported(
        &src(stsd_of(&[audio_entry(b"mp4a", 0, &wave)]), &[]),
        "wave",
    );
    let wave_second = cat(&[&esds(), &wave]);
    unsupported(
        &src(stsd_of(&[audio_entry(b"mp4a", 0, &wave_second)]), &[]),
        "wave",
    );
    for kind in [
        "sdtp", "padb", "stdp", "subs", "stps", "stsh", "saiz", "saio",
    ] {
        let k: [u8; 4] = kind.as_bytes().try_into().unwrap();
        unsupported(&src(stsd_of(&[mp4a()]), &[bx(&k, &[0; 4])]), kind);
    }
    // A traf-level sbgp: the writer's own copy has one per traf.
    let (copy, _) = aac_copy(&aac());
    assert_eq!(
        copy_track(&copy, 1),
        Err(Error::Unsupported("fragment sample groups"))
    );
    // A traf-level sgpd without sbgp, and traf-level saiz and sdtp: a fragmented track whose
    // handler is set to soun after parsing.
    let in_traf = |child: Vec<u8>| {
        let f = frag_file(1, &[trex(1, 1, 10, 4, 0)], move |_, _| {
            moof(&[traf(&[tfhd(1, 0x2_0000, &[]), child.clone()])])
        });
        let mut m = parse(&f);
        m.tracks[0].handler.0 = *b"soun";
        let c = AtomicBool::new(false);
        CopiedTrack::read(
            &m,
            &m.tracks[0],
            Cursor::new(&f[..]),
            &Limits::default(),
            &c,
        )
    };
    assert_eq!(
        in_traf(roll_sgpd()),
        Err(Error::Unsupported("fragment sample groups"))
    );
    for kind in ["saiz", "sdtp"] {
        let k: [u8; 4] = kind.as_bytes().try_into().unwrap();
        assert_eq!(in_traf(bx(&k, &[0; 4])), Err(Error::Unsupported(kind)));
    }
    // A group_description_index past 0xFFFF reads as fragment-local in a traf.
    for index in [0x1_0000, 0x1_0001] {
        unsupported(
            &src(stsd_of(&[mp4a()]), &[sbgp_box(&[(6, index)])]),
            "group index",
        );
    }
    // Edit lists an audio copy does not carry.
    for e in [&[(1, 0), (1, 0)][..], &[(100, -1)], &[(1, -2)]] {
        let f = audio_source(2, b"soun", stsd_of(&[mp4a()]), &[], Some(edts_v0(e)));
        unsupported(&f, "edit list");
    }
    // What is allowed: no sbgp, an entry without children, bytes after the children that are
    // not a box, an index of 0xFFFF.
    let ok = |f: &[u8]| assert!(copy_track(f, 0).is_ok());
    ok(&src(stsd_of(&[mp4a()]), &[]));
    ok(&src(stsd_of(&[audio_entry(b"mp4a", 0, &[])]), &[]));
    ok(&src(
        stsd_of(&[audio_entry(b"mp4a", 0, &cat(&[&esds(), &[0; 4]]))]),
        &[],
    ));
    ok(&src(stsd_of(&[mp4a()]), &[sbgp_box(&[(6, 0xFFFF)])]));
    let two = parse(&movie_two_tracks());
    let c = AtomicBool::new(false);
    let f = movie_two_tracks();
    assert!(
        CopiedTrack::read(
            &two,
            &two.tracks[1],
            Cursor::new(&f[..]),
            &Limits::default(),
            &c
        )
        .is_ok()
    );
}

#[test]
fn copied_track_malformed_sbgp() {
    let bad = Err(Error::Malformed("sbgp"));
    let src = |sbgp: Vec<u8>| audio_source(2, b"soun", stsd_of(&[mp4a()]), &[sbgp], None);
    // More samples than the track has, version 2, a run missing.
    assert_eq!(copy_track(&src(sbgp_box(&[(4, 1), (3, 1)])), 0), bad);
    let v2 = fbx(b"sbgp", 2, 0, &cat(&[b"roll", &words(&[0])]));
    assert_eq!(copy_track(&src(v2), 0), bad);
    let short = fbx(b"sbgp", 0, 0, &cat(&[b"roll", &words(&[2, 1, 1])]));
    assert_eq!(copy_track(&src(short), 0), bad);
}

#[test]
fn copied_track_timescale_0() {
    for edts in [None, Some(edts_v0(&[(100, -1), (120, 0)]))] {
        let mut f = audio_source(2, b"soun", stsd_of(&[mp4a()]), &[], edts);
        let at = find(&f, b"mdhd") + 20;
        f[at..at + 4].fill(0);
        assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("timing")));
    }
}

// ---- meta/mebx and tmcd track copy ----

/// A `mebx` sample entry: one `keys` child with one `keyd` key.
fn mebx_entry() -> Vec<u8> {
    let key = bx(&[0, 0, 0, 1], &bx(b"keyd", b"mdtacom.example.key"));
    bx(b"mebx", &cat(&[&[0; 6], &[0, 1], &bx(b"keys", &key)]))
}

/// A `tmcd` sample entry: reserved word, flags, timescale 30000, frame duration 1001, 30 frames.
fn tmcd_entry() -> Vec<u8> {
    bx(
        b"tmcd",
        &cat(&[&[0; 6], &[0, 1], &words(&[0, 0, 30000, 1001]), &[30, 0]]),
    )
}

/// A QuickTime `gmhd` with `gmin` and, for time code, `tmcd` with `tcmi`.
fn gmhd_box(time_code: bool) -> Vec<u8> {
    let gmin = fbx(
        b"gmin",
        0,
        0,
        &cat(&[&[0, 0x40], &[0x80, 0, 0x80, 0, 0x80, 0], &[0; 4]]),
    );
    let tc = if time_code {
        bx(b"tmcd", &fbx(b"tcmi", 0, 0, &[0; 21]))
    } else {
        Vec::new()
    };
    bx(b"gmhd", &cat(&[&gmin, &tc]))
}

/// As [`audio_source`] for track `id`, with `extra` boxes in `stbl` and `minf_extra` in `minf`.
fn other_source(
    id: u32,
    handler: &[u8; 4],
    stsd: Vec<u8>,
    extra: &[Vec<u8>],
    minf_extra: &[Vec<u8>],
    edts: Option<Vec<u8>>,
) -> Vec<u8> {
    let mut t = Trak::video(id, &[]);
    t.handler = *handler;
    t.timescale = 48000;
    t.stbl = vec![
        stsd,
        stts(&[(5, 1024), (1, 500)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
    ];
    t.stbl.extend_from_slice(extra);
    t.minf_extra = minf_extra.to_vec();
    t.trak_extra.extend(edts);
    mp4(&moov(&[t.build()], &[]), 64)
}

/// `source` (one track of id 2) copied as in [`aac_copy`]: its `trak` is `tkhd`, `mdia`, its
/// `minf` is `mhd` (of type `kind`), `dinf`, `stbl`; `hdlr`, `mhd` and entry are the source's
/// bytes; the samples read back equal the source's.
fn check_copy(source: &[u8], kind: &[u8; 4], mhd: &[u8]) {
    let sm = parse(source);
    let st = &sm.tracks[0];
    let ss = samples(&sm, source);
    let (f, _) = aac_copy(source);
    let m = parse(&f);
    assert_eq!(m.tracks.len(), 2);
    let a = &m.tracks[1];
    assert_eq!((a.id, a.handler.0, a.timescale), (2, st.handler.0, 48000));
    assert_eq!(
        bytes(&f, a.entries[0].range),
        bytes(source, st.entries[0].range)
    );
    let moov = top_box(&f, b"moov")[0];
    let traks: Vec<_> = kids_of(&f, moov)
        .into_iter()
        .filter(|b| b.0 == *b"trak")
        .collect();
    let trak = kids_of(&f, traks[1]);
    assert_eq!(kinds_of(&trak), [*b"tkhd", *b"mdia"]);
    let mdia = kids_of(&f, trak[1]);
    assert_eq!(kinds_of(&mdia), [*b"mdhd", *b"hdlr", *b"minf"]);
    assert_eq!(&f[mdia[1].1..mdia[1].2], bytes(source, st.hdlr));
    let minf = kids_of(&f, mdia[2]);
    assert_eq!(kinds_of(&minf), [*kind, *b"dinf", *b"stbl"]);
    assert_eq!(&f[minf[0].1..minf[0].2], mhd);
    let c = AtomicBool::new(false);
    let got: Vec<Sample> = a
        .samples(Cursor::new(&f[..]), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect();
    assert_eq!(got.len(), 6);
    for (g, s) in got.iter().zip(&ss) {
        assert_eq!((g.dts, g.duration), (s.dts, s.duration));
        assert_eq!(bytes(&f, g.range), bytes(source, s.range));
    }
}

#[test]
fn mebx_round_trip() {
    let gmhd = gmhd_box(false);
    let source = other_source(
        2,
        b"meta",
        stsd_of(&[mebx_entry()]),
        &[],
        std::slice::from_ref(&gmhd),
        None,
    );
    check_copy(&source, b"gmhd", &gmhd);
}

#[test]
fn tmcd_round_trip() {
    let gmhd = gmhd_box(true);
    let source = other_source(
        2,
        b"tmcd",
        stsd_of(&[tmcd_entry()]),
        &[],
        std::slice::from_ref(&gmhd),
        None,
    );
    check_copy(&source, b"gmhd", &gmhd);
}

#[test]
fn meta_with_nmhd_copied() {
    let nmhd = fbx(b"nmhd", 0, 0, &[]);
    let source = other_source(
        2,
        b"meta",
        stsd_of(&[mebx_entry()]),
        &[],
        std::slice::from_ref(&nmhd),
        None,
    );
    check_copy(&source, b"nmhd", &nmhd);
}

#[test]
fn copied_track_kinds_refused() {
    let unsupported = |f: &[u8], what| assert_eq!(copy_track(f, 0), Err(Error::Unsupported(what)));
    let gm = [gmhd_box(false)];
    let meta = |stsd: Vec<u8>, extra: &[Vec<u8>], minf: &[Vec<u8>]| {
        other_source(2, b"meta", stsd, extra, minf, None)
    };
    let mebx = || stsd_of(&[mebx_entry()]);
    assert!(copy_track(&meta(mebx(), &[], &gm), 0).is_ok());
    let m = parse(&meta(mebx(), &[], &gm));
    let t = &m.tracks[0];
    let kinds: Vec<_> = t.other_boxes.iter().map(|(k, _)| k.0).collect();
    let parents: Vec<_> = t.other_parents.iter().map(|p| p.0).collect();
    assert_eq!(kinds, [*b"gmhd"]);
    assert_eq!(parents, [*b"minf"]);
    unsupported(
        &meta(stsd_of(&[bx(b"mett", &[0; 8])]), &[], &gm),
        "track entry",
    );
    unsupported(
        &other_source(2, b"tmcd", stsd_of(&[bx(b"tc64", &[0; 8])]), &[], &gm, None),
        "track entry",
    );
    unsupported(
        &meta(stsd_of(&[mebx_entry(), mebx_entry()]), &[], &gm),
        "track entries",
    );
    unsupported(&meta(stsd_of(&[]), &[], &gm), "track entries");
    unsupported(
        &other_source(2, b"vide", stsd_hvc1(), &[], &gm, None),
        "handler",
    );
    unsupported(
        &audio_source(2, b"soun", stsd_of(&[mp4a(), mp4a()]), &[], None),
        "sample entries",
    );
    // Two media headers, none, and a box that is not on the list.
    let nmhd = fbx(b"nmhd", 0, 0, &[]);
    unsupported(&meta(mebx(), &[], &[gm[0].clone(), nmhd]), "track box");
    unsupported(&meta(mebx(), &[], &[]), "track box");
    let clip = bx(b"clip", &[]);
    unsupported(&meta(mebx(), &[], &[gm[0].clone(), clip]), "track box");
    unsupported(&meta(mebx(), &[bx(b"sdtp", &[0; 4])], &gm), "sdtp");
    // A box on the list in the wrong parent: the media header directly under `trak`, `dinf`
    // under `trak`, `udta` under `mdia`.
    let in_trak =
        |b: Vec<u8>, minf: &[Vec<u8>]| other_source(2, b"meta", mebx(), &[], minf, Some(b));
    unsupported(&in_trak(gm[0].clone(), &[]), "track box");
    unsupported(&in_trak(bx(b"dinf", &[]), &gm), "track box");
    unsupported(&in_trak(bx(b"clip", &[]), &gm), "track box");
    // A media header in `stbl`, beside a correct one in `minf`.
    unsupported(&meta(mebx(), &[fbx(b"nmhd", 0, 0, &[])], &gm), "track box");
    let mut t = Trak::video(2, &[]);
    t.handler = *b"meta";
    t.timescale = 48000;
    t.stbl = vec![
        mebx(),
        stts(&[(5, 1024), (1, 500)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
    ];
    t.minf_extra = gm.to_vec();
    t.mdia_extra = vec![udta_box(&[bx(b"name", b"m")])];
    unsupported(&mp4(&moov(&[t.build()], &[]), 64), "track box");
}

#[test]
fn quicktime_layout_copied() {
    let mut t = Trak::video(2, &[]);
    t.handler = *b"meta";
    t.timescale = 48000;
    t.stbl = vec![
        stsd_of(&[mebx_entry()]),
        stts(&[(5, 1024), (1, 500)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
        roll_sgpd(),
        sbgp_box(&[(4, 1), (2, 0)]),
    ];
    t.minf_extra = vec![gmhd_box(false), hdlr(b"alis"), bx(b"dinf", &[])];
    t.trak_extra = vec![udta_box(&[bx(b"name", b"m")]), meta_box(1), uuid_box(2)];
    let source = mp4(&moov(&[t.build()], &[]), 64);
    copy_track(&source, 0).unwrap();
}

#[test]
fn unknown_traf_box() {
    let mut t = Trak::video(1, &[stts(&[]), stsc(&[]), stsz(&[]), stco(&[])]);
    t.handler = *b"meta";
    t.stbl[0] = stsd_of(&[mebx_entry()]);
    t.minf_extra = vec![gmhd_box(false)];
    let m = moov(&[t.build()], &[bx(b"mvex", &trex(1, 1, 10, 4, 0))]);
    let source = |kind| {
        let moof = moof(&[traf(&[tfhd(1, 0x2_0000, &[]), bx(kind, &[0; 4])])]);
        cat(&[
            &bx(b"ftyp", b"isom\0\0\0\0isom"),
            &m,
            &moof,
            &bx(b"mdat", &[0; 8]),
        ])
    };
    let unknown = source(b"abcd");
    let parents: Vec<_> = parse(&unknown).tracks[0]
        .other_parents
        .iter()
        .map(|p| p.0)
        .collect();
    assert!(parents.contains(b"traf"));
    assert_eq!(
        copy_track(&unknown, 0),
        Err(Error::Unsupported("track box"))
    );
    // Padding is dropped.
    assert!(copy_track(&source(b"free"), 0).is_ok());
}

#[test]
fn copied_tracks_keep_order() {
    let tc = other_source(
        3,
        b"tmcd",
        stsd_of(&[tmcd_entry()]),
        &[],
        &[gmhd_box(true)],
        None,
    );
    let me = other_source(
        2,
        b"meta",
        stsd_of(&[mebx_entry()]),
        &[],
        &[gmhd_box(false)],
        None,
    );
    let copies = [copy_track(&tc, 0).unwrap(), copy_track(&me, 0).unwrap()];
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &copies;
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &Limits::default(), &c).unwrap();
    for (from, to) in [(0, 3), (3, 6)] {
        w.push(1, ws(20, KEY), &[1]).unwrap();
        for (id, source) in [(3, &tc), (2, &me)] {
            let ss = samples(&parse(source), source);
            for smp in &ss[from..to] {
                let data = bytes(source, smp.range);
                w.push(id, WriteSample::copy(smp), data).unwrap();
            }
        }
        if from == 0 {
            w.cut().unwrap();
        }
    }
    let (head, body) = w.finish().unwrap();
    let f = cat(&[&head, &body]);
    let m = parse(&f);
    let ids: Vec<u32> = m.tracks.iter().map(|t| t.id).collect();
    assert_eq!(ids, [1, 3, 2]);
    let trex: Vec<u32> = f
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == b"trex")
        .map(|(i, _)| u32_at(&f, i + 8))
        .collect();
    assert_eq!(trex, [1, 3, 2]);
    let moofs: Vec<_> = top_box(&f, b"moof");
    assert_eq!(moofs.len(), 2);
    for moof in moofs {
        let ids: Vec<u32> = kids_of(&f, moof)
            .into_iter()
            .filter(|b| b.0 == *b"traf")
            .map(|t| u32_at(&f, kids_of(&f, t)[0].1 + 12))
            .collect();
        assert_eq!(ids, [1, 3, 2]);
    }
}

/// One `tmcd` (or `mebx`) track, as [`timed_track`].
fn timed_source(
    tmcd: bool,
    mvhd_ts: u32,
    ts: u32,
    runs: &[(u32, u32)],
    edits: &[(u32, i32)],
) -> Vec<u8> {
    let (handler, entry, gmhd) = if tmcd {
        (b"tmcd", tmcd_entry(), gmhd_box(true))
    } else {
        (b"meta", mebx_entry(), gmhd_box(false))
    };
    timed_track(handler, entry, vec![gmhd], [mvhd_ts, ts], runs, edits)
}

/// One AAC track, as [`timed_track`].
fn timed_audio(mvhd_ts: u32, ts: u32, runs: &[(u32, u32)], edits: &[(u32, i32)]) -> Vec<u8> {
    timed_track(b"soun", mp4a(), Vec::new(), [mvhd_ts, ts], runs, edits)
}

/// One track of id 2 and timescale `ts` under an `mvhd` timescale `mvhd_ts`, with `minf_extra`
/// in `minf`: one 1-byte sample per tick count in the `stts` `runs`, and an `edts` of `edits`
/// when not empty.
fn timed_track(
    handler: &[u8; 4],
    entry: Vec<u8>,
    minf_extra: Vec<Vec<u8>>,
    [mvhd_ts, ts]: [u32; 2],
    runs: &[(u32, u32)],
    edits: &[(u32, i32)],
) -> Vec<u8> {
    let n: u32 = runs.iter().map(|r| r.0).sum();
    let chunks: &[u32] = if n > 0 { &[MDAT0] } else { &[] };
    let mut t = Trak::video(2, &[]);
    t.handler = *handler;
    t.timescale = ts;
    t.stbl = vec![
        stsd_of(&[entry]),
        stts(runs),
        stsc(&[(1, n, 1)]),
        stsz(&vec![1; n as usize]),
        stco(chunks),
    ];
    t.minf_extra = minf_extra;
    if !edits.is_empty() {
        t.trak_extra.push(edts_v0(edits));
    }
    let moov = bx(b"moov", &cat(&[&mvhd(mvhd_ts, 5000), &t.build()]));
    mp4(&moov, 64)
}

/// `source` (a track of id 2, `mvhd` timescale 600) copied next to one video sample of 20
/// ticks, all its samples in the one fragment: the file and its movie.
fn timed_copy(source: &[u8]) -> (Vec<u8>, Movie) {
    let ss = samples(&parse(source), source);
    let copy = [copy_track(source, 0).unwrap()];
    let s = src(600, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &copy;
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(Vec::new(), &sp, &Limits::default(), &c).unwrap();
    w.push(1, ws(20, KEY), &[1]).unwrap();
    push_audio(&mut w, source, &ss);
    let (head, body) = w.finish().unwrap();
    let f = cat(&[&head, &body]);
    let m = parse(&f);
    (f, m)
}

/// The `tkhd` duration (version 0) of the `trak` at `index` in `moov`.
fn tkhd_duration(f: &[u8], index: usize) -> u32 {
    let moov = top_box(f, b"moov")[0];
    let traks: Vec<_> = kids_of(f, moov)
        .into_iter()
        .filter(|b| b.0 == *b"trak")
        .collect();
    u32_at(f, kids_of(f, traks[index])[0].1 + 28)
}

#[test]
fn tmcd_edit_shorter_than_media() {
    let source = timed_source(true, 600, 600, &[(1, 6000)], &[(3000, 0)]);
    let (f, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(3000, 0)]);
    assert_eq!(tkhd_duration(&f, 1), 3000);
    assert_eq!(m.duration, 3000);
}

#[test]
fn mebx_edit_equal_to_media() {
    let source = timed_source(false, 600, 600, &[(2, 600)], &[(1200, 0)]);
    let (_, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(1200, 0)]);
}

#[test]
fn tmcd_one_tick_under_long_edit() {
    let source = timed_source(true, 600, 30000, &[(1, 1)], &[(6000, 0)]);
    assert_eq!(copy_track(&source, 0), Err(Error::Unsupported("edit list")));
}

#[test]
fn mebx_2s_under_10s() {
    let source = timed_source(false, 600, 600, &[(2, 600)], &[(6000, 0)]);
    assert_eq!(copy_track(&source, 0), Err(Error::Unsupported("edit list")));
}

#[test]
fn edit_rounded_up_accepted() {
    // 1001 ticks at 1000 are 600.6 ticks at 600: an edit of 601 is the media rounded up.
    let source = timed_source(true, 600, 1000, &[(1, 1001)], &[(601, 0)]);
    let (_, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(601, 0)]);
}

#[test]
fn empty_edit_added() {
    let source = timed_source(true, 600, 600, &[(2, 600)], &[(100, -1), (1200, 0)]);
    let (f, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(100, -1), edit(1200, 0)]);
    assert_eq!(tkhd_duration(&f, 1), 1300);
    assert_eq!(m.duration, 1300);
    // The lead of 100 ticks is the empty edit, not in the decode times.
    let c = AtomicBool::new(false);
    let first = m.tracks[1]
        .samples(Cursor::new(&f[..]), &Limits::default(), &c)
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(first.dts, 0);
}

#[test]
fn seg_0_stays_0() {
    let source = timed_source(true, 600, 600, &[(2, 600)], &[(0, 0)]);
    let (_, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(0, 0)]);
}

#[test]
fn audio_edit_keeps_length() {
    // The numbers of a phone file: 143360 ticks of media after the priming are 1950.5 ticks at
    // 600, under an edit of 1920.
    let source = timed_audio(600, 44100, &[(2, 72704)], &[(1920, 2048)]);
    let (f, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(1920, 2048)]);
    assert_eq!(tkhd_duration(&f, 1), 1920);
    assert_eq!(m.duration, 1920);
    // An edit of 1951 is the media rounded up; 1952 is longer than the media.
    let source = timed_audio(600, 44100, &[(2, 72704)], &[(1951, 2048)]);
    let (_, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(1951, 2048)]);
    let source = timed_audio(600, 44100, &[(2, 72704)], &[(1952, 2048)]);
    assert_eq!(copy_track(&source, 0), Err(Error::Unsupported("edit list")));
    // 0 stays 0: the run to the end of the media.
    let source = timed_audio(600, 44100, &[(2, 72704)], &[(0, 2048)]);
    let (f, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].edits, [edit(0, 2048)]);
    assert_eq!(tkhd_duration(&f, 1), 1951);
}

#[test]
fn audio_track_boxes() {
    let smhd = || fbx(b"smhd", 0, 0, &[0; 4]);
    // `stbl`, `minf`, `mdia` and `trak` children.
    let copy = |[stbl, minf, mdia, trak]: [Vec<Vec<u8>>; 4]| {
        let mut t = Trak::video(2, &[]);
        t.handler = *b"soun";
        t.timescale = 48000;
        t.stbl = vec![
            stsd_of(&[mp4a()]),
            stts(&[(5, 1024), (1, 500)]),
            stsc(&[(1, 6, 1)]),
            stsz(&AUDIO_SIZES),
            stco(&[MDAT0]),
        ];
        t.stbl.extend(stbl);
        t.minf_extra = minf;
        t.mdia_extra = mdia;
        t.trak_extra = trak;
        copy_track(&mp4(&moov(&[t.build()], &[]), 64), 0).map(|_| ())
    };
    let none = Vec::new;
    let udta = || udta_box(&[bx(b"name", b"m")]);
    let tref = tref_box(&[(b"cdsc", words(&[0]))]);
    let all = [
        vec![roll_sgpd(), sbgp_box(&[(6, 1)])],
        vec![smhd(), hdlr(b"alis"), bx(b"dinf", &[])],
        none(),
        vec![udta(), meta_box(1), uuid_box(2), tref],
    ];
    assert_eq!(copy(all), Ok(()));
    let refused = Err(Error::Unsupported("track box"));
    // A listed box in another parent.
    assert_eq!(copy([none(), none(), vec![udta()], none()]), refused);
    assert_eq!(copy([none(), none(), none(), vec![smhd()]]), refused);
    assert_eq!(copy([none(), none(), none(), vec![roll_sgpd()]]), refused);
    // Two media headers, the one of another kind of track, a box that is not listed.
    assert_eq!(
        copy([none(), vec![smhd(), smhd()], none(), none()]),
        refused
    );
    assert_eq!(
        copy([none(), vec![gmhd_box(false)], none(), none()]),
        refused
    );
    // The padding boxes hold nothing: dropped at every level.
    let padding = || vec![bx(b"free", &[0; 8]), bx(b"skip", &[]), bx(b"wide", &[])];
    let padded = [padding(), padding(), padding(), padding()];
    assert_eq!(copy(padded), Ok(()));
    let elng = fbx(b"elng", 0, 0, b"en\0");
    assert_eq!(copy([none(), none(), vec![elng], none()]), refused);
}

#[test]
fn quicktime_entry_rewritten() {
    let wave = bx(b"wave", &cat(&[&bx(b"frma", b"mp4a"), &esds()]));
    let mut v1 = audio_entry(b"mp4a", 1, &cat(&[&[0; 16], &wave]));
    v1[28..30].copy_from_slice(&[0xFF, 0xFE]);
    let runs = [(2, 1024)];
    let source = timed_track(b"soun", v1, Vec::new(), [600, 48000], &runs, &[]);
    let track = copy_track(&source, 0).unwrap();
    assert_eq!(track.entry(), mp4a());
    let (f, m) = timed_copy(&source);
    assert_eq!(bytes(&f, m.tracks[1].entries[0].range), mp4a());
}

#[test]
fn audio_balance_copied() {
    let source = |smhd| {
        let runs = [(2, 1024)];
        timed_track(b"soun", mp4a(), vec![smhd], [600, 48000], &runs, &[])
    };
    // Half left: -0.5 in 8.8.
    let smhd = fbx(b"smhd", 0, 0, &[0xFF, 0x80, 0, 0]);
    let (f, _) = timed_copy(&source(smhd.clone()));
    assert!(f.windows(16).any(|w| w == smhd));
    let short = source(fbx(b"smhd", 0, 0, &[0; 2]));
    assert_eq!(copy_track(&short, 0), Err(Error::Malformed("smhd")));
}

#[test]
fn empty_track_copied() {
    let source = timed_source(true, 600, 600, &[], &[]);
    let (_, m) = timed_copy(&source);
    assert_eq!(m.tracks[1].sample_count, 0);
    assert!(m.tracks[1].edits.is_empty());
}

#[test]
fn empty_track_under_edit() {
    let source = timed_source(true, 600, 600, &[], &[(600, 0)]);
    assert_eq!(copy_track(&source, 0), Err(Error::Unsupported("edit list")));
}

// ---- tref ----

/// A `tref` box of `children` as given (whole boxes or not).
fn tref_raw(children: &[u8]) -> Vec<u8> {
    bx(b"tref", children)
}

/// A `tref` with one child per (reference type, track ids).
fn tref_box(children: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let kids: Vec<Vec<u8>> = children.iter().map(|(k, ids)| bx(k, ids)).collect();
    tref_raw(&kids.concat())
}

/// Tracks 1 (video, one sample), 2 (`meta`, with an `edts` of one edit of 0) and 3 (`tmcd`),
/// with `trefs[i]` (none when empty) as the last boxes of track `i + 1`.
fn tref_source(trefs: [&[u8]; 3]) -> Vec<u8> {
    let video = [
        stts(&[(1, 100)]),
        stsc(&[(1, 1, 1)]),
        stsz(&[4]),
        stco(&[MDAT0]),
    ];
    let timed = |id: u32, handler: &[u8; 4], entry: Vec<u8>| {
        let mut t = Trak::video(id, &[]);
        t.handler = *handler;
        t.timescale = 600;
        t.stbl = vec![
            stsd_of(&[entry]),
            stts(&[(2, 100)]),
            stsc(&[(1, 2, 1)]),
            stsz(&[1, 1]),
            stco(&[MDAT0 + 8]),
        ];
        t.minf_extra.push(gmhd_box(false));
        t
    };
    let mut v = Trak::video(1, &video);
    let mut m = timed(2, b"meta", mebx_entry());
    m.trak_extra.push(edts_v0(&[(0, 0)]));
    let mut t = timed(3, b"tmcd", tmcd_entry());
    for (trak, tref) in [&mut v, &mut m, &mut t].into_iter().zip(trefs) {
        if !tref.is_empty() {
            trak.trak_extra.push(tref.to_vec());
        }
    }
    mp4(&moov(&[v.build(), m.build(), t.build()], &[]), 64)
}

/// `source` (as [`tref_source`]) with its raw head, its tracks `copy` (indexes) copied next to
/// one video sample of id 1.
fn tref_copy(source: &[u8], copy: &[usize]) -> Result<Vec<u8>, Error> {
    let sm = parse(source);
    let c = AtomicBool::new(false);
    let d = Limits::default();
    let raw = RawHead::read(&sm, Cursor::new(source), &d, &c)?;
    let copies: Vec<CopiedTrack> = copy
        .iter()
        .map(|&i| copy_track(source, i).unwrap())
        .collect();
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &copies;
    sp.raw = Some(&raw);
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c)?;
    w.push(1, ws(20, KEY), &[1]).unwrap();
    let (head, body) = w.finish()?;
    Ok(cat(&[&head, &body]))
}

/// The children of each `trak` of `moov`: type, start, end.
fn trak_kids(f: &[u8]) -> Vec<Vec<([u8; 4], usize, usize)>> {
    let moov = top_box(f, b"moov")[0];
    kids_of(f, moov)
        .into_iter()
        .filter(|b| b.0 == *b"trak")
        .map(|t| kids_of(f, t))
        .collect()
}

#[test]
fn tref_copied_before_mdia() {
    let video = tref_box(&[(b"tmcd", words(&[3]))]);
    let meta = tref_box(&[(b"cdsc", words(&[1]))]);
    let source = tref_source([&video[..], &meta[..], &[]]);
    let f = tref_copy(&source, &[1, 2]).unwrap();
    let traks = trak_kids(&f);
    assert_eq!(kinds_of(&traks[0]), [*b"tkhd", *b"tref", *b"mdia"]);
    let edts = [*b"tkhd", *b"edts", *b"tref", *b"mdia"];
    assert_eq!(kinds_of(&traks[1]), edts);
    assert_eq!(kinds_of(&traks[2]), [*b"tkhd", *b"mdia"]);
    assert_eq!(&f[traks[0][1].1..traks[0][1].2], &video[..]);
    assert_eq!(&f[traks[1][2].1..traks[1][2].2], &meta[..]);
}

#[test]
fn tref_zero_id_copied() {
    let meta = tref_box(&[(b"cdsc", words(&[0]))]);
    let source = tref_source([&[], &meta[..], &[]]);
    let f = tref_copy(&source, &[1]).unwrap();
    let traks = trak_kids(&f);
    assert_eq!(&f[traks[1][2].1..traks[1][2].2], &meta[..]);
}

#[test]
fn tref_errors() {
    let err = |tref: Vec<u8>| tref_copy(&tref_source([&tref[..], &[], &[]]), &[]);
    let one = tref_box(&[(b"cdsc", words(&[2]))]);
    assert_eq!(err(cat(&[&one, &one])), Err(Error::Unsupported("tref")));
    let nine = tref_box(&[(b"cdsc", words(&[9]))]);
    assert_eq!(err(nine), Err(Error::Unsupported("tref id")));
    let bad = Err(Error::Malformed("tref"));
    // A child of size 0 and 1, of size 10 (the payload is not whole ids) and past the box end.
    for size in [0, 1, 10, 100] {
        let child = cat(&[&words(&[size]), b"cdsc", &words(&[2])]);
        assert_eq!(err(tref_raw(&child)), bad);
    }
}

#[test]
fn tref_names_dropped_track() {
    let video = tref_box(&[(b"tmcd", words(&[3]))]);
    let source = tref_source([&video[..], &[], &[]]);
    assert_eq!(tref_copy(&source, &[1]), Err(Error::Malformed("tref id")));
    assert!(tref_copy(&source, &[1, 2]).is_ok());
}

#[test]
fn tref_long_list() {
    let long = |first: u32| {
        let mut ids = vec![first];
        ids.resize(5000, 1);
        let tref = tref_box(&[(b"cdsc", words(&ids))]);
        tref_source([&tref[..], &[], &[]])
    };
    // An unknown id first in a long list is refused, by the read (9) and by the writer (2 is a
    // track of the source that is not written).
    assert_eq!(tref_copy(&long(9), &[]), Err(Error::Unsupported("tref id")));
    assert_eq!(tref_copy(&long(2), &[]), Err(Error::Malformed("tref id")));
    assert!(tref_copy(&long(1), &[]).is_ok());
    // A flag cancelled before the call stops the read (at its first check, not in the id loop).
    let source = long(1);
    let sm = parse(&source);
    let d = Limits::default();
    let c = AtomicBool::new(true);
    assert_eq!(
        RawHead::read(&sm, Cursor::new(&source[..]), &d, &c),
        Err(Error::Cancelled)
    );
}

#[test]
fn audio_writer_errors() {
    let s = src(1000, 600);
    let audio = [copy_track(&aac(), 0).unwrap()];
    let c = AtomicBool::new(false);
    let l = Limits::default();
    // Track ids: equal to the video's, or twice the same.
    let same_as_video =
        [copy_track(&audio_source(1, b"soun", stsd_of(&[mp4a()]), &[], None), 0).unwrap()];
    let mut sp = spec(&s, &[], 0);
    sp.audio = &same_as_video;
    assert_eq!(
        MovieWriter::new(Vec::new(), &sp, &l, &c).err(),
        Some(Error::Malformed("track id"))
    );
    let twice = [audio[0].clone(), audio[0].clone()];
    sp.audio = &twice;
    assert_eq!(
        MovieWriter::new(Vec::new(), &sp, &l, &c).err(),
        Some(Error::Malformed("track id"))
    );

    sp.audio = &audio;
    let fresh = || {
        let mut w = MovieWriter::new(Vec::new(), &sp, &l, &c).unwrap();
        w.push(1, ws(20, KEY), &[1]).unwrap();
        w
    };
    let a = |cto| WriteSample {
        duration: 1024,
        cto,
        flags: 0,
    };
    assert_eq!(
        fresh().push(3, a(0), &[1]),
        Err(Error::Malformed("track id"))
    );
    assert_eq!(fresh().push(2, a(0), &[]), Err(Error::Malformed("sample")));
    assert_eq!(
        fresh().push(2, a(5), &[1]),
        Err(Error::Unsupported("composition offset"))
    );
    // Audio after the last video fragment with no video sample of its own.
    let mut w = fresh();
    w.cut().unwrap();
    w.push(2, a(0), &[1]).unwrap();
    assert_eq!(w.finish().err(), Some(Error::Malformed("fragment")));
    // Audio only in a fragment: cut refuses it too.
    let mut w = fresh();
    w.cut().unwrap();
    w.push(2, a(0), &[1]).unwrap();
    assert_eq!(w.cut(), Err(Error::Malformed("fragment")));
}

#[test]
fn write_sample_copy() {
    let s = Sample {
        number: 1,
        range: Extent::default(),
        dts: 0,
        duration: 1024,
        cto: 0,
        sync: true,
        entry: 1,
        flags: None,
    };
    assert_eq!(WriteSample::copy(&s), ws(1024, 0));
    let not_sync = Sample { sync: false, ..s };
    assert_eq!(WriteSample::copy(&not_sync), ws(1024, 0x0001_0000));
    let frag = Sample {
        flags: Some(0x0200_0000),
        cto: -3,
        ..s
    };
    assert_eq!(
        WriteSample::copy(&frag),
        WriteSample {
            duration: 1024,
            cto: -3,
            flags: 0x0200_0000
        }
    );
}

// ---- raw boxes and the track aperture ----

fn uuid_box(tag: u8) -> Vec<u8> {
    bx(b"uuid", &cat(&[&[0x11; 16], &[tag; 5]]))
}

fn meta_box(tag: u8) -> Vec<u8> {
    fbx(b"meta", 0, 0, &cat(&[&hdlr(b"mdir"), &bx(b"free", &[tag])]))
}

fn udta_box(children: &[Vec<u8>]) -> Vec<u8> {
    bx(b"udta", &children.concat())
}

/// A `clef`, `prof` or `enof`: version, flags, 16.16 width and height.
fn aperture(kind: &[u8; 4], version: u8, flags: u32, w: u32, h: u32) -> Vec<u8> {
    fbx(kind, version, flags, &words(&[w, h]))
}

fn tapt_box(children: &[Vec<u8>]) -> Vec<u8> {
    bx(b"tapt", &children.concat())
}

/// A video track (id 1, `video_extra` after its `mdia`) and an AAC track (id 2, `audio_extra`
/// after its `mdia`), a `moov` `udta` with a `meta` inside, a `moov` `meta` and `uuid`, then a
/// top-level `uuid` and `udta` after `moov` (the `udta` ends the file).
fn raw_source(video_extra: &[Vec<u8>], audio_extra: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Trak::video(
        1,
        &[
            stts(&[(1, 100)]),
            stsc(&[(1, 1, 1)]),
            stsz(&[4]),
            stco(&[MDAT0]),
        ],
    );
    v.trak_extra = video_extra.to_vec();
    let mut a = Trak::video(2, &[]);
    a.handler = *b"soun";
    a.timescale = 48000;
    a.stbl = vec![
        stsd_of(&[mp4a()]),
        stts(&[(5, 1024), (1, 500)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
    ];
    a.trak_extra = audio_extra.to_vec();
    let moov = moov(
        &[v.build(), a.build()],
        &[
            udta_box(&[meta_box(1), bx(b"name", b"m")]),
            meta_box(2),
            uuid_box(2),
        ],
    );
    cat(&[
        &mp4(&moov, 64),
        &uuid_box(1),
        &udta_box(&[bx(b"name", b"t")]),
    ])
}

fn raw_default() -> Vec<u8> {
    raw_source(
        &[udta_box(&[bx(b"name", b"v")]), uuid_box(4)],
        &[udta_box(&[bx(b"name", b"a")]), uuid_box(3)],
    )
}

/// `source` copied with its raw boxes and the audio track: a fragment of the video sample
/// `[1, 2]` and three audio samples, then one of `[3]` and the other three.
fn raw_copy(source: &[u8], tapt: Option<TrackAperture>) -> (Vec<u8>, usize) {
    let sm = parse(source);
    let c = AtomicBool::new(false);
    let d = Limits::default();
    let raw = RawHead::read(&sm, Cursor::new(source), &d, &c).unwrap();
    let audio = [copy_track(source, 1).unwrap()];
    let ss: Vec<Sample> = sm.tracks[1]
        .samples(Cursor::new(source), &d, &c)
        .map(Result::unwrap)
        .collect();
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &audio;
    sp.raw = Some(&raw);
    sp.video.tapt = tapt;
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c).unwrap();
    w.push(1, ws(20, KEY), &[1, 2]).unwrap();
    push_audio(&mut w, source, &ss[..3]);
    w.cut().unwrap();
    w.push(1, ws(20, KEY), &[3]).unwrap();
    push_audio(&mut w, source, &ss[3..]);
    let (head, body) = w.finish().unwrap();
    (cat(&[&head, &body]), head.len())
}

/// The raw boxes of one level as the reader lists them: type, inside a `udta`, bytes.
fn raw_list(f: &[u8], r: &RawBoxes) -> Vec<(&'static str, bool, Vec<u8>)> {
    let mut v = Vec::new();
    for e in &r.udta {
        v.push(("udta", false, bytes(f, *e).to_vec()));
    }
    for m in &r.meta {
        v.push(("meta", m.in_udta, bytes(f, m.whole).to_vec()));
    }
    for e in &r.uuid {
        v.push(("uuid", false, bytes(f, *e).to_vec()));
    }
    v
}

/// The boxes in `f[start..end]`: type, start, end.
fn kids(f: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut v = Vec::new();
    let mut at = start;
    while at < end {
        let next = at + u32_at(f, at) as usize;
        v.push((f[at + 4..at + 8].try_into().unwrap(), at, next));
        at = next;
    }
    assert_eq!(at, end);
    v
}

fn kinds_of(v: &[([u8; 4], usize, usize)]) -> Vec<[u8; 4]> {
    v.iter().map(|(k, _, _)| *k).collect()
}

/// The children of the box at `(start, end)` (a plain box: 8-byte header).
fn kids_of(f: &[u8], b: ([u8; 4], usize, usize)) -> Vec<([u8; 4], usize, usize)> {
    kids(f, b.1 + 8, b.2)
}

/// The top-level boxes of type `kind`: type, start, end (not size, as [`top`] gives).
fn top_box(f: &[u8], kind: &[u8; 4]) -> Vec<([u8; 4], usize, usize)> {
    let mut v = kids(f, 0, f.len());
    v.retain(|b| b.0 == *kind);
    v
}

#[test]
fn raw_boxes_copied_in_place() {
    let source = raw_default();
    let sm = parse(&source);
    let (f, head_len) = raw_copy(&source, None);
    let m = parse(&f);

    // Every raw box, by path, byte for byte; the meta inside the moov udta is listed once.
    let levels = [
        (&sm.top, &m.top, (1, 0, 1)),
        (&sm.moov, &m.moov, (1, 2, 1)),
        (
            &sm.track(1).unwrap().raw,
            &m.track(1).unwrap().raw,
            (1, 0, 1),
        ),
        (
            &sm.track(2).unwrap().raw,
            &m.track(2).unwrap().raw,
            (1, 0, 1),
        ),
    ];
    for (a, b, (udta, meta, uuid)) in levels {
        assert_eq!(
            (a.udta.len(), a.meta.len(), a.uuid.len()),
            (udta, meta, uuid)
        );
        assert_eq!(raw_list(&f, b), raw_list(&source, a));
    }
    let in_udta: Vec<bool> = m.moov.meta.iter().map(|x| x.in_udta).collect();
    assert_eq!(in_udta, [true, false]);
    let udta = m.moov.udta[0];
    let inner = m.moov.meta[0].whole;
    assert!(inner.offset > udta.offset && inner.end() < udta.end());

    // Places: top level between ftyp and moov, moov level after mvex, trak level after mdia.
    let t = kids(&f, 0, f.len());
    assert_eq!(
        kinds_of(&t),
        [
            *b"ftyp", *b"uuid", *b"udta", *b"moov", *b"sidx", *b"moof", *b"mdat", *b"moof",
            *b"mdat"
        ]
    );
    let moov = kids_of(&f, t[3]);
    assert_eq!(
        kinds_of(&moov),
        [
            *b"mvhd", *b"trak", *b"trak", *b"mvex", *b"udta", *b"meta", *b"uuid"
        ]
    );
    for trak in [moov[1], moov[2]] {
        assert_eq!(
            kinds_of(&kids_of(&f, trak)),
            [*b"tkhd", *b"mdia", *b"udta", *b"uuid"]
        );
    }

    // The offsets after the added bytes: sidx ends the head and covers the body, the samples
    // read back.
    let x = sidx_of(&m, &f, head_len);
    assert_eq!(x.first_offset, 0);
    let covered: usize = x.refs.iter().map(|r| r.0 as usize).sum();
    assert_eq!(head_len + covered, f.len());
    assert_eq!(t[5].1, head_len);
    let v: Vec<&[u8]> = samples(&m, &f).iter().map(|s| bytes(&f, s.range)).collect();
    assert_eq!(v, [&[1u8, 2][..], &[3u8][..]]);
    let c = AtomicBool::new(false);
    let d = Limits::default();
    let read = |mm: &Movie, ff: &[u8]| -> Vec<Vec<u8>> {
        mm.track(2)
            .unwrap()
            .samples(Cursor::new(ff), &d, &c)
            .map(|s| bytes(ff, s.unwrap().range).to_vec())
            .collect()
    };
    assert_eq!(read(&m, &f), read(&sm, &source));
    assert_eq!(read(&m, &f).len(), 6);
}

#[test]
fn raw_head_errors_limits_cancel() {
    let source = raw_default();
    let sm = parse(&source);
    let c = AtomicBool::new(false);
    let d = Limits::default();
    // The top-level udta ends the file: one byte less puts it past the end.
    let short = &source[..source.len() - 1];
    assert_eq!(
        RawHead::read(&sm, Cursor::new(short), &d, &c),
        Err(Error::Truncated)
    );
    // max_alloc: every copied byte is charged.
    let levels = [&sm.top, &sm.moov, &sm.tracks[0].raw, &sm.tracks[1].raw];
    let total: usize = levels
        .iter()
        .flat_map(|r| raw_list(&source, r))
        .filter(|(_, in_udta, _)| !in_udta)
        .map(|(_, _, b)| b.len())
        .sum();
    let tight = Limits {
        max_alloc: total - 1,
        ..Limits::default()
    };
    assert_eq!(
        RawHead::read(&sm, Cursor::new(&source[..]), &tight, &c),
        Err(Error::LimitExceeded(Limit::Alloc))
    );
    assert!(RawHead::read(&sm, Cursor::new(&source[..]), &d, &c).is_ok());
    c.store(true, Ordering::Relaxed);
    assert_eq!(
        RawHead::read(&sm, Cursor::new(&source[..]), &d, &c),
        Err(Error::Cancelled)
    );
}

#[test]
fn raw_box_of_size_0_gets_its_size() {
    // The top-level udta ends the source; with size 0 it runs to the end of the file. Before
    // moov in the copy it carries its real size.
    let mut source = raw_default();
    let tail = udta_box(&[bx(b"name", b"t")]);
    let at = source.len() - tail.len();
    assert_eq!(source[at..], tail[..]);
    source[at..at + 4].fill(0);
    let (f, _) = raw_copy(&source, None);
    let m = parse(&f);
    assert_eq!(raw_list(&f, &m.top)[0], ("udta", false, tail));
    assert_eq!(kinds_of(&kids(&f, 0, f.len()))[3], *b"moov");
}

/// The `tapt` of track 1 of a source with `tapt` boxes after the video `mdia`.
fn aperture_of(video_extra: &[Vec<u8>]) -> Result<Option<TrackAperture>, Error> {
    let f = raw_source(video_extra, &[]);
    TrackAperture::read(parse(&f).track(1).unwrap())
}

/// The `tapt` of the video track of a copy of a source with `tapt`, scaled from 1920x1080 to
/// `new`: the whole box read back, and the children of the written `trak`.
fn tapt_copy(tapt: &[u8], new: (u32, u32)) -> (Vec<u8>, Vec<[u8; 4]>) {
    let source = raw_source(&[tapt.to_vec()], &[]);
    let t = TrackAperture::read(parse(&source).track(1).unwrap())
        .unwrap()
        .unwrap()
        .scaled((1920, 1080), new)
        .unwrap();
    let (f, _) = raw_copy(&source, Some(t));
    let m = parse(&f);
    let raw = &m.track(1).unwrap().raw;
    assert_eq!(raw.tapt.len(), 1);
    let top = kids(&f, 0, f.len());
    let moov = kids_of(&f, *top.iter().find(|k| k.0 == *b"moov").unwrap());
    (
        bytes(&f, raw.tapt[0].whole).to_vec(),
        kinds_of(&kids_of(&f, moov[1])),
    )
}

#[test]
fn tapt_unscaled_and_scaled() {
    // In source order (enof first), each child with its version and flags.
    let src_tapt = |w: [u32; 3], h: [u32; 3]| {
        tapt_box(&[
            aperture(b"enof", 1, 5, w[0], h[0]),
            aperture(b"clef", 0, 0, w[1], h[1]),
            aperture(b"prof", 0, 2, w[2], h[2]),
        ])
    };
    // enof 3 x 1 (in 1/65536), clef 1920.0 x 1080.0, prof 1916.0 x 1080.0.
    let source = src_tapt([3, 1920 << 16, 1916 << 16], [1, 1080 << 16, 1080 << 16]);

    // Unscaled: the source box byte for byte, right after tkhd.
    let (b, trak) = tapt_copy(&source, (1920, 1080));
    assert_eq!(b, source);
    assert_eq!(trak, [*b"tkhd", *b"tapt", *b"mdia"]);

    // 1920x1080 -> 1280x720, v' = (2 * v * new + src) / (2 * src):
    // enof w (2*3*1280 + 1920) / 3840 = 9600 / 3840 = 2 (exactly 2.0),
    //      h (2*1*720 + 1080) / 2160 = 2520 / 2160 = 1 (0.667 rounded);
    // clef 1920.0 x 1080.0 -> 1280.0 x 720.0;
    // prof w 1916.0 = 0x077C0000 = 125566976: (2*125566976*1280 + 1920) / 3840
    //      = 321451460480 / 3840 = 83711317 (83711317.33 rounded) = 0x04FD5555, 1277.333.
    let (b, _) = tapt_copy(&source, (1280, 720));
    assert_eq!(
        b,
        src_tapt([2, 1280 << 16, 0x04FD_5555], [1, 720 << 16, 720 << 16])
    );

    // 1920x1080 -> 960x540, halves: enof w (2*3*960 + 1920) / 3840 = 7680 / 3840 = 2 (1.5 up),
    // h (2*1*540 + 1080) / 2160 = 1 (0.5 up); clef 960.0 x 540.0; prof 958.0 x 540.0.
    let (b, _) = tapt_copy(&source, (960, 540));
    assert_eq!(
        b,
        src_tapt([2, 960 << 16, 958 << 16], [1, 540 << 16, 540 << 16])
    );
}

#[test]
fn tapt_errors() {
    let no = Err(Error::Unsupported("tapt"));
    let bad = Err(Error::Malformed("tapt"));
    let clef = aperture(b"clef", 0, 0, 64 << 16, 48 << 16);
    assert_eq!(aperture_of(&[]), Ok(None));
    assert!(matches!(
        aperture_of(&[tapt_box(std::slice::from_ref(&clef))]),
        Ok(Some(_))
    ));
    // Another child, a child twice, two tapt boxes.
    let other = aperture(b"wxyz", 0, 0, 1, 1);
    assert_eq!(aperture_of(&[tapt_box(&[clef.clone(), other])]), no);
    assert_eq!(aperture_of(&[tapt_box(&[clef.clone(), clef.clone()])]), no);
    let one = tapt_box(std::slice::from_ref(&clef));
    assert_eq!(aperture_of(&[one.clone(), one.clone()]), no);
    // A child of 24 or 16 bytes; a tapt with a 64-bit size.
    let long = fbx(b"clef", 0, 0, &words(&[1, 1, 0]));
    assert_eq!(aperture_of(&[tapt_box(&[long])]), bad);
    let short = fbx(b"clef", 0, 0, &words(&[1]));
    assert_eq!(aperture_of(&[tapt_box(&[short])]), bad);
    assert_eq!(aperture_of(&[wrap(b"tapt", &clef, Style::Large)]), bad);
    // Under the audio track: both readers refuse it.
    let f = raw_source(&[], std::slice::from_ref(&one));
    let m = parse(&f);
    assert_eq!(TrackAperture::read(m.track(2).unwrap()), no);
    assert_eq!(copy_track(&f, 1), Err(Error::Unsupported("tapt")));
    // Scaling: a source size of 0, a result past u32.
    let t = aperture_of(&[one]).unwrap().unwrap();
    let no_scale = Err(Error::Unsupported("tapt"));
    assert_eq!(t.scaled((0, 48), (64, 48)), no_scale);
    // 64.0 x 2048 = 2^33 / 65536 past u32; x 512 = 2^31 fits.
    assert_eq!(t.scaled((64, 48), (64 * 2048, 48)), no_scale);
    assert!(t.scaled((64, 48), (64 * 512, 48)).is_ok());
}

// ---- chan against the AAC channel order ----

const STEREO: u32 = 0x0065_0002;
const MONO: u32 = 0x0064_0001;
const AAC_5_1: u32 = 0x007C_0006;
const BITMAP: u32 = 0x0001_0000;

/// The AAC LC `AudioSpecificConfig` of `channelConfiguration` `c`, at 48 kHz.
fn asc_lc(c: u8) -> [u8; 2] {
    [0x11, 0x80 | (c << 3)]
}

/// An `esds` with the `AudioSpecificConfig` `asc`.
fn esds_asc(asc: &[u8]) -> Vec<u8> {
    let dec = cat(&[&[5, asc.len() as u8], asc]);
    let config = cat(&[&[0x40, 0x15], &[0; 11], &dec]);
    let d4 = cat(&[&[4, config.len() as u8], &config]);
    let es = cat(&[&[0, 1, 0], &d4]);
    fbx(b"esds", 0, 0, &cat(&[&[3, es.len() as u8], &es]))
}

/// A `chan` with the layout `tag`, the `bitmap`, and one description for each label.
fn chan_box(tag: u32, bitmap: u32, labels: &[u32]) -> Vec<u8> {
    let d: Vec<u8> = labels
        .iter()
        .flat_map(|&l| words(&[l, 0, 0, 0, 0]))
        .collect();
    fbx(
        b"chan",
        0,
        0,
        &cat(&[&words(&[tag, bitmap, labels.len() as u32]), &d]),
    )
}

/// A source with one audio track whose version 0 `mp4a` entry has `children`, and the entry.
fn chan_entry(children: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
    let entry = audio_entry(b"mp4a", 0, &cat(children));
    let stsd = stsd_of(std::slice::from_ref(&entry));
    let f = audio_source(2, b"soun", stsd, &[], None);
    (f, entry)
}

#[test]
fn chan_agrees_and_is_copied() {
    let cfg = |c| esds_asc(&asc_lc(c));
    // HE-AAC with explicit SBR signalling: the configuration is at bit 9, before the extension.
    let he = esds_asc(&[0x2B, 0x11, 0x88]);
    let stereo = chan_box(STEREO, 0, &[]);
    for (esds, chan) in [
        (cfg(2), Vec::new()),
        (cfg(2), stereo.clone()),
        (cfg(6), chan_box(AAC_5_1, 0, &[])),
        (cfg(2), chan_box(BITMAP, 0x3, &[])),
        (cfg(1), chan_box(BITMAP, 0x4, &[])),
        (cfg(6), chan_box(0, 0, &[3, 1, 2, 5, 6, 4])),
        (cfg(1), chan_box(0, 0, &[42])),
        (he.clone(), stereo.clone()),
    ] {
        let (f, entry) = chan_entry(&[&esds, &chan]);
        assert_eq!(copy_track(&f, 0).unwrap().entry(), entry);
        // The `chan` first, as ffmpeg writes it.
        let (f, entry) = chan_entry(&[&chan, &esds]);
        assert_eq!(copy_track(&f, 0).unwrap().entry(), entry);
    }
    let (f, _) = chan_entry(&[&he, &chan_box(MONO, 0, &[])]);
    assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("chan")));
}

#[test]
fn chan_refused() {
    let cfg = |c| esds_asc(&asc_lc(c));
    let (esds6, esds2) = (cfg(6), cfg(2));
    let stereo = chan_box(STEREO, 0, &[]);
    let (e0, e8, short, empty, fake) = (cfg(0), cfg(8), esds_asc(&[0x11]), esds_asc(&[]), esds());
    let cases = [
        // The ffmpeg case: a bitmap of 5.1 puts L R C LFE Ls Rs.
        (&esds6, vec![chan_box(BITMAP, 0x3F, &[])]),
        // `MPEG_5_1_A`, a count that differs, labels in the wrong order, an unused label.
        (&esds6, vec![chan_box(0x0079_0006, 0, &[])]),
        (&esds6, vec![stereo.clone()]),
        (&esds6, vec![chan_box(0, 0, &[1, 2, 3, 4, 5, 6])]),
        (&esds6, vec![chan_box(0, 0, &[0, 1, 2, 5, 6, 4])]),
        (&esds2, vec![chan_box(0, 0, &[100, 2])]),
        (&esds2, vec![chan_box(0, 0, &[1, 0xFFFF_FFFF])]),
        // An unknown tag, a bitmap bit past 17, two direct `chan`.
        (&esds2, vec![chan_box(0x1234_0002, 0, &[])]),
        (&esds2, vec![chan_box(BITMAP, 0x4_0003, &[])]),
        (&esds2, vec![stereo.clone(), stereo.clone()]),
        // Configuration 0 and 8, and an `esds` that does not read.
        (&e0, vec![stereo.clone()]),
        (&e8, vec![stereo.clone()]),
        (&short, vec![stereo.clone()]),
        (&empty, vec![stereo.clone()]),
        (&fake, vec![stereo.clone()]),
    ];
    for (esds, chans) in cases {
        let chans = chans.concat();
        let (f, _) = chan_entry(&[esds, &chans]);
        assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("chan")));
    }
    // No `esds` at all, and two of them.
    let (f, _) = chan_entry(&[&stereo]);
    assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("chan")));
    let (f, _) = chan_entry(&[&esds2, &esds2, &stereo]);
    assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("chan")));
}

#[test]
fn chan_malformed() {
    let esds2 = esds_asc(&asc_lc(2));
    let mut v1 = chan_box(STEREO, 0, &[]);
    v1[8] = 1;
    let long = fbx(b"chan", 0, 0, &cat(&[&words(&[STEREO, 0, 0]), &[0]]));
    let mut cut = chan_box(0, 0, &[1, 2]);
    cut.truncate(cut.len() - 1);
    let cut = cat(&[&words(&[cut.len() as u32]), &cut[4..]]);
    for chan in [v1, long, cut] {
        let (f, _) = chan_entry(&[&esds2, &chan]);
        assert_eq!(copy_track(&f, 0), Err(Error::Malformed("chan")));
    }
}

#[test]
fn chan_in_wave_refused() {
    let frma = bx(b"frma", b"mp4a");
    let chan = chan_box(STEREO, 0, &[]);
    let inner = cat(&[&frma, &esds_asc(&asc_lc(2)), &chan]);
    let wave = bx(b"wave", &inner);
    let entry = bx(
        b"mp4a",
        &cat(&[
            &[0; 6],
            &[0, 1],
            &1u16.to_be_bytes(),
            &[0; 6],
            &[0, 2, 0, 16, 0xFF, 0xFE, 0, 0],
            &(48000u32 << 16).to_be_bytes(),
            &[0; 16],
            &wave,
        ]),
    );
    let f = audio_source(2, b"soun", stsd_of(&[entry]), &[], None);
    assert_eq!(copy_track(&f, 0), Err(Error::Unsupported("mp4a children")));
}

// ---- apac ----

/// A QuickTime version 1 `apac` entry with made-up `dapa` and `chan` children: the copy reads
/// none of it.
fn apac_entry() -> Vec<u8> {
    let children = cat(&[
        &[0; 16],
        &fbx(b"dapa", 0, 0, &[1, 2, 3, 4, 5]),
        &fbx(b"chan", 0, 0, &[0; 12]),
    ]);
    audio_entry(b"apac", 1, &children)
}

/// Where the payload of the first box `kind` of `trak` starts.
fn payload(trak: &[u8], kind: &[u8; 4]) -> usize {
    find(trak, kind) + 8
}

/// A video track, an AAC track and an `apac` track in alternate group 1, in language `eng`, with
/// sync samples 1 and 4. Without `apac_first`, the AAC track (id 2) has a `fall` reference to the
/// `apac` track (id 3), which is disabled. With it, the layout reported for camera files: the
/// `apac` track (id 2) comes first, is enabled and has the `fall` reference to the AAC track
/// (id 3).
fn apac_source(apac_first: bool) -> Vec<u8> {
    let (aac_id, apac_id) = if apac_first { (3, 2) } else { (2, 3) };
    let video = Trak::video(
        1,
        &[
            stts(&[(1, 100)]),
            stsc(&[(1, 1, 1)]),
            stsz(&[4]),
            stco(&[MDAT0]),
        ],
    );
    let audio = |id: u32, entry: Vec<u8>, extra: &[Vec<u8>]| {
        let mut t = Trak::video(id, &[]);
        t.handler = *b"soun";
        t.timescale = 48000;
        t.stbl = vec![
            stsd_of(&[entry]),
            stts(&[(5, 1024), (1, 500)]),
            stsc(&[(1, 6, 1)]),
            stsz(&AUDIO_SIZES),
            stco(&[MDAT0]),
        ];
        t.stbl.extend_from_slice(extra);
        t.trak_extra.push(edts_v0(&[(118, 0)]));
        t
    };
    let mut aac = audio(aac_id, mp4a(), &[]);
    let extra = [stss(&[1, 4]), roll_sgpd(), sbgp_box(&[(6, 1)])];
    let mut apac = audio(apac_id, apac_entry(), &extra);
    if apac_first {
        apac.trak_extra
            .push(tref_box(&[(b"fall", words(&[aac_id]))]));
    } else {
        aac.trak_extra
            .push(tref_box(&[(b"fall", words(&[apac_id]))]));
    }
    let mut apac = apac.build();
    let tkhd = payload(&apac, b"tkhd");
    if !apac_first {
        apac[tkhd + 3] = 2;
    }
    apac[tkhd + 35] = 1;
    let mdhd = payload(&apac, b"mdhd");
    apac[mdhd + 20..mdhd + 22].copy_from_slice(&0x15C7u16.to_be_bytes());
    let mut traks = [video.build(), aac.build(), apac];
    if apac_first {
        traks.swap(1, 2);
    }
    mp4(&moov(&traks, &[]), 64)
}

fn samples_of(f: &[u8], t: &isobmff::Track) -> Vec<Sample> {
    let c = AtomicBool::new(false);
    t.samples(Cursor::new(f), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect()
}

#[test]
fn apac_copied_next_to_aac() {
    check_apac_copy(false);
}

#[test]
fn apac_first_and_enabled_copied() {
    check_apac_copy(true);
}

#[test]
fn apac_versions_0_and_1_only() {
    let read = |entry: Vec<u8>| {
        let f = audio_source(2, b"soun", stsd_of(&[entry]), &[], None);
        copy_track(&f, 0).map(|_| ())
    };
    let refused = Err(Error::Unsupported("apac version"));
    assert_eq!(read(audio_entry(b"apac", 0, &[])), Ok(()));
    assert_eq!(read(audio_entry(b"apac", 1, &[0; 16])), Ok(()));
    assert_eq!(read(audio_entry(b"apac", 2, &[0; 36])), refused);
    assert_eq!(read(audio_entry(b"apac", 3, &[])), refused);
    assert_eq!(read(audio_entry(b"apac", 0x100, &[])), refused);
    // 17 bytes: the entry ends inside its version.
    assert_eq!(read(bx(b"apac", &[0; 9])), refused);
}

#[test]
fn apac_stsd_version_refused() {
    let entry = audio_entry(b"apac", 1, &[0; 16]);
    let stsd = fbx(b"stsd", 1, 0, &cat(&[&words(&[1]), &entry]));
    let f = audio_source(2, b"soun", stsd, &[], None);
    let refused = Err(Error::Unsupported("apac stsd version"));
    assert_eq!(copy_track(&f, 0).map(|_| ()), refused);
}

fn check_apac_copy(apac_first: bool) {
    let source = apac_source(apac_first);
    // Track index 0 is the video.
    let (aac, apac) = if apac_first { (2, 1) } else { (1, 2) };
    let referrer = if apac_first { apac } else { aac };
    let sm = parse(&source);
    let c = AtomicBool::new(false);
    let d = Limits::default();
    let raw = RawHead::read(&sm, Cursor::new(&source[..]), &d, &c).unwrap();
    let audio = [
        copy_track(&source, 1).unwrap(),
        copy_track(&source, 2).unwrap(),
    ];
    assert_eq!(audio[apac - 1].entry(), apac_entry());
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &audio;
    sp.raw = Some(&raw);
    let mut w = MovieWriter::new(Vec::new(), &sp, &d, &c).unwrap();
    w.push(1, ws(20, KEY), &[1]).unwrap();
    for t in &sm.tracks[1..] {
        for s in samples_of(&source, t) {
            w.push(t.id, WriteSample::copy(&s), bytes(&source, s.range))
                .unwrap();
        }
    }
    let (head, body) = w.finish().unwrap();
    let f = cat(&[&head, &body]);
    let m = parse(&f);
    let ids: Vec<u32> = m.tracks.iter().map(|t| t.id).collect();
    assert_eq!(ids, [1, 2, 3]);
    for (a, st) in m.tracks.iter().zip(&sm.tracks).skip(1) {
        assert_eq!(a.flags, st.flags);
        assert_eq!(a.edits, st.edits);
        assert_eq!(
            bytes(&f, a.entries[0].range),
            bytes(&source, st.entries[0].range)
        );
        // `tkhd` and `mdhd` as in the source but for the duration.
        for (got, want, at) in [(a.tkhd, st.tkhd, 20), (a.mdhd, st.mdhd, 16)] {
            let mut got = bytes(&f, got).to_vec();
            let mut want = bytes(&source, want).to_vec();
            got[at..at + 4].fill(0);
            want[at..at + 4].fill(0);
            assert_eq!(got, want);
        }
        let (got, want) = (samples_of(&f, a), samples_of(&source, st));
        assert_eq!(got.len(), want.len());
        for (g, s) in got.iter().zip(&want) {
            assert_eq!((g.dts, g.duration, g.sync), (s.dts, s.duration, s.sync));
            assert_eq!(bytes(&f, g.range), bytes(&source, s.range));
        }
    }
    let sync: Vec<bool> = samples_of(&f, &m.tracks[apac])
        .iter()
        .map(|s| s.sync)
        .collect();
    assert_eq!(sync, [true, false, false, true, false, false]);
    let want = sm.tracks[referrer].raw.tref[0];
    assert_eq!(
        bytes(&f, m.tracks[referrer].raw.tref[0]),
        bytes(&source, want)
    );
    let roll = roll_sgpd();
    let sgpd = |(k, e): &(isobmff::FourCc, Extent)| k.0 == *b"sgpd" && bytes(&f, *e) == &roll[..];
    assert!(m.tracks[apac].other_boxes.iter().any(sgpd));
}

// ---- copied tracks: nothing wrong is written with `Ok` ----

/// A copied box whose size field is 0 (to the end of its parent, where the source has it last)
/// gets its real size or is refused: the copy puts boxes after it.
fn size_0_copy_reads_back(source: &[u8]) {
    assert_eq!(parse(source).tracks[0].sample_count, 6);
    if copy_track(source, 0).is_err() {
        return;
    }
    let (f, _) = aac_copy(source);
    let c = AtomicBool::new(false);
    let m = parse_movie(&f, &Limits::default(), &c);
    assert_eq!(m.map(|m| m.tracks.len()), Ok(2));
}

#[test]
fn copied_hdlr_of_size_0() {
    let mut h = hdlr(b"soun");
    h[..4].fill(0);
    let tables = [
        stsd_of(&[mp4a()]),
        stts(&[(6, 1024)]),
        stsc(&[(1, 6, 1)]),
        stsz(&AUDIO_SIZES),
        stco(&[MDAT0]),
    ];
    let minf = bx(b"minf", &bx(b"stbl", &tables.concat()));
    let mdia = bx(b"mdia", &cat(&[&mdhd(48000, 0), &minf, &h]));
    let trak = bx(b"trak", &cat(&[&tkhd(2, 0, 0, IDENTITY), &mdia]));
    size_0_copy_reads_back(&mp4(&moov(&[trak], &[]), 64));
}

#[test]
fn copied_media_header_of_size_0() {
    for (handler, entry, mut mhd) in [
        (b"meta", mebx_entry(), fbx(b"nmhd", 0, 0, &[])),
        (b"tmcd", tmcd_entry(), gmhd_box(true)),
    ] {
        mhd[..4].fill(0);
        let stsd = stsd_of(&[entry]);
        size_0_copy_reads_back(&other_source(2, handler, stsd, &[], &[mhd], None));
    }
}

/// `baseMediaDecodeTime` of the second of two three-sample fragments (1000 ticks a sample) that
/// leaves a gap or overlaps the first: the copy keeps the decode times, or the track is refused.
#[test]
fn copied_decode_times_with_a_gap() {
    for second in [3_000, 482_000, 2_000] {
        let mut t = Trak::video(2, &[]);
        t.handler = *b"soun";
        t.timescale = 48000;
        t.stbl = vec![
            stsd_of(&[mp4a()]),
            stts(&[]),
            stsc(&[]),
            stsz(&[]),
            stco(&[]),
        ];
        let frag = |dts: u64| {
            let m = |data: u32| {
                moof(&[traf(&[
                    tfhd(2, 0x2_0000, &[]),
                    tfdt(1, dts),
                    trun(0, 1, 3, &[data], &[]),
                ])])
            };
            let data = m(0).len() as u32 + 8;
            cat(&[&m(data), &bx(b"mdat", &[7; 30])])
        };
        let source = cat(&[
            &bx(b"ftyp", b"isom\0\0\0\0isom"),
            &moov(&[t.build()], &[bx(b"mvex", &trex(2, 1, 1000, 10, 0))]),
            &frag(0),
            &frag(second),
        ]);
        let dts = |f: &[u8], t: &isobmff::Track| -> Vec<i64> {
            samples_of(f, t).iter().map(|s| s.dts).collect()
        };
        let want = dts(&source, &parse(&source).tracks[0]);
        assert_eq!(want[3], second as i64);
        if second != 3_000 && copy_track(&source, 0).is_err() {
            continue;
        }
        let (f, _) = aac_copy(&source);
        assert_eq!(dts(&f, &parse(&f).tracks[1]), want);
    }
}

/// The copy's `dref` has one entry, so a copied sample entry that used the second of the source's
/// must use the first.
#[test]
fn copied_entry_uses_the_written_dref() {
    let url = fbx(b"url ", 0, 1, &[]);
    let dref = fbx(b"dref", 0, 0, &cat(&[&words(&[2]), &url, &url]));
    let dinf = bx(b"dinf", &dref);
    let nmhd = fbx(b"nmhd", 0, 0, &[]);
    for (handler, mut entry, minf) in [
        (b"soun", mp4a(), vec![dinf.clone()]),
        (b"meta", mebx_entry(), vec![nmhd, dinf]),
    ] {
        entry[15] = 2;
        let source = other_source(2, handler, stsd_of(&[entry]), &[], &minf, None);
        assert_eq!(parse(&source).tracks[0].entries[0].data_reference_index, 2);
        let (f, _) = aac_copy(&source);
        let got = parse(&f).tracks[1].entries[0].data_reference_index;
        assert_eq!(got, 1, "{}", String::from_utf8_lossy(handler));
    }
}

/// A million empty `sbgp` runs after the last sample of the group are not read again per `cut`:
/// well under a second for all cuts, also in a debug build.
#[test]
fn empty_sbgp_runs_are_read_once() {
    let mut runs = vec![(0, 0); 1_000_000];
    runs[0] = (1, 1);
    let source = audio_source(
        2,
        b"soun",
        stsd_of(&[mp4a()]),
        &[roll_sgpd(), sbgp_box(&runs)],
        None,
    );
    let audio = [copy_track(&source, 0).unwrap()];
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &audio;
    let c = AtomicBool::new(false);
    let mut w = MovieWriter::new(io::sink(), &sp, &Limits::default(), &c).unwrap();
    let t = Instant::now();
    for k in 1..=2_000 {
        w.push(1, ws(20, KEY), &[1]).unwrap();
        w.push(2, ws(20, 0), &[1]).unwrap();
        w.cut().unwrap();
        let took = t.elapsed();
        assert!(took < Duration::from_secs(1), "{k} cuts took {took:?}");
    }
}

/// 20 000 copied tracks: `new`, and one sample pushed to each, both well under a second, also in a
/// debug build.
#[test]
fn many_copied_tracks() {
    const N: u32 = 20_000;
    let traks: Vec<Vec<u8>> = (2..N + 2)
        .map(|id| {
            let mut t = Trak::video(id, &[]);
            t.handler = *b"soun";
            t.stbl = vec![
                stsd_of(&[mp4a()]),
                stts(&[(1, 1)]),
                stsc(&[(1, 1, 1)]),
                stsz(&[1]),
                stco(&[MDAT0]),
            ];
            t.build()
        })
        .collect();
    let source = mp4(&moov(&traks, &[]), 64);
    let m = parse(&source);
    let (l, c) = (Limits::default(), AtomicBool::new(false));
    let audio: Vec<CopiedTrack> = m
        .tracks
        .iter()
        .map(|t| CopiedTrack::read(&m, t, Cursor::new(&source), &l, &c).unwrap())
        .collect();
    let s = src(1000, 600);
    let mut sp = spec(&s, &[], 0);
    sp.audio = &audio;
    let mut slow = Vec::new();
    let t = Instant::now();
    let mut w = MovieWriter::new(io::sink(), &sp, &l, &c).unwrap();
    if t.elapsed() >= Duration::from_secs(1) {
        slow.push(format!("new: {:?}", t.elapsed()));
    }
    w.push(1, ws(20, KEY), &[1]).unwrap();
    let t = Instant::now();
    for id in 2..N + 2 {
        w.push(id, ws(1, 0), &[1]).unwrap();
        if t.elapsed() >= Duration::from_secs(1) {
            slow.push(format!("{} pushes: {:?}", id - 1, t.elapsed()));
            break;
        }
    }
    assert!(slow.is_empty(), "{slow:?}");
}
