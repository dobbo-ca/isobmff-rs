//! The rewrap side of the fragmented MP4 writer oracle (docs/parity.md, "Fragmented MP4 writer").
//! CI only.
//!
//! ```text
//! fmp4w <in> <out.mp4>
//! ```
//!
//! Reads a file with `isobmff::parse_movie`, takes its first track whose only sample entry is
//! `av01`, and writes that track again with `isobmff::MovieWriter`: the same sample bytes, decode
//! times, durations and sync samples, the source `mvhd`, `tkhd`, `mdhd`, `hdlr` and edit list, the
//! entry's `av1C`, first `nclx` `colr` (or code points 2/2/2 when there is none), `pasp`, `mdcv`,
//! `clli`, `amve`, `dvvC` and `clap`, the source `tapt` (unscaled: the copy keeps the coded size)
//! and the
//! `udta`, `meta` and `uuid` boxes of `isobmff::RawHead::read` (none, and `raw not copied` on
//! stderr, when a `meta` has an `iloc` that points at file offsets). The video edit list is passed through unchanged, an empty edit
//! included; it does not go through `isobmff::copy_edits`. A fragment starts at every sync sample. The last sample's duration
//! is what is left of the `mdhd` duration (0 when nothing is left). Every `soun`, `meta` and
//! `tmcd` track is copied, in source `trak` order, with `isobmff::CopiedTrack` and
//! `WriteSample::copy` when all of them can be (none otherwise, and `audio not copied: <error>` on
//! stderr); a fragment gets their samples whose decode time is before the next fragment's video.
//! The `RawHead` also carries the `tref` of each track.
//!
//! Exit status: 0 written; 10 skipped, with `skip<TAB><reason>` on stdout, for a file that the
//! writer does not represent (no `av01` track, composition offsets, a decode time below 0, an
//! unparsable file, ...); 1 for a failure of the writer or of an I/O call.

use std::fs;
use std::io::Cursor;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use isobmff::{
    Av1Track, Colr, CopiedTrack, Error, Extent, Limits, Movie, MovieSpec, MovieWriter, Nclx,
    RawHead, Sample, Track, TrackAperture, TrackHeader, WriteSample, video_flags,
};

enum Outcome {
    Written,
    Skip(&'static str),
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = args.as_slice() else {
        eprintln!("usage: fmp4w <in> <out.mp4>");
        return ExitCode::from(2);
    };
    match run(input, output) {
        Ok(Outcome::Written) => ExitCode::SUCCESS,
        Ok(Outcome::Skip(reason)) => {
            println!("skip\t{reason}");
            ExitCode::from(10)
        }
        Err(e) => {
            eprintln!("fmp4w: {input}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn slice(file: &[u8], e: Extent) -> Option<&[u8]> {
    let start = usize::try_from(e.offset).ok()?;
    let end = usize::try_from(e.end()?).ok()?;
    file.get(start..end)
}

/// The whole box of the first entry child of type `kind` (its header is 8 bytes).
fn child<'f>(file: &'f [u8], t: &Track, kind: &[u8; 4]) -> Option<&'f [u8]> {
    let p = t
        .entries
        .first()?
        .boxes
        .iter()
        .find(|p| &p.kind.0 == kind)?;
    let whole = Extent {
        offset: p.range.offset.checked_sub(8)?,
        length: p.range.length.checked_add(8)?,
    };
    slice(file, whole)
}

/// The samples of a copied `soun`, `meta` or `tmcd` track, and the next one to push.
struct Queue {
    id: u32,
    timescale: u32,
    samples: Vec<Sample>,
    next: usize,
}

/// Pushes the copied tracks' samples whose decode time is before `until` (a time and its
/// timescale), or all of them.
fn push_audio(
    w: &mut MovieWriter<'_, Vec<u8>>,
    file: &[u8],
    queues: &mut [Queue],
    until: Option<(i64, u32)>,
) -> Result<(), Error> {
    for q in queues {
        while let Some(s) = q.samples.get(q.next) {
            if let Some((t, ts)) = until
                && i128::from(s.dts) * i128::from(ts) >= i128::from(t) * i128::from(q.timescale)
            {
                break;
            }
            let data = slice(file, s.range).ok_or(Error::Truncated)?;
            w.push(q.id, WriteSample::copy(s), data)?;
            q.next += 1;
        }
    }
    Ok(())
}

fn av01_track(m: &Movie) -> Option<&Track> {
    m.tracks
        .iter()
        .find(|t| t.entries.len() == 1 && t.entries.iter().all(|e| &e.kind.0 == b"av01"))
}

fn run(input: &str, output: &str) -> Result<Outcome, String> {
    let file = fs::read(input).map_err(|e| format!("read: {e}"))?;
    let limits = Limits::default();
    let cancel = AtomicBool::new(false);
    let Ok(movie) = isobmff::parse_movie(&file, &limits, &cancel) else {
        return Ok(Outcome::Skip("unparsable"));
    };
    let Some(t) = av01_track(&movie) else {
        return Ok(Outcome::Skip("no-av01-track"));
    };
    // An AVIF whose major brand is `avif`, or that lacks `avis`, is read by ffmpeg as its still
    // image (one packet), not as the track, so ffprobe on the source cannot be compared.
    if movie
        .ftyp
        .as_ref()
        .is_some_and(|f| f.has_brand(b"avif") && (&f.major.0 == b"avif" || !f.has_brand(b"avis")))
    {
        return Ok(Outcome::Skip("avif-read-as-image-by-ffmpeg"));
    }
    let Some(entry) = t.entries.first() else {
        return Ok(Outcome::Skip("no-entry"));
    };
    let (Some(video), Some((entry_width, entry_height))) = (entry.video, entry.size) else {
        return Ok(Outcome::Skip("not-visual"));
    };
    let Some(av1c) = entry.config().and_then(|c| slice(&file, c.range)) else {
        return Ok(Outcome::Skip("no-av1c"));
    };
    let (Some(mvhd), Some(tkhd), Some(mdhd), Some(hdlr)) = (
        slice(&file, movie.mvhd).filter(|b| !b.is_empty()),
        slice(&file, t.tkhd),
        slice(&file, t.mdhd),
        slice(&file, t.hdlr),
    ) else {
        return Ok(Outcome::Skip("headers"));
    };
    let colr = match video.colr {
        Some(Colr::Nclx {
            primaries,
            transfer,
            matrix,
            full_range,
        }) => Nclx {
            primaries,
            transfer,
            matrix,
            full_range,
        },
        _ => Nclx {
            primaries: 2,
            transfer: 2,
            matrix: 2,
            full_range: false,
        },
    };
    // A copied `meta` whose `iloc` points at file offsets would point at the wrong bytes, so such
    // a file is rewritten without its raw boxes.
    let raw = if movie
        .top
        .meta
        .iter()
        .chain(&movie.moov.meta)
        .chain(movie.tracks.iter().flat_map(|a| &a.raw.meta))
        .any(|m| m.iloc_file_offset == Some(true))
    {
        eprintln!("raw not copied: meta iloc at file offsets");
        None
    } else {
        match RawHead::read(&movie, Cursor::new(&file[..]), &limits, &cancel) {
            Ok(r) => Some(r),
            Err(Error::Truncated | Error::Unsupported(_)) => return Ok(Outcome::Skip("raw")),
            Err(e) => return Err(format!("RawHead::read: {e}")),
        }
    };
    let Ok(tapt) = TrackAperture::read(t) else {
        return Ok(Outcome::Skip("tapt"));
    };

    let mut all: Vec<Sample> = Vec::new();
    for s in t.samples(Cursor::new(&file[..]), &limits, &cancel) {
        let Ok(s) = s else {
            return Ok(Outcome::Skip("samples"));
        };
        if s.cto != 0 {
            return Ok(Outcome::Skip("cto"));
        }
        all.push(s);
    }
    let Some(first) = all.first() else {
        return Ok(Outcome::Skip("no-samples"));
    };
    let Ok(start) = u64::try_from(first.dts) else {
        return Ok(Outcome::Skip("negative-dts"));
    };
    if !first.sync {
        return Ok(Outcome::Skip("first-not-sync"));
    }
    let end = i64::try_from(t.duration)
        .ok()
        .and_then(|d| d.checked_add(first.dts))
        .unwrap_or(i64::MAX);

    // Every `soun`, `meta` and `tmcd` track is copied, or none when one of them cannot be.
    let others: Vec<&Track> = movie
        .tracks
        .iter()
        .filter(|a| [b"soun", b"meta", b"tmcd"].contains(&&a.handler.0))
        .collect();
    let copied: Vec<CopiedTrack> = others
        .iter()
        .map(|a| CopiedTrack::read(&movie, a, Cursor::new(&file[..]), &limits, &cancel))
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| {
            eprintln!("audio not copied: {e}");
            Vec::new()
        });
    let mut queues: Vec<Queue> = Vec::new();
    if !copied.is_empty() {
        for a in &others {
            let mut v = Vec::new();
            for s in a.samples(Cursor::new(&file[..]), &limits, &cancel) {
                let Ok(s) = s else {
                    return Ok(Outcome::Skip("audio-samples"));
                };
                v.push(s);
            }
            queues.push(Queue {
                id: a.id,
                timescale: a.timescale,
                samples: v,
                next: 0,
            });
        }
    }

    let spec = MovieSpec {
        mvhd,
        video: Av1Track {
            header: TrackHeader {
                tkhd,
                mdhd,
                hdlr,
                edits: &t.edits,
                start,
            },
            width: t.width,
            height: t.height,
            entry_width,
            entry_height,
            av1c,
            colr,
            pasp: child(&file, t, b"pasp"),
            mdcv: child(&file, t, b"mdcv"),
            clli: child(&file, t, b"clli"),
            amve: child(&file, t, b"amve"),
            dvvc: child(&file, t, b"dvvC"),
            clap: video.clap,
            tapt,
        },
        audio: &copied,
        raw: raw.as_ref(),
    };
    let mut w = match MovieWriter::new(Vec::new(), &spec, &limits, &cancel) {
        Ok(w) => w,
        Err(Error::Malformed(_) | Error::Unsupported(_)) => return Ok(Outcome::Skip("spec")),
        Err(e) => return Err(format!("MovieWriter::new: {e}")),
    };
    let id = t.id;
    for (i, s) in all.iter().enumerate() {
        let next = all.get(i + 1).map_or(end, |n| n.dts);
        let Ok(duration) = u32::try_from(next.saturating_sub(s.dts).max(0)) else {
            return Ok(Outcome::Skip("duration"));
        };
        if i > 0 && s.sync {
            match push_audio(&mut w, &file, &mut queues, Some((s.dts, t.timescale))) {
                Ok(()) => {}
                Err(Error::Unsupported(_)) => return Ok(Outcome::Skip("audio")),
                Err(e) => return Err(format!("push audio: {e}")),
            }
            w.cut().map_err(|e| format!("cut: {e}"))?;
        }
        let ws = WriteSample {
            duration,
            cto: 0,
            flags: video_flags(s.sync, s.sync, false),
        };
        let Some(data) = slice(&file, s.range) else {
            return Ok(Outcome::Skip("sample-range"));
        };
        match w.push(id, ws, data) {
            Ok(()) => {}
            Err(Error::Unsupported(_)) => return Ok(Outcome::Skip("fragment")),
            Err(e) => return Err(format!("push: {e}")),
        }
    }
    match push_audio(&mut w, &file, &mut queues, None) {
        Ok(()) => {}
        Err(Error::Unsupported(_)) => return Ok(Outcome::Skip("audio")),
        Err(e) => return Err(format!("push audio: {e}")),
    }
    let (head, body) = w.finish().map_err(|e| format!("finish: {e}"))?;
    fs::write(output, [head, body].concat()).map_err(|e| format!("write: {e}"))?;
    Ok(Outcome::Written)
}
