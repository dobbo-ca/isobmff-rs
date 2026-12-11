//! The AVIF writer: [`write_avif`] wraps AV1 coded data that an encoder made in a still-image
//! `.avif` file (ISO/IEC 23008-12, AV1 Image File Format, MIAF). See `docs/writer.md`.

use std::sync::atomic::AtomicBool;

use crate::budget::Budget;
use crate::{Axis, Error, Limit, Limits};

/// `ftyp`: major brand `avif`, minor version 0, compatible brands `avif`, `mif1`, `miaf`.
const FTYP: [u8; 28] = *b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf";
const ALPHA_TYPE: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";
const XMP_TYPE: &[u8] = b"application/rdf+xml";
/// The `exif_tiff_header_offset` of an `Exif` item: 0, the TIFF header follows at once.
const EXIF_OFFSET: [u8; 4] = [0; 4];
/// More than the bytes of `meta` that are not caller bytes (the fixed boxes, at most four items).
const META_FIXED: usize = 2048;

/// `nclx` colour information (`colr`): the CICP code points of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nclx {
    /// `colour_primaries`.
    pub primaries: u16,
    /// `transfer_characteristics`.
    pub transfer: u16,
    /// `matrix_coefficients`.
    pub matrix: u16,
    /// `full_range_flag`.
    pub full_range: bool,
}

/// The `colr` properties of the colour item. Each field that is `Some` is written as its own
/// `colr` box. When both are `None` no `colr` box is written and the decoder's default applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AvifColour<'a> {
    /// `colr` with colour type `nclx`.
    pub nclx: Option<Nclx>,
    /// `colr` with colour type `prof`: the ICC profile, as is.
    pub icc: Option<&'a [u8]>,
}

/// The `irot` and `imir` properties of the colour item (and of the alpha item, which gets the
/// same). The pixels are the stored pixels and a viewer applies the transform, see
/// `docs/writer.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Orientation {
    /// Anticlockwise quarter turns, 0 to 3. 0 writes no `irot` box.
    pub irot: u8,
    /// The `imir` axis. `None` writes no `imir` box. A viewer applies `irot` before `imir`.
    pub imir: Option<Axis>,
}

impl Orientation {
    /// No `irot` and no `imir` box: the caller already rotated the pixels.
    pub const NONE: Self = Self {
        irot: 0,
        imir: None,
    };
}

/// The alpha plane of an [`AvifImage`]: a second AV1 image, an `auxl` item of the colour item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvifAlpha<'a> {
    /// `ispe` width of the alpha item.
    pub width: u32,
    /// `ispe` height of the alpha item.
    pub height: u32,
    /// The whole `av1C` payload of the alpha item (4 fixed bytes, then the `configOBUs`).
    pub av1c: &'a [u8],
    /// The coded OBUs of the alpha frame (a temporal unit with its sequence header).
    pub data: &'a [u8],
    /// Bit depth of the alpha plane: 8, 10 or 12 (`pixi`).
    pub depth: u8,
    /// The colour is premultiplied by the alpha (`prem` reference from the colour item).
    pub premultiplied: bool,
}

/// What [`write_avif`] writes: one colour image with its optional alpha plane, Exif and XMP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvifImage<'a> {
    /// `ispe` width of the colour item, at least 1.
    pub width: u32,
    /// `ispe` height of the colour item, at least 1.
    pub height: u32,
    /// The whole `av1C` payload (4 fixed bytes, then the `configOBUs`), as an encoder returns it.
    pub av1c: &'a [u8],
    /// The item data: the coded OBUs of the one frame (a temporal unit, with the sequence header
    /// as AVIF requires).
    pub data: &'a [u8],
    /// Bit depth: 8, 10 or 12 (`pixi`).
    pub depth: u8,
    /// `pixi` has one channel when true, else three.
    pub monochrome: bool,
    /// The `colr` properties.
    pub colour: AvifColour<'a>,
    /// The `irot` and `imir` properties.
    pub orientation: Orientation,
    /// The alpha plane.
    pub alpha: Option<AvifAlpha<'a>>,
    /// Exif from the TIFF header on (the form [`Heif::metadata`](crate::Heif::metadata) returns).
    pub exif: Option<&'a [u8]>,
    /// The XMP packet as is.
    pub xmp: Option<&'a [u8]>,
}

/// A bounded byte buffer: the capacity is reserved once, so a write never reallocates.
pub(crate) struct Out(pub(crate) Vec<u8>);

impl Out {
    pub(crate) fn with_cap(n: usize) -> Result<Self, Error> {
        let mut v = Vec::new();
        v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory)?;
        Ok(Self(v))
    }

    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }

    pub(crate) fn u8(&mut self, n: u8) {
        self.0.push(n);
    }

    pub(crate) fn u16(&mut self, n: u16) {
        self.bytes(&n.to_be_bytes());
    }

    pub(crate) fn u32(&mut self, n: u32) {
        self.bytes(&n.to_be_bytes());
    }

    pub(crate) fn u64(&mut self, n: u64) {
        self.bytes(&n.to_be_bytes());
    }

    /// Starts a box and returns the position of its size field for [`close`](Self::close).
    pub(crate) fn open(&mut self, kind: &[u8; 4]) -> usize {
        let at = self.0.len();
        self.u32(0);
        self.bytes(kind);
        at
    }

    /// Starts a `FullBox` with the given version and flags 0.
    pub(crate) fn full(&mut self, kind: &[u8; 4], version: u8) -> usize {
        let at = self.open(kind);
        self.u8(version);
        self.bytes(&[0; 3]);
        at
    }

    /// Writes the size of the box that [`open`](Self::open) started at `at`.
    pub(crate) fn close(&mut self, at: usize) -> Result<(), Error> {
        let size = u32::try_from(self.0.len().saturating_sub(at))
            .map_err(|_| Error::LimitExceeded(Limit::Alloc))?;
        let field = self
            .0
            .get_mut(at..at.saturating_add(4))
            .ok_or(Error::Malformed("box size"))?;
        field.copy_from_slice(&size.to_be_bytes());
        Ok(())
    }
}

pub(crate) fn too_big() -> Error {
    Error::LimitExceeded(Limit::Alloc)
}

/// A complete box whose payload is `parts` joined.
fn simple_box(kind: &[u8; 4], parts: &[&[u8]]) -> Result<Vec<u8>, Error> {
    let mut n = 8usize;
    for p in parts {
        n = n.checked_add(p.len()).ok_or_else(too_big)?;
    }
    let mut o = Out::with_cap(n)?;
    let at = o.open(kind);
    for p in parts {
        o.bytes(p);
    }
    o.close(at)?;
    Ok(o.0)
}

/// A `colr` box of colour type `nclx`.
pub(crate) fn colr_nclx(n: Nclx) -> Result<Vec<u8>, Error> {
    let range = if n.full_range { 0x80 } else { 0 };
    simple_box(
        b"colr",
        &[
            b"nclx",
            &n.primaries.to_be_bytes(),
            &n.transfer.to_be_bytes(),
            &n.matrix.to_be_bytes(),
            &[range],
        ],
    )
}

/// One item of the file and the bytes `mdat` holds for it.
struct Entry<'a> {
    id: u16,
    kind: &'static [u8; 4],
    /// The `content_type` of a `mime` item.
    content_type: Option<&'static [u8]>,
    /// The item data is `head` then `body`.
    head: &'static [u8],
    body: &'a [u8],
}

impl Entry<'_> {
    fn len(&self) -> Result<u64, Error> {
        let n = self
            .head
            .len()
            .checked_add(self.body.len())
            .ok_or_else(too_big)?;
        u64::try_from(n).map_err(|_| too_big())
    }
}

/// The deduplicated `ipco` children. Equal bytes share one property index.
struct Props(Vec<Vec<u8>>);

impl Props {
    /// Associates the property box `b` with the item whose `ipma` bytes are `assoc`.
    fn add(&mut self, assoc: &mut Vec<u8>, b: Vec<u8>, essential: bool) -> Result<(), Error> {
        let pos = match self.0.iter().position(|p| *p == b) {
            Some(i) => i,
            None => {
                self.0.push(b);
                self.0.len().saturating_sub(1)
            }
        };
        // `ipma` flags 0: 7-bit property indices. At most about a dozen properties exist.
        let index = pos
            .checked_add(1)
            .and_then(|i| u8::try_from(i).ok())
            .filter(|&i| i <= 127)
            .ok_or(Error::Malformed("ipma"))?;
        assoc.push(if essential { 0x80 | index } else { index });
        Ok(())
    }

    fn add_all(&mut self, assoc: &mut Vec<u8>, list: Vec<(Vec<u8>, bool)>) -> Result<(), Error> {
        for (b, essential) in list {
            self.add(assoc, b, essential)?;
        }
        Ok(())
    }
}

/// Everything `meta` is made of, before the `iloc` offsets are known.
struct Plan<'a> {
    entries: Vec<Entry<'a>>,
    props: Props,
    /// `ipma`: item id and the association bytes.
    ipma: Vec<(u16, Vec<u8>)>,
    /// `iref`: type, from item, to item.
    refs: Vec<([u8; 4], u16, u16)>,
}

fn item_id(entries: &[Entry<'_>]) -> Result<u16, Error> {
    u16::try_from(entries.len().saturating_add(1)).map_err(|_| Error::Malformed("items"))
}

/// Appends an item and returns its id (1 for the first).
fn add_item<'a>(
    plan: &mut Plan<'a>,
    kind: &'static [u8; 4],
    content_type: Option<&'static [u8]>,
    head: &'static [u8],
    body: &'a [u8],
) -> Result<u16, Error> {
    let id = item_id(&plan.entries)?;
    plan.entries.push(Entry {
        id,
        kind,
        content_type,
        head,
        body,
    });
    Ok(id)
}

fn ispe(width: u32, height: u32) -> Result<Vec<u8>, Error> {
    simple_box(
        b"ispe",
        &[&[0; 4], &width.to_be_bytes(), &height.to_be_bytes()],
    )
}

fn pixi(depth: u8, monochrome: bool) -> Result<Vec<u8>, Error> {
    if monochrome {
        simple_box(b"pixi", &[&[0; 4], &[1], &[depth]])
    } else {
        simple_box(b"pixi", &[&[0; 4], &[3], &[depth, depth, depth]])
    }
}

/// The `irot` and `imir` properties of `o`, in this order.
fn transforms(o: Orientation) -> Result<Vec<(Vec<u8>, bool)>, Error> {
    let mut v = Vec::new();
    if o.irot != 0 {
        v.push((simple_box(b"irot", &[&[o.irot]])?, true));
    }
    if let Some(axis) = o.imir {
        let axis = match axis {
            Axis::TopBottom => 0,
            Axis::LeftRight => 1,
        };
        v.push((simple_box(b"imir", &[&[axis]])?, true));
    }
    Ok(v)
}

impl<'a> Plan<'a> {
    fn new(image: &AvifImage<'a>) -> Result<Self, Error> {
        let mut plan = Plan {
            entries: Vec::new(),
            props: Props(Vec::new()),
            ipma: Vec::new(),
            refs: Vec::new(),
        };
        // Colour item: ispe, pixi, av1C, colr..., irot, imir.
        let colour_id = add_item(&mut plan, b"av01", None, &[], image.data)?;
        let mut list = vec![
            (ispe(image.width, image.height)?, false),
            (pixi(image.depth, image.monochrome)?, false),
            (simple_box(b"av1C", &[image.av1c])?, true),
        ];
        if let Some(n) = image.colour.nclx {
            list.push((colr_nclx(n)?, false));
        }
        if let Some(icc) = image.colour.icc {
            list.push((simple_box(b"colr", &[b"prof", icc])?, false));
        }
        list.extend(transforms(image.orientation)?);
        let mut assoc = Vec::new();
        plan.props.add_all(&mut assoc, list)?;
        plan.ipma.push((colour_id, assoc));

        // Alpha item: ispe, pixi, av1C, auxC, then the transforms of the colour item.
        if let Some(a) = &image.alpha {
            let id = add_item(&mut plan, b"av01", None, &[], a.data)?;
            let mut list = vec![
                (ispe(a.width, a.height)?, false),
                (pixi(a.depth, true)?, false),
                (simple_box(b"av1C", &[a.av1c])?, true),
                (simple_box(b"auxC", &[&[0; 4], ALPHA_TYPE, &[0]])?, false),
            ];
            list.extend(transforms(image.orientation)?);
            let mut assoc = Vec::new();
            plan.props.add_all(&mut assoc, list)?;
            plan.ipma.push((id, assoc));
            plan.refs.push((*b"auxl", id, colour_id));
            if a.premultiplied {
                plan.refs.push((*b"prem", colour_id, id));
            }
        }
        if let Some(exif) = image.exif {
            let id = add_item(&mut plan, b"Exif", None, &EXIF_OFFSET, exif)?;
            plan.refs.push((*b"cdsc", id, colour_id));
        }
        if let Some(xmp) = image.xmp {
            let id = add_item(&mut plan, b"mime", Some(XMP_TYPE), &[], xmp)?;
            plan.refs.push((*b"cdsc", id, colour_id));
        }
        Ok(plan)
    }

    /// The `meta` box. `offsets` is one (offset, length) per entry for `iloc`; its field size is
    /// 4 bytes, or 8 when `wide`. The length of the box depends on `wide`, not on the offsets.
    fn meta(&self, wide: bool, offsets: &[(u64, u64)], cap: usize) -> Result<Vec<u8>, Error> {
        let mut o = Out::with_cap(cap)?;
        let meta = o.full(b"meta", 0);

        let at = o.full(b"hdlr", 0);
        o.u32(0);
        o.bytes(b"pict");
        o.bytes(&[0; 12]);
        o.u8(0);
        o.close(at)?;

        let at = o.full(b"pitm", 0);
        o.u16(1);
        o.close(at)?;

        let at = o.full(b"iloc", 0);
        o.u8(if wide { 0x88 } else { 0x44 });
        o.u8(0);
        o.u16(u16::try_from(self.entries.len()).map_err(|_| Error::Malformed("items"))?);
        for (e, &(offset, length)) in self.entries.iter().zip(offsets) {
            o.u16(e.id);
            o.u16(0);
            o.u16(1);
            if wide {
                o.u64(offset);
                o.u64(length);
            } else {
                o.u32(u32::try_from(offset).map_err(|_| too_big())?);
                o.u32(u32::try_from(length).map_err(|_| too_big())?);
            }
        }
        o.close(at)?;

        let at = o.full(b"iinf", 0);
        o.u16(u16::try_from(self.entries.len()).map_err(|_| Error::Malformed("items"))?);
        for e in &self.entries {
            let infe = o.full(b"infe", 2);
            o.u16(e.id);
            o.u16(0);
            o.bytes(e.kind);
            o.u8(0);
            if let Some(content_type) = e.content_type {
                o.bytes(content_type);
                o.u8(0);
            }
            o.close(infe)?;
        }
        o.close(at)?;

        if !self.refs.is_empty() {
            let at = o.full(b"iref", 0);
            for &(kind, from, to) in &self.refs {
                let r = o.open(&kind);
                o.u16(from);
                o.u16(1);
                o.u16(to);
                o.close(r)?;
            }
            o.close(at)?;
        }

        let iprp = o.open(b"iprp");
        let ipco = o.open(b"ipco");
        for p in &self.props.0 {
            o.bytes(p);
        }
        o.close(ipco)?;
        let at = o.full(b"ipma", 0);
        o.u32(u32::try_from(self.ipma.len()).map_err(|_| Error::Malformed("items"))?);
        for (id, assoc) in &self.ipma {
            o.u16(*id);
            o.u8(u8::try_from(assoc.len()).map_err(|_| Error::Malformed("ipma"))?);
            o.bytes(assoc);
        }
        o.close(at)?;
        o.close(iprp)?;

        o.close(meta)?;
        Ok(o.0)
    }

    /// The (offset, length) of every entry in the file when `meta` is `meta_len` bytes and the
    /// `mdat` header `mdat_header` bytes.
    fn offsets(&self, meta_len: usize, mdat_header: u64) -> Result<Vec<(u64, u64)>, Error> {
        let mut pos = u64::try_from(FTYP.len().checked_add(meta_len).ok_or_else(too_big)?)
            .map_err(|_| too_big())?
            .checked_add(mdat_header)
            .ok_or_else(too_big)?;
        let mut v = Vec::new();
        v.try_reserve_exact(self.entries.len())
            .map_err(|_| Error::OutOfMemory)?;
        for e in &self.entries {
            let len = e.len()?;
            v.push((pos, len));
            pos = pos.checked_add(len).ok_or_else(too_big)?;
        }
        Ok(v)
    }
}

pub(crate) fn check_av1c(av1c: &[u8]) -> Result<(), Error> {
    if av1c.len() >= 4 && av1c.first() == Some(&0x81) {
        Ok(())
    } else {
        Err(Error::Malformed("av1C"))
    }
}

fn check_depth(depth: u8) -> Result<(), Error> {
    if matches!(depth, 8 | 10 | 12) {
        Ok(())
    } else {
        Err(Error::Malformed("depth"))
    }
}

fn check_size(width: u32, height: u32, limits: &Limits) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::Malformed("ispe"));
    }
    if u64::from(width).saturating_mul(u64::from(height)) > limits.max_pixels {
        return Err(Error::LimitExceeded(Limit::Pixels));
    }
    Ok(())
}

/// `prefix` is the number of bytes the item adds before `bytes` (4 for Exif): the reader of
/// `Heif::metadata` charges the whole item to `max_metadata_bytes`.
fn check_metadata(bytes: &[u8], prefix: usize, limits: &Limits) -> Result<(), Error> {
    if bytes.len().saturating_add(prefix) > limits.max_metadata_bytes {
        return Err(Error::LimitExceeded(Limit::MetadataBytes));
    }
    Ok(())
}

/// An `iloc` extent of length 0 means "to the end of the file", so no item may be empty.
fn check_data(data: &[u8]) -> Result<(), Error> {
    if data.is_empty() {
        return Err(Error::Malformed("item data"));
    }
    Ok(())
}

fn validate(image: &AvifImage<'_>, limits: &Limits) -> Result<(), Error> {
    check_size(image.width, image.height, limits)?;
    check_av1c(image.av1c)?;
    check_depth(image.depth)?;
    check_data(image.data)?;
    if image.orientation.irot > 3 {
        return Err(Error::Malformed("irot"));
    }
    if let Some(a) = &image.alpha {
        check_size(a.width, a.height, limits)?;
        check_av1c(a.av1c)?;
        check_depth(a.depth)?;
        check_data(a.data)?;
        // AVIF readers (libavif) refuse an alpha plane whose size or depth differs from the
        // colour image.
        if (a.width, a.height, a.depth) != (image.width, image.height, image.depth) {
            return Err(Error::Malformed("alpha"));
        }
    }
    if let Some(exif) = image.exif {
        // Offset 0 is written, so the bytes must start at a TIFF header; libavif refuses the
        // file otherwise.
        if !(exif.starts_with(b"II*\0") || exif.starts_with(b"MM\0*")) || exif.len() < 8 {
            return Err(Error::Malformed("Exif"));
        }
        check_metadata(exif, EXIF_OFFSET.len(), limits)?;
    }
    if let Some(xmp) = image.xmp {
        check_data(xmp).map_err(|_| Error::Malformed("XMP"))?;
        check_metadata(xmp, 0, limits)?;
    }
    Ok(())
}

/// Writes a still-image AVIF file: `ftyp` (`avif`, `mif1`, `miaf`), `meta` with one colour item
/// and optionally an alpha item, an `Exif` item and an XMP item, then `mdat` with their data.
/// The layout is in `docs/writer.md`.
///
/// # Caller contract
///
/// The writer adds nothing of its own and copies nothing it was not given. An `Exif` or XMP item
/// is written only when [`AvifImage::exif`] or [`AvifImage::xmp`] is `Some`, with exactly those
/// bytes (Exif behind its 4-byte `exif_tiff_header_offset` of 0). There are no timestamps, no
/// software name and no metadata of the writer's own.
///
/// Orientation has two modes. To carry the orientation of a source file, pass the source's
/// stored pixels and its `irot` and `imir` in [`AvifImage::orientation`]: the viewer applies
/// them. When the pixels are already rotated, pass [`Orientation::NONE`] and no box is written.
///
/// The writer does not parse the AV1 bitstream. It checks only that `av1c` has at least 4 bytes
/// and starts with `0x81` (marker 1, version 1), that the depths are 8, 10 or 12, that the sizes
/// are at least 1 and within `max_pixels`, that no item data is empty, that the alpha plane has
/// the size and depth of the colour image, that `irot` is at most 3, that Exif is at least the
/// 8-byte TIFF header and starts with `II*\0` or `MM\0*`, and that Exif and XMP are within
/// `max_metadata_bytes`.
///
/// # Errors
///
/// [`Error::Malformed`] for input that fails those checks (the text names the field: `"av1C"`,
/// `"depth"`, `"ispe"`, `"item data"`, `"alpha"`, `"irot"`, `"Exif"`, `"XMP"`); [`Error::LimitExceeded`] for `Pixels`, `MetadataBytes`, or
/// `Alloc` when the working memory (the output, a copy of the properties and the `meta` box)
/// is above `max_alloc`; [`Error::OutOfMemory`] when the allocator refuses; [`Error::Cancelled`]
/// when the cancel flag is set (it is checked before the work and between items).
///
/// # Example
///
/// ```
/// use std::sync::atomic::AtomicBool;
/// use isobmff::{AvifColour, AvifImage, Limits, Orientation, write_avif};
///
/// let av1c = [0x81, 0x00, 0x0c, 0x00];
/// let image = AvifImage {
///     width: 16,
///     height: 8,
///     av1c: &av1c,
///     data: &[0x12, 0x00, 0x0a, 0x00],
///     depth: 8,
///     monochrome: false,
///     colour: AvifColour::default(),
///     orientation: Orientation::NONE,
///     alpha: None,
///     exif: None,
///     xmp: None,
/// };
/// let file = write_avif(&image, &Limits::default(), &AtomicBool::new(false))?;
/// assert_eq!(&file[4..12], b"ftypavif");
/// # Ok::<(), isobmff::Error>(())
/// ```
pub fn write_avif(
    image: &AvifImage<'_>,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    let budget = Budget::new(limits, cancel);
    validate(image, limits)?;
    budget.check_cancel()?;

    // The caller bytes that `meta` holds (the ICC profile and the `av1C` payloads) are copied
    // into the property boxes and again into `meta`: both copies are charged, with the fixed
    // part of `meta`, before they are allocated.
    let alpha_av1c = image.alpha.map_or(0, |a| a.av1c.len());
    let held = image
        .colour
        .icc
        .map_or(0, <[u8]>::len)
        .checked_add(image.av1c.len())
        .and_then(|n| n.checked_add(alpha_av1c))
        .ok_or_else(too_big)?;
    budget.charge(held)?;
    let meta_cap = held.checked_add(META_FIXED).ok_or_else(too_big)?;
    budget.charge(meta_cap)?;

    let plan = Plan::new(image)?;
    budget.check_cancel()?;

    let mut payload = 0u64;
    for e in &plan.entries {
        payload = payload.checked_add(e.len()?).ok_or_else(too_big)?;
    }
    // A 32-bit `mdat` size when it fits, else `largesize`.
    let large = payload
        .checked_add(8)
        .is_none_or(|n| n > u64::from(u32::MAX));
    let mdat_header: u64 = if large { 16 } else { 8 };

    // `iloc` fields are 4 bytes unless an offset or length needs more. The size of `meta` does
    // not depend on the offsets, so one probe with zero offsets gives them.
    let zero = vec![(0, 0); plan.entries.len()];
    let mut wide = false;
    let meta = loop {
        let probe_len = plan.meta(wide, &zero, meta_cap)?.len();
        let offsets = plan.offsets(probe_len, mdat_header)?;
        let fits = offsets
            .iter()
            .all(|&(o, l)| u32::try_from(o).is_ok() && u32::try_from(l).is_ok());
        if wide || fits {
            break plan.meta(wide, &offsets, meta_cap)?;
        }
        wide = true;
    };
    budget.check_cancel()?;

    let total = u64::try_from(FTYP.len().checked_add(meta.len()).ok_or_else(too_big)?)
        .map_err(|_| too_big())?
        .checked_add(mdat_header)
        .and_then(|n| n.checked_add(payload))
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(too_big)?;
    let mut out = budget.vec::<u8>(total)?;
    out.extend_from_slice(&FTYP);
    out.extend_from_slice(&meta);
    if large {
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(b"mdat");
        let size = payload.checked_add(16).ok_or_else(too_big)?;
        out.extend_from_slice(&size.to_be_bytes());
    } else {
        let size = payload
            .checked_add(8)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(too_big)?;
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(b"mdat");
    }
    for e in &plan.entries {
        budget.check_cancel()?;
        out.extend_from_slice(e.head);
        out.extend_from_slice(e.body);
    }
    Ok(out)
}
