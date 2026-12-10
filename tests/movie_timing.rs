//! `Track::presentation`: samples in presentation order with a reorder window of 16, and the
//! `Unsupported("timing")` errors. The files are built here from bytes.

mod common;

use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use common::*;
use isobmff::{Error, Limits, Movie, Sample, Track, parse_movie, read_movie};

const TIMING: Error = Error::Unsupported("timing");

/// `parse_movie` and `read_movie` over the same bytes, which must agree.
fn parse(f: &[u8]) -> Movie {
    let c = AtomicBool::new(false);
    let a = parse_movie(f, &Limits::default(), &c).unwrap();
    let b = read_movie(Cursor::new(f), &Limits::default(), &c).unwrap();
    assert_eq!(a, b);
    a
}

fn parse_err(f: &[u8]) -> Error {
    let c = AtomicBool::new(false);
    let a = parse_movie(f, &Limits::default(), &c).unwrap_err();
    let b = read_movie(Cursor::new(f), &Limits::default(), &c).unwrap_err();
    assert_eq!(a, b);
    a
}

fn pres(t: &Track, f: &[u8]) -> Vec<Result<Sample, Error>> {
    let c = AtomicBool::new(false);
    t.presentation(Cursor::new(f), &Limits::default(), &c)
        .collect()
}

fn decode(t: &Track, f: &[u8]) -> Vec<Sample> {
    let c = AtomicBool::new(false);
    t.samples(Cursor::new(f), &Limits::default(), &c)
        .map(Result::unwrap)
        .collect()
}

fn numbers(v: &[Sample]) -> Vec<u64> {
    v.iter().map(|s| s.number).collect()
}

/// One video track of `n` one-byte samples in one chunk, with these `stts` runs and `ctts` runs.
fn track(n: u32, times: &[(u32, u32)], ctto: Option<&[(u32, i32)]>) -> Vec<u8> {
    let mut tables = vec![
        stts(times),
        stsc(&[(1, n, 1)]),
        stsz_const(1, n),
        stco(&[MDAT0]),
    ];
    tables.extend(ctto.map(|c| ctts(1, c)));
    mp4(&moov(&[Trak::video(1, &tables).build()], &[]), 400)
}

/// `n` samples of 10 ticks with these presentation slots (pts = 10 * slot) in decode order.
fn by_slots(slots: &[i32]) -> Vec<u8> {
    let runs: Vec<(u32, i32)> = slots
        .iter()
        .enumerate()
        .map(|(i, &s)| (1, 10 * s - 10 * i as i32))
        .collect();
    let n = slots.len() as u32;
    track(n, &[(n, 10)], Some(&runs))
}

/// Groups of `d + 1` samples whose slots descend inside the group, so the last sample of a group
/// is presented before the `d` samples decoded before it: reorder depth `d`.
fn depth(d: i32, groups: i32) -> Vec<u8> {
    let slots: Vec<i32> = (0..groups)
        .flat_map(|g| (0..=d).map(move |i| g * (d + 1) + d - i))
        .collect();
    by_slots(&slots)
}

/// Everything `presentation` gives, sorted by (pts, number) when it is not.
fn sorted(mut v: Vec<Sample>) -> Vec<Sample> {
    v.sort_by_key(|s| (s.pts(), s.number));
    v
}

#[test]
fn without_ctts_it_is_decode_order() {
    let f = track(5, &[(5, 10)], None);
    let m = parse(&f);
    let t = &m.tracks[0];
    let got: Vec<Sample> = pres(t, &f).into_iter().map(Result::unwrap).collect();
    assert_eq!(got, decode(t, &f));
    assert_eq!(numbers(&got), [1, 2, 3, 4, 5]);
}

#[test]
fn reorder_depths_up_to_16_are_sorted() {
    for d in [1, 2, 3, 7, 15, 16] {
        let f = depth(d, 2);
        let m = parse(&f);
        let t = &m.tracks[0];
        let got: Vec<Sample> = pres(t, &f).into_iter().map(Result::unwrap).collect();
        let want = sorted(decode(t, &f));
        assert_eq!(got.len(), 2 * (d as usize + 1), "depth {d}");
        assert_eq!(got, want, "depth {d}");
        // The stream really is out of order.
        assert_ne!(numbers(&got), numbers(&decode(t, &f)), "depth {d}");
    }
}

#[test]
fn depth_17_is_unsupported_timing() {
    let f = depth(17, 2);
    let m = parse(&f);
    let t = &m.tracks[0];
    let got = pres(t, &f);
    // Sample 17 (slot 1) is given out when the window fills; sample 18 (slot 0) is before it.
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].as_ref().unwrap().number, 17);
    assert_eq!(got[1], Err(TIMING));
    // The same walk ends after the error.
    let c = AtomicBool::new(false);
    let mut it = t.presentation(Cursor::new(&f[..]), &Limits::default(), &c);
    assert!(it.next().unwrap().is_ok());
    assert_eq!(it.next(), Some(Err(TIMING)));
    assert_eq!(it.next(), None);
}

#[test]
fn equal_pts_across_window_pops_keep_decode_order() {
    // 20 samples, all with pts 100: the window fills and pops before the walk ends.
    let f = by_slots(&[10; 20]);
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert!(got.iter().all(|s| s.pts() == 100));
    assert_eq!(numbers(&got), (1..=20).collect::<Vec<_>>());
}

#[test]
fn a_hierarchical_gop() {
    // An I frame, then two GOPs of 8 with the P frame first and a 3-level pyramid.
    let f = by_slots(&[0, 8, 4, 2, 1, 3, 6, 5, 7, 16, 12, 10, 9, 11, 14, 13, 15]);
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    let pts: Vec<i64> = got.iter().map(Sample::pts).collect();
    assert_eq!(pts, (0..17).map(|i| i * 10).collect::<Vec<i64>>());
    assert_eq!(got, sorted(decode(&m.tracks[0], &f)));
}

#[test]
fn equal_pts_keep_decode_order() {
    // dts 0, 10, 20, 30, 40 and pts 20, 20, 20, 20, 40.
    let f = track(
        5,
        &[(5, 10)],
        Some(&[(1, 20), (1, 10), (1, 0), (1, -10), (1, 0)]),
    );
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        got.iter().map(Sample::pts).collect::<Vec<_>>(),
        [20, 20, 20, 20, 40]
    );
    assert_eq!(numbers(&got), [1, 2, 3, 4, 5]);
}

#[test]
fn negative_offsets_and_pts_below_zero() {
    // dts 0, 10, 20 and pts 20, -10, 0.
    let f = track(3, &[(3, 10)], Some(&[(1, 20), (2, -20)]));
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        got.iter().map(Sample::pts).collect::<Vec<_>>(),
        [-10, 0, 20]
    );
    assert_eq!(numbers(&got), [2, 3, 1]);
    // A track that starts below 0.
    let f = track(3, &[(3, 10)], Some(&[(3, -30)]));
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        got.iter().map(Sample::pts).collect::<Vec<_>>(),
        [-30, -20, -10]
    );
}

/// `moof` with one `traf` of track 1: base offset at the `mdat` payload plus `skip`, a `tfdt`
/// of `base` (version 1), and one run of samples with (duration, size, cto) records.
fn frag_moof(data: u64, skip: u32, base: Option<u64>, recs: &[[u32; 3]]) -> Vec<u8> {
    let mut kids = vec![tfhd(1, 0x1, &[0, data as u32 + skip])];
    kids.extend(base.map(|b| tfdt(1, b)));
    let flat: Vec<u32> = recs.iter().flatten().copied().collect();
    kids.push(trun(1, 0xB00, recs.len() as u32, &[], &flat));
    moof(&[traf(&kids)])
}

#[test]
fn pts_past_i64_is_unsupported_timing() {
    // The run ends at i64::MAX - 80, so it parses; the offsets push the first pts past i64::MAX.
    let near = (i64::MAX - 100) as u64;
    let f = frag_file(1, &[trex(1, 1, 10, 1, 0)], |_, data| {
        frag_moof(data, 0, Some(near), &[[10, 1, 200], [10, 1, 200]])
    });
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!(t.sample_count, 2);
    // `samples` still works and `Sample::pts` saturates.
    let all = decode(t, &f);
    assert_eq!(all[0].dts, i64::MAX - 100);
    assert_eq!(all[0].pts(), i64::MAX);
    assert_eq!(pres(t, &f), [Err(TIMING)]);
    // With offsets that fit, the same file is fine.
    let f = frag_file(1, &[trex(1, 1, 10, 1, 0)], |_, data| {
        frag_moof(data, 0, Some(near), &[[10, 1, 50], [10, 1, 0]])
    });
    let m = parse(&f);
    let got: Vec<Sample> = pres(&m.tracks[0], &f)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    assert_eq!(numbers(&got), [2, 1]);
}

#[test]
fn decode_times_past_i64_are_unsupported_timing() {
    // A tfdt past i64::MAX, in either version of the value.
    for t in [u64::MAX, 1 << 63] {
        let f = frag_file(1, &[trex(1, 1, 10, 1, 0)], |_, data| {
            frag_moof(data, 0, Some(t), &[[10, 1, 0]])
        });
        assert_eq!(parse_err(&f), TIMING);
    }
    // A run whose end passes i64::MAX.
    let f = frag_file(1, &[trex(1, 1, 10, 1, 0)], |_, data| {
        frag_moof(data, 0, Some(i64::MAX as u64), &[[10, 1, 0]])
    });
    assert_eq!(parse_err(&f), TIMING);
    // The sum of the stts deltas of a fragmented moov, past u64 and past i64.
    for runs in [
        &[(u32::MAX, u32::MAX), (u32::MAX, u32::MAX)][..],
        &[(u32::MAX, u32::MAX)][..],
    ] {
        let t = Trak::video(1, &[stts(runs), stsc(&[]), stsz(&[]), stco(&[])]).build();
        let f = mp4(&moov(&[t], &[bx(b"mvex", &trex(1, 1, 10, 1, 0))]), 0);
        assert_eq!(parse_err(&f), TIMING);
    }
    // A bad table stays malformed: samples and no stts entries.
    let f = track(2, &[], None);
    let m = parse(&f);
    assert_eq!(pres(&m.tracks[0], &f), [Err(Error::Malformed("stts"))]);
}

#[test]
fn a_walk_that_reaches_past_i64_is_unsupported_timing() {
    // 2^32 - 1 samples of 1 byte: chunk 1 holds 2^32 - 2 of them (skipped by run length, no
    // per-sample read) and chunk 2 the last, at the same offset so it stays inside the file.
    // sync_samples skips to the last, past a run of 2^32 - 2 samples of 2^32 - 1 ticks, which is
    // more than i64::MAX.
    let t = Trak::video(
        1,
        &[
            stts(&[(u32::MAX - 1, u32::MAX), (1, 1)]),
            stss(&[u32::MAX]),
            stsc(&[(1, u32::MAX - 1, 1), (2, 1, 1)]),
            stsz_const(1, u32::MAX),
            stco(&[MDAT0, MDAT0]),
        ],
    );
    let f = mp4(&moov(&[t.build()], &[]), 8);
    let m = parse(&f);
    let c = AtomicBool::new(false);
    let r = m.tracks[0].sync_samples(Cursor::new(&f[..]), 1, &Limits::default(), &c);
    assert_eq!(r.err(), Some(TIMING));
}

#[test]
fn timescale_0_is_unsupported_timing() {
    for tables in [
        vec![
            stts(&[(3, 10)]),
            stsc(&[(1, 3, 1)]),
            stsz_const(1, 3),
            stco(&[MDAT0]),
        ],
        vec![stts(&[]), stsc(&[]), stsz(&[]), stco(&[])],
    ] {
        let mut t = Trak::video(1, &tables);
        t.timescale = 0;
        let f = mp4(&moov(&[t.build()], &[]), 400);
        let m = parse(&f);
        assert_eq!(m.tracks[0].timescale, 0);
        let c = AtomicBool::new(false);
        let mut it = m.tracks[0].presentation(Cursor::new(&f[..]), &Limits::default(), &c);
        assert_eq!(it.next(), Some(Err(TIMING)));
        assert_eq!(it.next(), None);
    }
}

#[test]
fn fragments_sort_across_the_moov_boundary() {
    // moov: dts 0, 10, 20 and pts 0, 40, 20. The run starts at dts 30: pts 35, 60, 45.
    let t = Trak::video(
        1,
        &[
            stts(&[(3, 10)]),
            ctts(1, &[(1, 0), (1, 30), (1, 0)]),
            stsc(&[(1, 3, 1)]),
            stsz_const(1, 3),
            stco(&[MDAT0]),
        ],
    );
    let head = mp4(
        &moov(&[t.build()], &[bx(b"mvex", &trex(1, 1, 10, 1, 0))]),
        400,
    );
    let tail = frag_moof(
        u64::from(MDAT0) + 200,
        0,
        None,
        &[[10, 1, 5], [10, 1, 20], [10, 1, -5i32 as u32]],
    );
    let f = cat(&[&head, &tail]);
    let m = parse(&f);
    let t = &m.tracks[0];
    assert_eq!(t.sample_count, 6);
    let all = decode(t, &f);
    assert_eq!(
        all.iter().map(|s| s.dts).collect::<Vec<_>>(),
        [0, 10, 20, 30, 40, 50]
    );
    let got: Vec<Sample> = pres(t, &f).into_iter().map(Result::unwrap).collect();
    assert_eq!(numbers(&got), [1, 3, 4, 2, 6, 5]);
    assert_eq!(got, sorted(all));
}

#[test]
fn cancel_before_the_walk() {
    let f = depth(3, 2);
    let m = parse(&f);
    let t = &m.tracks[0];
    let stop = AtomicBool::new(true);
    let d = Limits::default();
    let mut it = t.presentation(Cursor::new(&f[..]), &d, &stop);
    let first = t.samples(Cursor::new(&f[..]), &d, &stop).next();
    assert_eq!(first, Some(Err(Error::Cancelled)));
    assert_eq!(it.next(), first);
    assert_eq!(it.next(), None);
}
