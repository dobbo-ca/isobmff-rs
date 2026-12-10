//! Raw extents of the boxes a copier carries byte for byte: `udta`, `meta`, `uuid`, `tref` and
//! `tapt` at the file, `moov` and `trak` levels, and the `meta` boxes of `moof` and `traf`. The
//! extents are the product; only `meta` (its `hdlr`, `keys`, `ilst` and the file-offset fact of
//! its `iloc`) and `tapt` are read, and nothing here fails a file for what is in them.

use super::{handler, push, whole};
use crate::boxes::{BoxHeader, Boxes, Ctx, Cur, be32, count_children, full_header};
use crate::{Error, Extent, FourCc};

/// The raw boxes of one level: the file (top-level boxes), `moov` (its children) or one `trak`.
/// Extents are whole boxes (header included), absolute file offsets, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawBoxes {
    /// Every `udta` (more than one is a fact the caller may reject).
    pub udta: Vec<Extent>,
    /// Every `meta`: a child of the level, or of a `udta` of the level ([`MetaBox::in_udta`]).
    pub meta: Vec<MetaBox>,
    /// Every `uuid`.
    pub uuid: Vec<Extent>,
    /// Every `tref`; `trak` level only, empty at the others.
    pub tref: Vec<Extent>,
    /// Every `tapt`; `trak` level only, empty at the others.
    pub tapt: Vec<Tapt>,
}

/// A `meta` box: its form and the extents of the children a copier compares. The payloads of
/// `keys` and `ilst` are not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaBox {
    /// The whole `meta` box.
    pub whole: Extent,
    /// The handler type of the `hdlr` child (`mdta`, `mdir`, ...); `None` without one.
    pub handler: Option<FourCc>,
    /// The `keys` children (QuickTime metadata keys), whole boxes.
    pub keys: Vec<Extent>,
    /// The `ilst` children, whole boxes.
    pub ilst: Vec<Extent>,
    /// How the children start: after a FullBox word, at the payload, or not readable.
    pub form: MetaForm,
    /// `Some(true)`: an `iloc` item has an extent with construction method 0, whatever its
    /// length (length 0 is "to the end of the file", so still a file offset). `Some(false)`:
    /// every `iloc` was read and none has such an extent (an extent count of 0 included), or
    /// there is no `iloc`. `None`: the box could not be read (form `Unknown`, or an `iloc` that
    /// does not parse). With several `iloc`, any `Some(true)` wins, then any `None`.
    pub iloc_file_offset: Option<bool>,
    /// The `meta` is a child of a `udta` of the level, not of the level itself.
    pub in_udta: bool,
}

/// The first word of a `meta` payload: how its children start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaForm {
    /// A zero word (version 0, flags 0) precedes the children (ISO, iTunes).
    FullBox,
    /// The children start at the payload (QuickTime `mdta`): the first word is a child size of
    /// 8 or more, and the children tile the payload.
    Plain,
    /// The first word fits neither (a non-zero version or flags that are not a child size, or
    /// a payload under 4 bytes): no children are read. A fact, not an error.
    Unknown,
}

/// A `tapt` (QuickTime track aperture mode dimensions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tapt {
    /// The whole `tapt` box.
    pub whole: Extent,
    /// Its children (`clef`, `prof`, `enof`, or anything else), in file order, repeats kept.
    pub children: Vec<ApertureDim>,
}

/// One child of a `tapt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApertureDim {
    /// The box type.
    pub kind: FourCc,
    /// The whole box.
    pub whole: Extent,
    /// `(version, flags, width, height)`, the sizes raw 16.16 fixed point; `None` when the
    /// payload is shorter than 12 bytes.
    pub dims: Option<(u8, u32, u32, u32)>,
}

impl RawBoxes {
    /// Records `c`, a child of the level whose boxes are `depth` deep. `trak` is true for a
    /// `trak` (the only level with `tref` and `tapt`).
    pub(crate) fn note(
        &mut self,
        ctx: &Ctx<'_>,
        c: &BoxHeader,
        depth: usize,
        trak: bool,
    ) -> Result<(), Error> {
        match &c.kind.0 {
            b"udta" => {
                push(ctx.budget, &mut self.udta, whole(c))?;
                scan_udta(ctx, c, depth, &mut self.meta)
            }
            b"meta" => {
                let m = scan_meta(ctx, c, depth, false)?;
                push(ctx.budget, &mut self.meta, m)
            }
            b"uuid" => push(ctx.budget, &mut self.uuid, whole(c)),
            b"tref" if trak => push(ctx.budget, &mut self.tref, whole(c)),
            b"tapt" if trak => {
                let t = scan_tapt(ctx, c, depth)?;
                push(ctx.budget, &mut self.tapt, t)
            }
            _ => Ok(()),
        }
    }
}

/// A child of `moof` or `traf` (`depth` deep): only `meta`, and `meta` under `udta`, are read.
pub(super) fn note_frag(
    ctx: &Ctx<'_>,
    c: &BoxHeader,
    depth: usize,
    out: &mut Vec<MetaBox>,
) -> Result<(), Error> {
    match &c.kind.0 {
        b"udta" => scan_udta(ctx, c, depth, out),
        b"meta" => {
            let m = scan_meta(ctx, c, depth, false)?;
            push(ctx.budget, out, m)
        }
        _ => Ok(()),
    }
}

/// The `meta` children of a `udta` (`depth` deep). A 4-byte zero after the children (the
/// QuickTime terminator) ends the walk.
fn scan_udta(
    ctx: &Ctx<'_>,
    h: &BoxHeader,
    depth: usize,
    out: &mut Vec<MetaBox>,
) -> Result<(), Error> {
    let child = depth.saturating_add(1);
    let mut boxes = Boxes::new(ctx, h.payload(), child, false)?.lenient_tail();
    while let Some(c) = boxes.next_box()? {
        if &c.kind.0 == b"meta" {
            let m = scan_meta(ctx, &c, child, true)?;
            push(ctx.budget, out, m)?;
        }
    }
    Ok(())
}

/// `meta` (`depth` deep): its form, then `hdlr`, `keys`, `ilst` and `iloc` among its children.
fn scan_meta(ctx: &Ctx<'_>, h: &BoxHeader, depth: usize, in_udta: bool) -> Result<MetaBox, Error> {
    let p = h.payload();
    let (mut form, start) = match be32(ctx.slice(p.clone())?, 0) {
        Some(0) => (MetaForm::FullBox, p.start.saturating_add(4)),
        Some(n) if n >= 8 && u64::from(n) <= p.end.saturating_sub(p.start) => {
            (MetaForm::Plain, p.start)
        }
        _ => (MetaForm::Unknown, p.start),
    };
    // A FullBox word with version 0 and flags of 8 or more also reads as a child size: the
    // plain form holds only when its children tile the payload (an uncounted first pass).
    if form == MetaForm::Plain {
        match count_children(ctx, start..p.end, depth.saturating_add(1)) {
            Ok(_) => {}
            Err(Error::Malformed(_) | Error::Truncated) => form = MetaForm::Unknown,
            Err(e) => return Err(e),
        }
    }
    let mut m = MetaBox {
        whole: whole(h),
        handler: None,
        keys: Vec::new(),
        ilst: Vec::new(),
        form,
        iloc_file_offset: None,
        in_udta,
    };
    if form == MetaForm::Unknown {
        return Ok(m);
    }
    let (mut file_offset, mut unreadable) = (false, false);
    let mut boxes = Boxes::new(ctx, start..p.end, depth.saturating_add(1), false)?;
    while let Some(c) = boxes.next_box()? {
        match &c.kind.0 {
            b"hdlr" if m.handler.is_none() => m.handler = handler(ctx.slice(c.payload())?).ok(),
            b"keys" => push(ctx.budget, &mut m.keys, whole(&c))?,
            b"ilst" => push(ctx.budget, &mut m.ilst, whole(&c))?,
            b"iloc" => match iloc_file_offset(ctx, &c)? {
                Some(true) => file_offset = true,
                Some(false) => {}
                None => unreadable = true,
            },
            _ => {}
        }
    }
    m.iloc_file_offset = if file_offset {
        Some(true)
    } else if unreadable {
        None
    } else {
        Some(false)
    };
    Ok(m)
}

/// The file-offset fact of one `iloc`; `None` when it does not parse. Only cancel is an error.
fn iloc_file_offset(ctx: &Ctx<'_>, h: &BoxHeader) -> Result<Option<bool>, Error> {
    match iloc_scan(ctx, ctx.slice(h.payload())?) {
        Err(Error::Malformed(_)) => Ok(None),
        r => r,
    }
}

/// `Some(true)` at the first item with an extent of construction method 0; `Some(false)` when
/// every item parses without one. A short or inconsistent box is `Malformed`.
fn iloc_scan(ctx: &Ctx<'_>, bytes: &[u8]) -> Result<Option<bool>, Error> {
    const BAD: Error = Error::Malformed("iloc");
    let (v, _, rest) = full_header("iloc", bytes)?;
    if v > 2 {
        return Err(BAD);
    }
    let mut c = Cur::new("iloc", rest, 0);
    let (sizes, more) = (c.u8()?, c.u8()?);
    let offset_size = usize::from(sizes >> 4);
    let length_size = usize::from(sizes & 15);
    let base_size = usize::from(more >> 4);
    let index_size = if v == 0 { 0 } else { usize::from(more & 15) };
    if ![offset_size, length_size, base_size, index_size]
        .iter()
        .all(|&s| matches!(s, 0 | 4 | 8))
    {
        return Err(BAD);
    }
    let (count, id_len) = if v < 2 {
        (u32::from(c.u16()?), 2usize)
    } else {
        (c.u32()?, 4usize)
    };
    let n = usize::try_from(count).map_err(|_| BAD)?;
    // item_ID, construction_method (v1, v2), data_reference_index, base_offset, extent_count.
    let item = id_len
        .saturating_add(if v == 0 { 0 } else { 2 })
        .saturating_add(2)
        .saturating_add(base_size)
        .saturating_add(2);
    if !c.fits(n, item) {
        return Err(BAD);
    }
    let extent = offset_size
        .saturating_add(length_size)
        .saturating_add(index_size);
    for i in 0..n {
        if i & 4095 == 4095 {
            ctx.budget.check_cancel()?;
        }
        c.skip(id_len)?;
        let method = if v == 0 { 0 } else { c.u16()? & 15 };
        c.skip(2)?; // data_reference_index
        c.skip(base_size)?;
        let extents = usize::from(c.u16()?);
        c.skip(extents.checked_mul(extent).ok_or(BAD)?)?;
        if method == 0 && extents > 0 {
            return Ok(Some(true));
        }
    }
    Ok(Some(false))
}

/// `tapt` (`depth` deep): its children with their sizes.
fn scan_tapt(ctx: &Ctx<'_>, h: &BoxHeader, depth: usize) -> Result<Tapt, Error> {
    let mut children = Vec::new();
    let mut boxes = Boxes::new(ctx, h.payload(), depth.saturating_add(1), false)?;
    while let Some(c) = boxes.next_box()? {
        let d = ApertureDim {
            kind: c.kind,
            whole: whole(&c),
            dims: dims(ctx.slice(c.payload())?),
        };
        push(ctx.budget, &mut children, d)?;
    }
    Ok(Tapt {
        whole: whole(h),
        children,
    })
}

/// `u8 version, u24 flags, u32 width, u32 height`.
fn dims(bytes: &[u8]) -> Option<(u8, u32, u32, u32)> {
    let head = be32(bytes, 0)?;
    Some((
        (head >> 24) as u8,
        head & 0x00ff_ffff,
        be32(bytes, 4)?,
        be32(bytes, 8)?,
    ))
}
