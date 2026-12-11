//! The `mp4a` sample entry of a copied audio track. A version 0 entry (ISO/IEC 14496-12
//! 12.2.3.2) is kept. QuickTime stores AAC in a sound description of version 1 or 2 (16 and 36
//! more fixed bytes), with the `esds` in a `wave` child; [`written`] turns it into the version 0
//! entry with the same `esds` (docs/fmp4-writer.md, "QuickTime `mp4a` entries").

use crate::Error;
use crate::budget::Budget;

/// The bytes before the children in a version 0 entry, the box header included.
const V0: usize = 36;

const VERSION: Error = Error::Unsupported("mp4a version");
const CHILDREN: Error = Error::Unsupported("mp4a children");
const COUNT: Error = Error::Unsupported("mp4a esds count");
const FLAGS: Error = Error::Unsupported("mp4a flags");
const CHANNELS: Error = Error::Unsupported("mp4a channel count");
const RATE: Error = Error::Unsupported("mp4a rate");

/// The entry the copy carries for the source entry `b`, one whole `mp4a` box: `b` itself for
/// version 0 without a `wave` child, else the rewrite of version 1 or 2, charged to `budget`.
pub(crate) fn written(budget: &Budget<'_>, b: Vec<u8>) -> Result<Vec<u8>, Error> {
    let start = match u16_at(&b, 16) {
        Some(0) => {
            no_wave(&b)?;
            return Ok(b);
        }
        Some(1) => 52,
        Some(2) => 72,
        _ => return Err(VERSION),
    };
    let children = b.get(start..).ok_or(Error::Unsupported("mp4a size"))?;
    let v2 = start == 72;
    fixed_fields(&b, v2)?;
    let esds = find_esds(children)?;
    if v2 {
        let flags = u32_at(&b, 60);
        if flags != Some(0) && flags != object_type(esds) {
            return Err(FLAGS);
        }
    }
    let (channels, rate) = if v2 { format_v2(&b)? } else { format_v1(&b)? };

    // The entry gets shorter: 16 or 36 fixed bytes and the `wave` around the `esds` go.
    let mut out = budget.vec::<u8>(b.len())?;
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(b"mp4a");
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(b.get(14..16).unwrap_or_default());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&channels.to_be_bytes());
    out.extend_from_slice(&[0, 16, 0, 0, 0, 0]);
    out.extend_from_slice(&rate.to_be_bytes());
    let mut rest = children;
    while let Some((kind, whole, next)) = split(rest) {
        out.extend_from_slice(if kind == *b"wave" { esds } else { whole });
        rest = next;
    }
    let size = u32::try_from(out.len()).map_err(|_| Error::Unsupported("mp4a size"))?;
    if let Some(s) = out.first_chunk_mut::<4>() {
        *s = size.to_be_bytes();
    }
    budget.release(b.len());
    Ok(out)
}

/// A version 0 entry has no `wave` child. Bytes that are not a box end the scan, as for the
/// children of a visual entry.
fn no_wave(b: &[u8]) -> Result<(), Error> {
    let mut rest = b.get(V0..).unwrap_or_default();
    while let Some((kind, _, next)) = split(rest) {
        if kind == *b"wave" {
            return Err(Error::Unsupported("wave"));
        }
        rest = next;
    }
    Ok(())
}

/// The fixed fields whose one value says "AAC, one packet per frame" in a QuickTime entry; the
/// version 2 flags are checked after the children.
fn fixed_fields(b: &[u8], v2: bool) -> Result<(), Error> {
    let fields: [(bool, &'static str); 6] = [
        (b.get(8..14) == Some(&[0; 6][..]), "mp4a reserved"),
        (u16_at(b, 18) == Some(0), "mp4a revision"),
        (u32_at(b, 20) == Some(0), "mp4a vendor"),
        (u16_at(b, 26) == Some(16), "mp4a sample size"),
        (u16_at(b, 28) == Some(0xFFFE), "mp4a compression id"),
        (u16_at(b, 30) == Some(0), "mp4a packet size"),
    ];
    if let Some((_, what)) = fields.iter().find(|(ok, _)| !ok) {
        return Err(Error::Unsupported(what));
    }
    // Channel count, sample rate, `sizeOfStructOnly`, `always7F000000`, `constBitsPerChannel`
    // and `constBytesPerAudioPacket`.
    let v2_ok = u16_at(b, 24) == Some(3)
        && u32_at(b, 32) == Some(0x0001_0000)
        && u32_at(b, 36) == Some(72)
        && u32_at(b, 52) == Some(0x7F00_0000)
        && u32_at(b, 56) == Some(0)
        && u32_at(b, 64) == Some(0);
    if v2 && !v2_ok {
        return Err(Error::Unsupported("mp4a v2 fields"));
    }
    Ok(())
}

/// The one `esds` of a version 1 or 2 entry, a direct child or in the one `wave`.
fn find_esds(mut rest: &[u8]) -> Result<&[u8], Error> {
    let (mut esds, mut count) = (None, 0usize);
    let mut wave = None;
    while !rest.is_empty() {
        let (kind, whole, next) = split(rest).ok_or(CHILDREN)?;
        match &kind {
            [0, 0, 0, 0] => return Err(CHILDREN),
            b"esds" => {
                esds = Some(whole);
                count = count.saturating_add(1);
            }
            b"wave" => {
                let inner = in_wave(whole.get(8..).unwrap_or_default())?;
                if wave.replace(inner.1).is_some() {
                    return Err(CHILDREN);
                }
                esds = inner.0.or(esds);
                count = count.saturating_add(inner.1);
            }
            _ => {}
        }
        rest = next;
    }
    match esds {
        Some(_) if count == 1 && wave == Some(0) => Err(CHILDREN),
        Some(e) if count == 1 => Ok(e),
        _ => Err(COUNT),
    }
}

/// The last `esds` in the payload of a `wave` and how many there are. Besides them it holds at
/// most one `frma` and one `mp4a` of fixed content, then at most the terminator (size 8, type 0).
fn in_wave(mut rest: &[u8]) -> Result<(Option<&[u8]>, usize), Error> {
    let (mut esds, mut count) = (None, 0usize);
    let (mut frma, mut mp4a) = (false, false);
    while !rest.is_empty() {
        let (kind, whole, next) = split(rest).ok_or(CHILDREN)?;
        let payload = whole.get(8..).unwrap_or_default();
        let ok = match &kind {
            b"esds" => {
                esds = Some(whole);
                count = count.saturating_add(1);
                true
            }
            b"frma" => !std::mem::replace(&mut frma, true) && payload == b"mp4a",
            b"mp4a" => !std::mem::replace(&mut mp4a, true) && payload == [0; 4],
            [0, 0, 0, 0] => payload.is_empty() && next.is_empty(),
            _ => false,
        };
        if !ok {
            return Err(CHILDREN);
        }
        rest = next;
    }
    Ok((esds, count))
}

/// The channel count and the 16.16 sample rate of a version 1 entry.
fn format_v1(b: &[u8]) -> Result<(u16, u32), Error> {
    let channels = u16_at(b, 24).filter(|&c| c > 0).ok_or(CHANNELS)?;
    let rate = u32_at(b, 32)
        .filter(|&r| r > 0xFFFF && r & 0xFFFF == 0)
        .ok_or(RATE)?;
    Ok((channels, rate))
}

/// The same of a version 2 entry: `numAudioChannels`, and `audioSampleRate`, an `f64`.
fn format_v2(b: &[u8]) -> Result<(u16, u32), Error> {
    let channels = u32_at(b, 48)
        .and_then(|c| u16::try_from(c).ok())
        .filter(|&c| c > 0)
        .ok_or(CHANNELS)?;
    let rate = b
        .get(40..)
        .and_then(|b| b.first_chunk::<8>())
        .and_then(|&r| whole_u16(f64::from_be_bytes(r)))
        .filter(|&r| r > 0)
        .ok_or(RATE)?;
    Ok((channels, u32::from(rate) << 16))
}

/// `x` when it is a whole number that fits 16 bits: the `u16` with exactly its value.
fn whole_u16(x: f64) -> Option<u16> {
    let (mut lo, mut hi) = (0u16, u16::MAX);
    while lo < hi {
        let mid = lo.midpoint(hi);
        if f64::from(mid) < x {
            lo = mid.saturating_add(1);
        } else {
            hi = mid;
        }
    }
    (f64::from(lo) == x).then_some(lo)
}

/// The first `audioObjectType` (ISO/IEC 14496-3 1.6.2.1) in the `esds` box `b`, when its
/// `DecoderConfigDescriptor` is of MPEG-4 audio (ISO/IEC 14496-1 7.2.6.5, 7.2.6.6).
fn object_type(b: &[u8]) -> Option<u32> {
    let es = descriptor(b.get(12..)?, 3)?;
    let flags = *es.get(2)?;
    let mut rest = es.get(3..)?;
    if flags & 0x80 != 0 {
        rest = rest.get(2..)?;
    }
    if flags & 0x40 != 0 {
        let (&n, url) = rest.split_first()?;
        rest = url.get(usize::from(n)..)?;
    }
    if flags & 0x20 != 0 {
        rest = rest.get(2..)?;
    }
    let config = descriptor(rest, 4)?;
    if config.first() != Some(&0x40) {
        return None;
    }
    let asc = descriptor(config.get(13..)?, 5)?;
    let bits = u16::from_be_bytes([*asc.first()?, asc.get(1).copied().unwrap_or(0)]);
    match bits >> 11 {
        31 if asc.len() > 1 => Some(u32::from((bits >> 5) & 0x3F).saturating_add(32)),
        31 => None,
        t => Some(u32::from(t)),
    }
}

/// The payload of the descriptor of tag `tag` at the start of `b`: a size of 1 to 4 bytes, 7 bits
/// each.
fn descriptor(b: &[u8], tag: u8) -> Option<&[u8]> {
    let (&t, mut rest) = b.split_first()?;
    if t != tag {
        return None;
    }
    let mut size = 0usize;
    for _ in 0..4 {
        let (&x, next) = rest.split_first()?;
        rest = next;
        size = (size << 7) | usize::from(x & 0x7F);
        if x & 0x80 == 0 {
            return rest.get(..size);
        }
    }
    None
}

/// The first box of `b` with a 32-bit size: its type, the whole box and the bytes after it.
fn split(b: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    let size = usize::try_from(u32_at(b, 0)?).ok().filter(|&s| s >= 8)?;
    let (whole, rest) = b.split_at_checked(size)?;
    Some((*whole.get(4..)?.first_chunk::<4>()?, whole, rest))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..)?.first_chunk::<2>().map(|x| u16::from_be_bytes(*x))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?.first_chunk::<4>().map(|x| u32::from_be_bytes(*x))
}
