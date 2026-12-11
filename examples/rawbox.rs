//! Test-only helper of the fragmented MP4 writer oracle (docs/parity.md, "Fragmented MP4 writer",
//! gate 8f). CI only.
//!
//! ```text
//! rawbox insert <in.mp4> <out.mp4>
//! rawbox dump <file> <dir>
//! rawbox hdlr <file>
//! ```
//!
//! `hdlr` prints, for each track of `<file>` in order of track id, `<id> <hex>`: the whole
//! `mdia/hdlr` box of the track in lower-case hex, one line per track (gate 8g).
//!
//! `insert` takes an MP4 whose last top-level box is `moov` (as ffmpeg writes it without
//! `+faststart`) and adds synthetic boxes: a `tapt` (`clef`, `prof`, `enof`) and a `udta` (`©nam`)
//! at the end of the first `trak`, a `meta` (`hdlr` `mdta`, `keys` and `ilst` with the one key
//! `com.example.synthetic`) at the end of `moov`, and a top-level `uuid` after `moov`. No sample
//! moves: `mdat` is before `moov`.
//!
//! `dump` parses a file with `isobmff::parse_movie` and writes into `<dir>` each box that
//! `isobmff::RawHead::read` copies, whole, one file per box named `<level>.<type>.<n>`: level `top`,
//! `moov` or `trak<i>` (i the 1-based track index), type `udta`, `uuid` or `meta` (a `meta` in a
//! `udta` is part of that `udta`), n from 0 per level and type. Per track with a `tapt` it also
//! writes `trak<i>.tapt`, one line per child: type, version, flags, width, height (16.16, hex).

use std::fs;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use isobmff::{Extent, Limits};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let r = match args.as_slice() {
        [_, cmd, a, b] if cmd == "insert" => insert(a, b),
        [_, cmd, a, b] if cmd == "dump" => dump(a, b),
        [_, cmd, a] if cmd == "hdlr" => hdlr(a),
        _ => Err("usage: rawbox insert <in> <out> | dump <file> <dir> | hdlr <file>".into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rawbox: {e}");
            ExitCode::FAILURE
        }
    }
}

/// A box of type `kind` around `payload`.
fn boxed(kind: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>, String> {
    let size = payload
        .len()
        .checked_add(8)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("box size")?;
    Ok([&size.to_be_bytes()[..], &kind[..], payload].concat())
}

/// A box: its type and its whole bytes.
type BoxRef<'a> = ([u8; 4], &'a [u8]);

/// The boxes of `data`, (type, whole box); 32-bit sizes only.
fn boxes(data: &[u8]) -> Result<Vec<BoxRef<'_>>, String> {
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let [s0, s1, s2, s3, k0, k1, k2, k3] = *rest.first_chunk::<8>().ok_or("box header")?;
        let size =
            usize::try_from(u32::from_be_bytes([s0, s1, s2, s3])).map_err(|e| e.to_string())?;
        if size < 8 {
            return Err("box size below 8 (0 and 64-bit sizes are not handled)".into());
        }
        let (b, r) = rest.split_at_checked(size).ok_or("box past the end")?;
        out.push(([k0, k1, k2, k3], b));
        rest = r;
    }
    Ok(out)
}

fn tapt() -> Result<Vec<u8>, String> {
    let mut p = Vec::new();
    for (kind, w, h) in [
        (b"clef", 0x0280_0000u32, 0x0168_0000u32),
        (b"prof", 0x027F_8000, 0x0168_0000),
        (b"enof", 0x0280_0000, 0x0170_0000),
    ] {
        p.extend(boxed(
            kind,
            &[[0u8; 4], w.to_be_bytes(), h.to_be_bytes()].concat(),
        )?);
    }
    boxed(b"tapt", &p)
}

/// A `udta` with a QuickTime `©nam` string (length, language `und`, text).
fn udta() -> Result<Vec<u8>, String> {
    let name = b"fmp4w raw track";
    let len = u16::try_from(name.len()).map_err(|e| e.to_string())?;
    let nam = boxed(
        &[0xA9, b'n', b'a', b'm'],
        &[&len.to_be_bytes()[..], &0x55C4u16.to_be_bytes(), name].concat(),
    )?;
    boxed(b"udta", &nam)
}

/// A QuickTime `mdta` `meta`: one key and its UTF-8 value.
fn meta() -> Result<Vec<u8>, String> {
    // version and flags, pre_defined, handler type, 3 reserved words, an empty name
    let hdlr = boxed(b"hdlr", &[&[0u8; 8][..], b"mdta", &[0u8; 13]].concat())?;
    // a key entry has the layout of a box: size, namespace, value
    let key = boxed(b"mdta", b"com.example.synthetic")?;
    let keys = boxed(
        b"keys",
        &[&[0u8, 0, 0, 0, 0, 0, 0, 1][..], &key[..]].concat(),
    )?;
    let data = boxed(
        b"data",
        &[&[0u8, 0, 0, 1, 0, 0, 0, 0][..], b"raw meta"].concat(),
    )?;
    let ilst = boxed(b"ilst", &boxed(&1u32.to_be_bytes(), &data)?)?;
    boxed(
        b"meta",
        &[&[0u8; 4][..], &hdlr[..], &keys[..], &ilst[..]].concat(),
    )
}

fn insert(input: &str, output: &str) -> Result<(), String> {
    let file = fs::read(input).map_err(|e| format!("read: {e}"))?;
    let top = boxes(&file)?;
    let (kind, moov) = top.last().ok_or("empty file")?;
    if kind != b"moov" {
        return Err("the last top-level box is not moov".into());
    }
    let head = file
        .len()
        .checked_sub(moov.len())
        .and_then(|n| file.get(..n))
        .ok_or("moov")?;
    let mut body = Vec::new();
    let mut done = false;
    for (k, b) in boxes(moov.get(8..).ok_or("moov")?)? {
        if &k == b"trak" && !done {
            done = true;
            let payload = b.get(8..).ok_or("trak")?;
            body.extend(boxed(
                b"trak",
                &[payload, &tapt()?[..], &udta()?[..]].concat(),
            )?);
        } else {
            body.extend_from_slice(b);
        }
    }
    if !done {
        return Err("no trak".into());
    }
    body.extend(meta()?);
    let uuid = boxed(b"uuid", b"isobmff-rs-synthraw uuid box")?;
    fs::write(
        output,
        [head, &boxed(b"moov", &body)?[..], &uuid[..]].concat(),
    )
    .map_err(|e| format!("write: {e}"))
}

fn slice(file: &[u8], e: Extent) -> Option<&[u8]> {
    let start = usize::try_from(e.offset).ok()?;
    let end = usize::try_from(e.end()?).ok()?;
    file.get(start..end)
}

fn hdlr(input: &str) -> Result<(), String> {
    let file = fs::read(input).map_err(|e| format!("read: {e}"))?;
    let movie = isobmff::parse_movie(&file, &Limits::default(), &AtomicBool::new(false))
        .map_err(|e| format!("parse_movie: {e}"))?;
    let mut lines = Vec::new();
    for t in &movie.tracks {
        let b = slice(&file, t.hdlr).ok_or("hdlr past the end")?;
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        lines.push((t.id, hex));
    }
    lines.sort();
    for (id, hex) in lines {
        println!("{id} {hex}");
    }
    Ok(())
}

fn dump(input: &str, dir: &str) -> Result<(), String> {
    let file = fs::read(input).map_err(|e| format!("read: {e}"))?;
    let movie = isobmff::parse_movie(&file, &Limits::default(), &AtomicBool::new(false))
        .map_err(|e| format!("parse_movie: {e}"))?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir: {e}"))?;
    let mut levels = vec![
        ("top".to_string(), &movie.top),
        ("moov".to_string(), &movie.moov),
    ];
    for (i, t) in movie.tracks.iter().enumerate() {
        levels.push((format!("trak{}", i.saturating_add(1)), &t.raw));
    }
    for (level, raw) in levels {
        let metas: Vec<Extent> = raw
            .meta
            .iter()
            .filter(|m| !m.in_udta)
            .map(|m| m.whole)
            .collect();
        for (kind, list) in [("udta", &raw.udta), ("uuid", &raw.uuid), ("meta", &metas)] {
            for (n, e) in list.iter().enumerate() {
                let b = slice(&file, *e).ok_or("box past the end")?;
                fs::write(format!("{dir}/{level}.{kind}.{n}"), b)
                    .map_err(|e| format!("write: {e}"))?;
            }
        }
        let mut lines = String::new();
        for c in raw.tapt.iter().flat_map(|t| &t.children) {
            let kind = String::from_utf8_lossy(&c.kind.0);
            lines += &match c.dims {
                Some((v, f, w, h)) => format!("{kind} {v} {f:06x} {w:08x} {h:08x}\n"),
                None => format!("{kind} short\n"),
            };
        }
        if !raw.tapt.is_empty() {
            fs::write(format!("{dir}/{level}.tapt"), lines).map_err(|e| format!("write: {e}"))?;
        }
    }
    Ok(())
}
