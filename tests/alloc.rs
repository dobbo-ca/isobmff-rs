//! The real heap use of `Heif::image` and `Heif::metadata` on files with a huge reference count.
//!
//! The id lists of an image (`dimg` inputs, thumbnails, auxiliary images, Exif and XMP items) are
//! bounded by the items of the file, not by the count of its references: a file with a million
//! `thmb` references from one item has one thumbnail, and the call must not hold a million ids on
//! the way to it. A grid, identity or overlay whose `dimg` count is wrong is an error before any
//! list is made.
//!
//! One test in its own binary with a counting global allocator, so no other test allocates while
//! it measures.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use common::*;
use isobmff::{
    Av1Track, Error, Heif, Limits, MovieSpec, MovieWriter, Nclx, TrackHeader, WriteSample,
    video_flags,
};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(n: usize) {
    let now = NOW.fetch_add(n, Ordering::Relaxed) + n;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every call goes to `System` with the same arguments; the counters only observe.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc` is passed on unchanged.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: as for `alloc`.
        unsafe { System.dealloc(ptr, layout) };
        NOW.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            NOW.fetch_sub(layout.size(), Ordering::Relaxed);
            grow(new_size);
        }
        p
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The most bytes `f` holds at once, above what was held before it.
fn peak<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let base = NOW.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let r = f();
    (r, PEAK.load(Ordering::Relaxed).saturating_sub(base))
}

/// Far below the ids of the references in these files (4 bytes each), far above what the calls
/// need for the few items they have.
const SMALL: usize = 64 << 10;

/// Ids per `iref` box (its count is 16 bits) and boxes: 983 025 `dimg` ids, under the default
/// `max_references`.
const IDS: usize = 65_535;
const BOXES: usize = 15;
/// One-id reference boxes from one item to the image.
const MANY: usize = 200_000;

fn parse(file: &[u8]) -> Heif {
    isobmff::parse(file, &Limits::default(), &AtomicBool::new(false)).unwrap()
}

/// A grid of 48 tiles with 983 073 `dimg` ids.
fn grid_dimg() -> Vec<u8> {
    let mut s = grid_spec();
    for _ in 0..BOXES {
        s.link(b"dimg", 1, &[2; IDS]);
    }
    s.build()
}

/// An `iden` image (2) with 983 025 `dimg` ids to image 1.
fn iden_dimg() -> Vec<u8> {
    let mut s = Spec::new(b"heic");
    let size = s.prop(ispe(64, 48));
    let cfg = s.prop(hvcc());
    s.hevc(1, size, cfg).hidden();
    s.item(2, b"iden").assoc(&[size]);
    s.primary = 2;
    for _ in 0..BOXES {
        s.link(b"dimg", 2, &[1; IDS]);
    }
    s.build()
}

/// Image 1 and item 2 (of type `kind`, an image for `thmb` and `auxl`), with `MANY` references
/// of type `link` from 2 to 1.
fn many_links(link: &[u8; 4], kind: &[u8; 4]) -> Vec<u8> {
    let mut s = Spec::new(b"heic");
    let size = s.prop(ispe(64, 48));
    let cfg = s.prop(hvcc());
    s.hevc(1, size, cfg);
    if kind == b"hvc1" {
        s.hevc(2, size, cfg);
    } else {
        s.item(2, kind).data(&exif_item(0));
    }
    for _ in 0..MANY {
        s.link(link, 2, &[1]);
    }
    s.build()
}

/// An overlay (1) of 65 536 inputs with 2 `dimg` ids.
fn overlay_dimg() -> Vec<u8> {
    let mut s = Spec::new(b"heic");
    let small = s.prop(ispe(64, 64));
    let cfg = s.prop(hvcc());
    let canvas = s.prop(ispe(100, 80));
    let mut d = vec![0u8; 10];
    d.extend_from_slice(&[0, 100, 0, 80]);
    d.resize(d.len() + 4 * 65_536, 0);
    s.item(1, b"iovl").data(&d).assoc(&[canvas]);
    s.hevc(2, small, cfg).hidden();
    s.hevc(3, small, cfg).hidden();
    s.link(b"dimg", 1, &[2, 3]);
    s.build()
}

/// Tmap items with a `dimg` to image 1 and to a gain map image (2), none in an `altr` group,
/// and `ALTR` `altr` groups that hold image 1.
const TMAPS: u32 = 5_000;
const ALTR: u32 = 200_000;
fn tmaps_and_groups() -> Vec<u8> {
    let mut s = Spec::new(b"avif");
    let size = s.prop(ispe(64, 48));
    let cfg = s.prop(av1c());
    s.av1(1, size, cfg);
    s.av1(2, size, cfg).hidden();
    for t in 3..3 + TMAPS {
        // Version 1: a version this crate does not read, so `Tmap(None)`.
        s.item(t, b"tmap").data(&[1]);
        s.link(b"dimg", t, &[1, 2]);
    }
    for g in 0..ALTR {
        s.group(b"altr", 100_000 + g, &[1]);
    }
    s.build()
}

/// Notes a case over its bound; the test fails at the end, after every case ran.
fn bound(over: &mut Vec<String>, what: &str, used: usize) {
    if used >= SMALL {
        over.push(format!("{what}: {used} bytes"));
    }
}

/// Room for what the counter sees besides the result: the other threads of the test harness.
const SLACK: usize = 8 << 10;

/// The heap the result of `parse` keeps must not exceed `stats.alloc`, the charge of the result.
fn kept(over: &mut Vec<String>, what: &str, file: &[u8]) {
    let before = NOW.load(Ordering::Relaxed);
    let heif = parse(file);
    let held = NOW.load(Ordering::Relaxed).saturating_sub(before);
    if held > heif.stats.alloc + SLACK {
        over.push(format!(
            "{what}: keeps {held} bytes, charged {}",
            heif.stats.alloc
        ));
    }
}

/// A movie with `n` of (`udta` holding a `meta`, a `meta`, a `uuid`) in `moov`, in its track and
/// at the top level: the raw box lists of all three levels.
fn movie_raw(n: usize) -> Vec<u8> {
    let kids = cat(&[
        &[0; 4],
        &hdlr(b"mdir"),
        &fbx(b"keys", 0, 0, &[0; 4]),
        &bx(b"ilst", &[]),
    ]);
    let meta = bx(b"meta", &kids);
    let extra: Vec<Vec<u8>> = (0..n)
        .flat_map(|_| [bx(b"udta", &meta), meta.clone(), bx(b"uuid", &[0; 16])])
        .collect();
    let mut t = Trak::video(1, &[stts(&[]), stsc(&[]), stsz(&[]), stco(&[])]);
    t.trak_extra = extra.clone();
    cat(&[&mp4(&moov(&[t.build()], &extra), 100), &extra.concat()])
}

/// The heap `parse_movie` keeps must not exceed `stats.alloc`, the charge of the result, plus the
/// slack.
fn kept_movie(over: &mut Vec<String>, what: &str, file: &[u8]) {
    let before = NOW.load(Ordering::Relaxed);
    let movie = isobmff::parse_movie(file, &Limits::default(), &AtomicBool::new(false)).unwrap();
    let held = NOW.load(Ordering::Relaxed).saturating_sub(before);
    if held > movie.stats.alloc + SLACK {
        over.push(format!(
            "{what}: keeps {held} bytes, charged {}",
            movie.stats.alloc
        ));
    }
}

/// The peak heap of a `MovieWriter` that writes `n` fragments of 10 samples of 1000 bytes to a
/// sink that keeps nothing.
fn writer_peak(n: usize) -> usize {
    let mvhd = mvhd(1000, 0);
    let tkhd = tkhd(1, 64, 48, IDENTITY);
    let mdhd = mdhd(600, 0);
    let hdlr = hdlr(b"vide");
    let spec = MovieSpec {
        mvhd: &mvhd[8..],
        video: Av1Track {
            header: TrackHeader {
                tkhd: &tkhd[8..],
                mdhd: &mdhd[8..],
                hdlr: &hdlr,
                edits: &[],
                start: 0,
            },
            width: 64 << 16,
            height: 48 << 16,
            entry_width: 64,
            entry_height: 48,
            av1c: &[0x81, 0, 0x0c, 0],
            colr: Nclx {
                primaries: 1,
                transfer: 1,
                matrix: 1,
                full_range: false,
            },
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
    };
    let data = vec![7u8; 1000];
    let c = AtomicBool::new(false);
    let (r, used) = peak(|| -> Result<usize, Error> {
        let mut w = MovieWriter::new(std::io::sink(), &spec, &Limits::default(), &c)?;
        for _ in 0..n {
            for i in 0..10 {
                let flags = video_flags(i == 0, i == 0, false);
                let s = WriteSample {
                    duration: 60,
                    cto: 0,
                    flags,
                };
                w.push(1, s, &data)?;
            }
            w.cut()?;
        }
        w.finish().map(|(head, _)| head.len())
    });
    assert!(r.is_ok());
    used
}

#[test]
fn id_lists_are_bounded_by_the_items_not_the_references() {
    let mut over = Vec::new();

    // What a parse keeps is what it charged (`Stats::alloc`), plus the slack.
    for (what, file) in [
        ("single", single()),
        ("grid", grid_spec().build()),
        ("overlay", overlay()),
        ("thmb x 200 000", many_links(b"thmb", b"hvc1")),
        ("tmaps and groups", tmaps_and_groups()),
        ("overlay of 65 536 inputs", overlay_dimg()),
    ] {
        kept(&mut over, what, &file);
    }
    // The same for the raw box lists of a movie (`udta`, `meta`, `uuid` at three levels). In this
    // test, not one of its own: the counters are global.
    kept_movie(
        &mut over,
        "movie, 2 000 udta/meta/uuid x 3",
        &movie_raw(2_000),
    );

    // The fragment writer holds one fragment: 1000 fragments cost more than 10 only by their
    // `sidx` entries (8 bytes each while writing, doubling, and 12 in the head).
    let (few, lots) = (writer_peak(10), writer_peak(1000));
    if lots > few + 990 * (16 + 12) + SLACK {
        over.push(format!(
            "MovieWriter: 10 fragments {few} bytes, 1000 fragments {lots} bytes"
        ));
    }

    let file = grid_dimg();
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(1));
    assert_eq!(r.err(), Some(Error::Malformed("grid")));
    bound(&mut over, "grid with 983 073 dimg ids", used);

    let file = iden_dimg();
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(2));
    assert_eq!(r.err(), Some(Error::Malformed("iden")));
    bound(&mut over, "iden with 983 025 dimg ids", used);

    let file = overlay_dimg();
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(1));
    assert_eq!(r.err(), Some(Error::Malformed("iovl")));
    bound(&mut over, "overlay of 65 536 inputs with 2 dimg ids", used);

    let file = many_links(b"thmb", b"hvc1");
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(1));
    assert_eq!(r.unwrap().thumbnails, [2]);
    bound(&mut over, "200 000 thmb references", used);

    let file = many_links(b"auxl", b"hvc1");
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(1));
    assert_eq!(r.unwrap().aux.iter().map(|a| a.id).collect::<Vec<_>>(), [2]);
    bound(&mut over, "200 000 auxl references", used);

    let file = many_links(b"cdsc", b"Exif");
    let heif = parse(&file);
    let (r, used) = peak(|| heif.image(1));
    assert_eq!(r.unwrap().exif, [2]);
    bound(&mut over, "200 000 cdsc references", used);
    let c = AtomicBool::new(false);
    let (r, used) = peak(|| {
        heif.metadata(&file, 1, &Limits::default(), &c)
            .map(|m| m.exif)
    });
    assert!(r.unwrap().is_some());
    bound(&mut over, "metadata, 200 000 cdsc references", used);

    // The gain map search walks the groups of each candidate, not the groups of the image once
    // per candidate (5 000 x 200 000 steps): well under a second, also in a debug build.
    let file = tmaps_and_groups();
    let heif = parse(&file);
    let t = std::time::Instant::now();
    assert_eq!(heif.image(1).unwrap().gain_map, None);
    let took = t.elapsed();
    if took.as_millis() >= 1_000 {
        over.push(format!(
            "gain map search over {TMAPS} tmaps, {ALTR} groups: {took:?}"
        ));
    }

    assert!(over.is_empty(), "over the bound:\n{}", over.join("\n"));
}
