//! The `mp4a` sample entry of a copied audio track. A version 0 entry (ISO/IEC 14496-12
//! 12.2.3.2) is kept. QuickTime stores AAC in a sound description of version 1 or 2 (16 and 36
//! more fixed bytes), with the `esds` in a `wave` child; [`written`] turns it into the version 0
//! entry with the same `esds` (docs/fmp4-writer.md, "QuickTime `mp4a` entries").

use crate::Error;
use crate::budget::Budget;

/// The bytes before the children in a version 0 entry, the box header included.
const V0: usize = 36;

const VERSION: Error = Error::Unsupported("mp4a version");
const SIZE: Error = Error::Unsupported("mp4a size");
const CHILDREN: Error = Error::Unsupported("mp4a children");
const COUNT: Error = Error::Unsupported("mp4a esds count");
const FLAGS: Error = Error::Unsupported("mp4a flags");
const CHANNELS: Error = Error::Unsupported("mp4a channel count");
const RATE: Error = Error::Unsupported("mp4a rate");
const CHAN: Error = Error::Unsupported("chan");

/// The entry the copy carries for the source entry `b`, one whole `mp4a` box: `b` itself for
/// version 0 without a `wave` child, else the rewrite of version 1 or 2, charged to `budget`.
pub(crate) fn written(budget: &Budget<'_>, b: Vec<u8>) -> Result<Vec<u8>, Error> {
    let start = match u16_at(&b, 16) {
        // Shorter than its fixed part: not an entry a reader can use.
        Some(0) if b.len() < V0 => return Err(SIZE),
        Some(0) => {
            no_wave(&b)?;
            chan(b.get(V0..).unwrap_or_default(), None)?;
            return Ok(b);
        }
        Some(1) => 52,
        Some(2) => 72,
        _ => return Err(VERSION),
    };
    let children = b.get(start..).ok_or(SIZE)?;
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
    chan(children, Some(esds))?;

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
    let size = u32::try_from(out.len()).map_err(|_| SIZE)?;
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

/// The `AudioSpecificConfig` in the `esds` box `b`, when its `DecoderConfigDescriptor` is of
/// MPEG-4 audio (ISO/IEC 14496-1 7.2.6.5, 7.2.6.6).
fn asc(b: &[u8]) -> Option<&[u8]> {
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
    descriptor(config.get(13..)?, 5)
}

/// The first `audioObjectType` (ISO/IEC 14496-3 1.6.2.1) in the `esds` box `b`.
fn object_type(b: &[u8]) -> Option<u32> {
    let asc = asc(b)?;
    let bits = u16::from_be_bytes([*asc.first()?, asc.get(1).copied().unwrap_or(0)]);
    match bits >> 11 {
        31 if asc.len() > 1 => Some(u32::from((bits >> 5) & 0x3F).saturating_add(32)),
        31 => None,
        t => Some(u32::from(t)),
    }
}

/// A `chan` that is a direct child of the entry `children` must give the order of the `esds`
/// `channelConfiguration` (docs/fmp4-writer.md, the `chan` rule). `esds` is the one of a version 1
/// or 2 entry; for version 0 it is the one direct `esds`.
fn chan(children: &[u8], esds: Option<&[u8]>) -> Result<(), Error> {
    let (mut chan, mut direct, mut count) = (None, None, 0usize);
    let mut rest = children;
    while let Some((kind, whole, next)) = split(rest) {
        match &kind {
            b"chan" => {
                if chan.replace(whole).is_some() {
                    return Err(CHAN);
                }
            }
            b"esds" => {
                direct = Some(whole);
                count = count.saturating_add(1);
            }
            _ => {}
        }
        rest = next;
    }
    let Some(chan) = chan else {
        return Ok(());
    };
    let n = u32_at(chan, 20)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| n.checked_mul(20))
        .and_then(|n| n.checked_add(24));
    if chan.get(8) != Some(&0) || n != Some(chan.len()) {
        return Err(Error::Malformed("chan"));
    }
    let esds = esds.or(direct.filter(|_| count == 1));
    let order = esds
        .and_then(asc)
        .and_then(channel_config)
        .and_then(config_order)
        .ok_or(CHAN)?;
    if agrees(chan, order) {
        Ok(())
    } else {
        Err(CHAN)
    }
}

/// Whether the labels of the `chan` box `b` (its size is checked) are `order`.
fn agrees(b: &[u8], order: &[u32]) -> bool {
    let (Some(tag), Some(bitmap)) = (u32_at(b, 12), u32_at(b, 16)) else {
        return false;
    };
    match tag {
        // A mono label 42 is the C of configuration 1.
        0 => b
            .get(24..)
            .unwrap_or_default()
            .as_chunks::<20>()
            .0
            .iter()
            .map(|d| u32_at(d, 0).map(|l| if order.len() == 1 && l == 42 { 3 } else { l }))
            .eq(order.iter().copied().map(Some)),
        0x0001_0000 => {
            bitmap >> 18 == 0
                && (0..18u32)
                    .filter(|&k| bitmap.checked_shr(k).is_some_and(|x| x & 1 == 1))
                    .map(|k| k.saturating_add(1))
                    .eq(order.iter().copied())
        }
        _ => tag_order(tag) == Some(order),
    }
}

/// The labels of the layout tags that can agree with an AAC order.
fn tag_order(tag: u32) -> Option<&'static [u32]> {
    match tag {
        0x0064_0001 => Some(&[3]),
        0x0065_0002 => Some(&[1, 2]),
        0x0072_0003 => Some(&[3, 1, 2]),
        0x0074_0004 => Some(&[3, 1, 2, 9]),
        0x0078_0005 => Some(&[3, 1, 2, 5, 6]),
        0x007C_0006 => Some(&[3, 1, 2, 5, 6, 4]),
        0x008E_0007 => Some(&[3, 1, 2, 5, 6, 9, 4]),
        0x007F_0008 => Some(&[3, 7, 8, 1, 2, 5, 6, 4]),
        _ => None,
    }
}

/// The default order of an AAC `channelConfiguration` (ISO/IEC 14496-3 Table 1.19) as CoreAudio
/// labels; none for 0 (a `program_config_element`) and 8 or above.
fn config_order(config: u32) -> Option<&'static [u32]> {
    match config {
        1 => Some(&[3]),
        2 => Some(&[1, 2]),
        3 => Some(&[3, 1, 2]),
        4 => Some(&[3, 1, 2, 9]),
        5 => Some(&[3, 1, 2, 5, 6]),
        6 => Some(&[3, 1, 2, 5, 6, 4]),
        7 => Some(&[3, 7, 8, 1, 2, 5, 6, 4]),
        _ => None,
    }
}

/// The `channelConfiguration` of the `AudioSpecificConfig` `asc`: after the `audioObjectType` and
/// the `samplingFrequencyIndex` with their escapes.
fn channel_config(asc: &[u8]) -> Option<u32> {
    let mut at = 0usize;
    if bits(asc, &mut at, 5)? == 31 {
        bits(asc, &mut at, 6)?;
    }
    if bits(asc, &mut at, 4)? == 15 {
        bits(asc, &mut at, 24)?;
    }
    bits(asc, &mut at, 4)
}

/// The next `n` bits of `b` from bit `at`, most significant first.
fn bits(b: &[u8], at: &mut usize, n: usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..n {
        let byte = b.get(*at / 8)?;
        let bit = byte.checked_shr(7u32.saturating_sub(u32::try_from(*at % 8).ok()?))?;
        v = (v << 1) | u32::from(bit & 1);
        *at = at.saturating_add(1);
    }
    Some(v)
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
    b.get(at..)?
        .first_chunk::<2>()
        .map(|x| u16::from_be_bytes(*x))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..)?
        .first_chunk::<4>()
        .map(|x| u32::from_be_bytes(*x))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::Limits;

    fn bx(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let size = u32::try_from(body.len() + 8).unwrap();
        [&size.to_be_bytes()[..], kind, &body].concat()
    }

    fn go(b: Vec<u8>) -> Result<Vec<u8>, Error> {
        let cancel = AtomicBool::new(false);
        written(&Budget::new(&Limits::default(), &cancel), b)
    }

    fn refused(b: Vec<u8>, what: &'static str) {
        assert_eq!(go(b), Err(Error::Unsupported(what)));
    }

    /// An `esds` of the `objectTypeIndication` `object` and the `AudioSpecificConfig` `asc`, with
    /// the ES flags and their fields `es`; every descriptor size takes 2 bytes.
    fn esds_of(es: &[u8], object: u8, asc: &[u8]) -> Vec<u8> {
        let d = |tag: u8, body: &[u8]| {
            let n = u8::try_from(body.len()).unwrap();
            [&[tag, 0x80, n][..], body].concat()
        };
        let config = [&[object, 0x15][..], &[0; 11], &d(5, asc)].concat();
        let es = [&[0, 1][..], es, &d(4, &config), &d(6, &[2])].concat();
        bx(b"esds", &[&[0; 4], &d(3, &es)])
    }

    /// AAC LC at 48 kHz.
    fn esds() -> Vec<u8> {
        esds_of(&[0], 0x40, &[0x11, 0x90])
    }

    /// The `wave` as ffmpeg writes it.
    fn wave() -> Vec<u8> {
        let mp4a = bx(b"mp4a", &[&[0; 4]]);
        bx(
            b"wave",
            &[&bx(b"frma", &[b"mp4a"]), &mp4a, &esds(), &bx(&[0; 4], &[])],
        )
    }

    /// The fields of every version up to the channel count, with the `data_reference_index` 3.
    fn start(version: u8) -> [u8; 16] {
        [0, 0, 0, 0, 0, 0, 0, 3, 0, version, 0, 0, 0, 0, 0, 0]
    }

    fn v0(channels: u8, rate: u32, children: &[u8]) -> Vec<u8> {
        let rate = (rate << 16).to_be_bytes();
        let format = [0, channels, 0, 16, 0, 0, 0, 0];
        bx(b"mp4a", &[&start(0), &format, &rate, children])
    }

    /// Version 1, stereo at 44.1 kHz, with the packet sizes ffmpeg writes.
    fn v1(children: &[u8]) -> Vec<u8> {
        let rate = (44100u32 << 16).to_be_bytes();
        let sizes = [0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
        let format = [0, 2, 0, 16, 0xFF, 0xFE, 0, 0];
        bx(b"mp4a", &[&start(1), &format, &rate, &sizes, children])
    }

    /// Version 2, 6 channels at 48 kHz.
    fn v2(flags: u8, children: &[u8]) -> Vec<u8> {
        let format = [0, 3, 0, 16, 0xFF, 0xFE, 0, 0, 0, 1, 0, 0, 0, 0, 0, 72];
        let rate = 48000f64.to_be_bytes();
        let rest = [
            0, 0, 0, 6, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, flags, 0, 0, 0, 0, 0, 0, 4, 0,
        ];
        bx(b"mp4a", &[&start(2), &format, &rate, &rest, children])
    }

    /// `b` with `bytes` at `at`.
    fn patched(mut b: Vec<u8>, at: usize, bytes: &[u8]) -> Vec<u8> {
        b[at..at + bytes.len()].copy_from_slice(bytes);
        b
    }

    #[test]
    fn version_0_kept() {
        let e = v0(2, 48000, &esds());
        assert_eq!(go(e.clone()), Ok(e));
        // Bytes after the children that are not a box.
        let e = v0(2, 48000, &[&esds()[..], &[0; 3]].concat());
        assert_eq!(go(e.clone()), Ok(e));
        refused(v0(2, 48000, &[esds(), wave()].concat()), "wave");
    }

    #[test]
    fn versions_1_and_2_rewritten() {
        // A `Stereo` `chan`, the order of the `esds` (configuration 2).
        let chan = bx(b"chan", &[&[0, 0, 0, 0, 0, 0x65, 0, 2], &[0; 8]]);
        let btrt = bx(b"btrt", &[&[9; 12]]);
        let source = [&chan[..], &wave(), &btrt].concat();
        let want = [&chan[..], &esds(), &btrt].concat();
        assert_eq!(go(v1(&source)), Ok(v0(2, 44100, &want)));
        assert_eq!(go(v2(0, &source)), Ok(v0(6, 48000, &want)));
        // A direct `esds`, and a `wave` that holds nothing else.
        assert_eq!(go(v1(&esds())), Ok(v0(2, 44100, &esds())));
        let bare = bx(b"wave", &[&esds()]);
        assert_eq!(go(v2(0, &bare)), Ok(v0(6, 48000, &esds())));
        // The packet sizes of both versions can have any value.
        let e = patched(v1(&esds()), 36, &[0xAB; 16]);
        assert_eq!(go(e), Ok(v0(2, 44100, &esds())));
        let e = patched(v2(0, &esds()), 68, &[0xAB; 4]);
        assert_eq!(go(e), Ok(v0(6, 48000, &esds())));
    }

    #[test]
    fn chan_of_versions_1_and_2() {
        // The ffmpeg case: a 5.1 bitmap (0x3F) against configuration 2, the `esds` in `wave`.
        let body = [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0x3F, 0, 0, 0, 0];
        let bad = bx(b"chan", &[&body]);
        refused(v1(&[&bad[..], &wave()].concat()), "chan");
        refused(v2(0, &[&bad[..], &wave()].concat()), "chan");
        // Version 1 of the `chan` box.
        let v = bx(b"chan", &[&[1, 0, 0, 0, 0, 0x65, 0, 2], &[0; 8]]);
        let e = v1(&[&v[..], &wave()].concat());
        assert_eq!(go(e), Err(Error::Malformed("chan")));
    }

    #[test]
    fn channel_config_escapes() {
        // AAC LC, 48 kHz, configuration 2.
        assert_eq!(channel_config(&[0x11, 0x90]), Some(2));
        // `audioObjectType` 42 (31, then 10), `samplingFrequencyIndex` 3, configuration 2.
        assert_eq!(channel_config(&[0xF9, 0x46, 0x40]), Some(2));
        // `audioObjectType` 2, `samplingFrequencyIndex` 15 with the rate 48000, configuration 2.
        assert_eq!(channel_config(&[0x17, 0x80, 0x5D, 0xC0, 0x10]), Some(2));
        assert_eq!(channel_config(&[0x17, 0x80, 0x5D, 0xC0]), None);
    }

    #[test]
    fn fixed_fields_refused() {
        refused(patched(v1(&wave()), 16, &[0, 3]), "mp4a version");
        refused(bx(b"mp4a", &[&[0; 6]]), "mp4a version");
        let cut = |b: Vec<u8>, n: usize| bx(b"mp4a", &[&b[8..n]]);
        refused(cut(v1(&[]), 51), "mp4a size");
        refused(cut(v2(0, &[]), 71), "mp4a size");
        refused(cut(v0(2, 48000, &[]), 35), "mp4a size");
        refused(cut(v0(2, 48000, &[]), 18), "mp4a size");
        for (at, bytes, what) in [
            (13, &[1][..], "mp4a reserved"),
            (19, &[1][..], "mp4a revision"),
            (20, &b"appl"[..], "mp4a vendor"),
            (27, &[8][..], "mp4a sample size"),
            (28, &[0xFF, 0xFF][..], "mp4a compression id"),
            (28, &[0, 0][..], "mp4a compression id"),
            (31, &[1][..], "mp4a packet size"),
        ] {
            refused(patched(v1(&wave()), at, bytes), what);
            refused(patched(v2(0, &wave()), at, bytes), what);
        }
        for at in [25, 35, 39, 55, 59, 67] {
            refused(patched(v2(0, &wave()), at, &[1]), "mp4a v2 fields");
        }
    }

    #[test]
    fn children_refused() {
        let end = bx(&[0; 4], &[]);
        let frma = bx(b"frma", &[b"mp4a"]);
        let inner = bx(b"mp4a", &[&[0; 4]]);
        let in_wave = |parts: &[&[u8]]| bx(b"wave", parts);
        for children in [
            // A terminator outside `wave`, bytes that are not a box, a box past the end.
            [esds(), end.clone()].concat(),
            [&esds()[..], &[0; 3]].concat(),
            [&esds()[..], &[0, 0, 0, 9], b"chan"].concat(),
            // Two `wave`; one without an `esds` next to a direct one.
            [wave(), wave()].concat(),
            [esds(), in_wave(&[&frma])].concat(),
            // In `wave`: a second `frma` or `mp4a`, other payloads, another box, a box after
            // the terminator.
            in_wave(&[&frma, &frma, &esds()]),
            in_wave(&[&inner, &inner, &esds()]),
            in_wave(&[&bx(b"frma", &[b"alac"]), &esds()]),
            in_wave(&[&bx(b"mp4a", &[&[0, 0, 0, 1]]), &esds()]),
            in_wave(&[&esds(), &bx(b"enda", &[&[0; 2]])]),
            in_wave(&[&end, &esds()]),
            in_wave(&[&esds(), &bx(&[0; 4], &[&[0]])]),
        ] {
            refused(v1(&children), "mp4a children");
            refused(v2(0, &children), "mp4a children");
        }
        for children in [
            Vec::new(),
            in_wave(&[&frma, &inner, &end]),
            [esds(), esds()].concat(),
            [esds(), wave()].concat(),
            in_wave(&[&esds(), &esds()]),
        ] {
            refused(v1(&children), "mp4a esds count");
            refused(v2(0, &children), "mp4a esds count");
        }
    }

    #[test]
    fn flags_of_version_2() {
        assert_eq!(go(v2(2, &wave())), Ok(v0(6, 48000, &esds())));
        refused(v2(5, &wave()), "mp4a flags");
        // The optional ES fields, and the escape: object type 32 + 10.
        let e = esds_of(&[0xE0, 0, 9, 2, b'u', b'r', 0, 7], 0x40, &[0xF9, 0x40]);
        assert_eq!(go(v2(42, &e)), Ok(v0(6, 48000, &e)));
        refused(v2(2, &e), "mp4a flags");
        // An `esds` that gives no object type: not MPEG-4 audio, no config, cut descriptors.
        for e in [
            esds_of(&[0], 0x6B, &[0x11, 0x90]),
            esds_of(&[0], 0x40, &[]),
            esds_of(&[0], 0x40, &[0xF8]),
            bx(b"esds", &[&[0; 4], &[3, 5, 0, 1, 0]]),
            bx(b"esds", &[]),
        ] {
            refused(v2(2, &e), "mp4a flags");
            assert_eq!(go(v2(0, &e)), Ok(v0(6, 48000, &e)));
        }
    }

    #[test]
    fn format_refused() {
        refused(patched(v1(&wave()), 24, &[0, 0]), "mp4a channel count");
        for rate in [0, 0xFFFF, (44100 << 16) + 1] {
            let rate = u32::to_be_bytes(rate);
            refused(patched(v1(&wave()), 32, &rate), "mp4a rate");
        }
        for channels in [0, 65536] {
            let channels = u32::to_be_bytes(channels);
            let e = patched(v2(0, &wave()), 48, &channels);
            refused(e, "mp4a channel count");
        }
        let rate = |r: f64| go(patched(v2(0, &esds()), 40, &r.to_be_bytes()));
        assert_eq!(rate(1.0), Ok(v0(6, 1, &esds())));
        assert_eq!(rate(65535.0), Ok(v0(6, 65535, &esds())));
        let bad = Err(Error::Unsupported("mp4a rate"));
        for r in [0.0, -48000.0, 44099.5, 65536.0, 96000.0, f64::NAN] {
            assert_eq!(rate(r), bad, "{r}");
        }
        assert_eq!(rate(f64::INFINITY), bad);
    }
}
