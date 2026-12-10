//! The children of a video sample entry, kept as facts: the first child of each listed type,
//! how many children of each type there are, and the first child that did not parse. Nothing
//! here decides what is allowed.

use crate::boxes::{BoxHeader, Cur};
use crate::props::{Clap, PropValue, Property};
use crate::{Error, Extent, FourCc};

/// A `colr` child: the colour type and, for `nclx` and `nclc`, the code points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colr {
    /// `nclx`: ISO/IEC 23091-2 (H.273) code points and the range bit.
    Nclx {
        /// `colour_primaries`.
        primaries: u16,
        /// `transfer_characteristics`.
        transfer: u16,
        /// `matrix_coefficients`.
        matrix: u16,
        /// `full_range_flag` (bit 7 of the last byte).
        full_range: bool,
    },
    /// `nclc` (QuickTime): the three indexes, no range bit.
    Nclc {
        /// Primaries index.
        primaries: u16,
        /// Transfer function index.
        transfer: u16,
        /// Matrix index.
        matrix: u16,
    },
    /// `prof` or `rICC`: an ICC profile (the type is kept, the bytes are not read).
    Icc(FourCc),
    /// Any other colour type.
    Other(FourCc),
}

/// `pasp`: pixel aspect ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pasp {
    /// `hSpacing`.
    pub h_spacing: u32,
    /// `vSpacing`.
    pub v_spacing: u32,
}

/// `mdcv`: mastering display colour volume (SMPTE ST 2086).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mdcv {
    /// `display_primaries_x, display_primaries_y` in the order of H.265 D.3.28: index 0 is
    /// green, 1 is blue, 2 is red for RGB content. Units of 0.00002.
    pub primaries: [(u16, u16); 3],
    /// `white_point_x, white_point_y`, units of 0.00002.
    pub white: (u16, u16),
    /// `max_display_mastering_luminance`, units of 0.0001 cd/m2.
    pub max_luminance: u32,
    /// `min_display_mastering_luminance`, units of 0.0001 cd/m2.
    pub min_luminance: u32,
}

/// `clli`: content light level (CTA-861.3), in cd/m2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clli {
    /// `max_content_light_level`.
    pub max_cll: u16,
    /// `max_pic_average_light_level`.
    pub max_fall: u16,
}

/// `amve`: ambient viewing environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amve {
    /// `ambient_illuminance`, units of 0.0001 lux.
    pub illuminance: u32,
    /// `ambient_light_x`, CIE 1931, units of 0.00002.
    pub x: u16,
    /// `ambient_light_y`, CIE 1931, units of 0.00002.
    pub y: u16,
}

/// `btrt`: bit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Btrt {
    /// `bufferSizeDB`.
    pub buffer_size: u32,
    /// `maxBitrate`.
    pub max_bitrate: u32,
    /// `avgBitrate`.
    pub avg_bitrate: u32,
}

/// `fiel` (QuickTime): field and frame information, raw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fiel {
    /// 1 progressive, 2 interlaced.
    pub fields: u8,
    /// The field ordering (0, 1, 6, 9 or 14), as stored.
    pub detail: u8,
}

impl Fiel {
    /// `fields == 1`.
    pub fn is_progressive(&self) -> bool {
        self.fields == 1
    }
}

/// A child kept as extents only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawBox {
    /// The box type.
    pub kind: FourCc,
    /// The whole box, header included.
    pub whole: Extent,
    /// The bytes after the header.
    pub payload: Extent,
}

/// How many children of each type a sample entry has (each count saturates), in the crate's own
/// known set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChildCounts {
    /// `hvcC`.
    pub hvcc: u32,
    /// `avcC`.
    pub avcc: u32,
    /// `av1C`.
    pub av1c: u32,
    /// `vvcC`.
    pub vvcc: u32,
    /// `dvcC`.
    pub dvcc: u32,
    /// `dvvC`.
    pub dvvc: u32,
    /// `colr` of type `nclx`.
    pub colr_nclx: u32,
    /// `colr` of type `nclc`.
    pub colr_nclc: u32,
    /// `colr` of type `prof` or `rICC`.
    pub colr_icc: u32,
    /// `colr` of any other type, and a `colr` too short to have one.
    pub colr_other: u32,
    /// `pasp`.
    pub pasp: u32,
    /// `clap`.
    pub clap: u32,
    /// `mdcv`.
    pub mdcv: u32,
    /// `clli`.
    pub clli: u32,
    /// `amve`.
    pub amve: u32,
    /// `btrt`.
    pub btrt: u32,
    /// `fiel`.
    pub fiel: u32,
    /// `lhvC` (layered video).
    pub lhvc: u32,
    /// `vexu` (stereo and spatial video).
    pub vexu: u32,
    /// `gama` (QuickTime gamma).
    pub gama: u32,
    /// Every child of any other type, `uuid` and vendor boxes included.
    pub other: u32,
    /// The type of the first of those.
    pub first_other: Option<FourCc>,
}

/// The children of a visual sample entry. Each typed field holds the FIRST child of its type:
/// `None` when there is none or when that first child does not parse.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoEntry {
    /// The first `colr`.
    pub colr: Option<Colr>,
    /// The first `pasp`.
    pub pasp: Option<Pasp>,
    /// The first `clap`.
    pub clap: Option<Clap>,
    /// The first `mdcv`.
    pub mdcv: Option<Mdcv>,
    /// The first `clli`.
    pub clli: Option<Clli>,
    /// The first `amve`.
    pub amve: Option<Amve>,
    /// The first `btrt`.
    pub btrt: Option<Btrt>,
    /// The first `fiel`.
    pub fiel: Option<Fiel>,
    /// The first `dvcC`, not parsed here.
    pub dvcc: Option<RawBox>,
    /// The first `dvvC`, not parsed here.
    pub dvvc: Option<RawBox>,
    /// The count of every child type.
    pub counts: ChildCounts,
    /// The type of the first child (of the listed types) whose payload did not parse.
    pub invalid: Option<FourCc>,
}

fn inc(n: &mut u32) {
    *n = n.saturating_add(1);
}

/// Counts one child; the slot keeps `v` only for the first child of its type.
fn take<T>(
    count: &mut u32,
    slot: &mut Option<T>,
    bad: &mut Option<FourCc>,
    kind: FourCc,
    v: Option<T>,
) {
    if v.is_none() && bad.is_none() {
        *bad = Some(kind);
    }
    if *count == 0 {
        *slot = v;
    }
    inc(count);
}

/// A `dvcC` or `dvvC` as a raw box, `None` when its payload is under the 24-byte record.
fn dolby(h: &BoxHeader) -> Option<RawBox> {
    let r = raw(h);
    (r.payload.length >= 24).then_some(r)
}

fn raw(h: &BoxHeader) -> RawBox {
    let p = h.payload();
    RawBox {
        kind: h.kind,
        whole: Extent {
            offset: h.start,
            length: h.end.saturating_sub(h.start),
        },
        payload: Extent {
            offset: p.start,
            length: p.end.saturating_sub(p.start),
        },
    }
}

fn pasp(b: &[u8]) -> Result<Pasp, Error> {
    let mut c = Cur::new("pasp", b, 0);
    Ok(Pasp {
        h_spacing: c.u32()?,
        v_spacing: c.u32()?,
    })
}

fn mdcv(b: &[u8]) -> Result<Mdcv, Error> {
    let mut c = Cur::new("mdcv", b, 0);
    let mut primaries = [(0, 0); 3];
    for p in &mut primaries {
        *p = (c.u16()?, c.u16()?);
    }
    Ok(Mdcv {
        primaries,
        white: (c.u16()?, c.u16()?),
        max_luminance: c.u32()?,
        min_luminance: c.u32()?,
    })
}

fn clli(b: &[u8]) -> Result<Clli, Error> {
    let mut c = Cur::new("clli", b, 0);
    Ok(Clli {
        max_cll: c.u16()?,
        max_fall: c.u16()?,
    })
}

fn amve(b: &[u8]) -> Result<Amve, Error> {
    let mut c = Cur::new("amve", b, 0);
    Ok(Amve {
        illuminance: c.u32()?,
        x: c.u16()?,
        y: c.u16()?,
    })
}

fn btrt(b: &[u8]) -> Result<Btrt, Error> {
    let mut c = Cur::new("btrt", b, 0);
    Ok(Btrt {
        buffer_size: c.u32()?,
        max_bitrate: c.u32()?,
        avg_bitrate: c.u32()?,
    })
}

fn fiel(b: &[u8]) -> Result<Fiel, Error> {
    let mut c = Cur::new("fiel", b, 0);
    Ok(Fiel {
        fields: c.u8()?,
        detail: c.u8()?,
    })
}

/// The fields of an `nclx` or `nclc` `colr` after the colour type.
fn nclx(c: &mut Cur<'_>) -> Result<Colr, Error> {
    Ok(Colr::Nclx {
        primaries: c.u16()?,
        transfer: c.u16()?,
        matrix: c.u16()?,
        full_range: c.u8()? & 0x80 != 0,
    })
}

fn nclc(c: &mut Cur<'_>) -> Result<Colr, Error> {
    Ok(Colr::Nclc {
        primaries: c.u16()?,
        transfer: c.u16()?,
        matrix: c.u16()?,
    })
}

impl VideoEntry {
    /// Records the child `h` (payload `bytes`), whose property parse is `prop`.
    pub(crate) fn add(&mut self, h: &BoxHeader, bytes: &[u8], prop: &Property) {
        let kind = h.kind;
        let n = &mut self.counts;
        match &kind.0 {
            b"hvcC" => inc(&mut n.hvcc),
            b"avcC" => inc(&mut n.avcc),
            b"av1C" => inc(&mut n.av1c),
            b"vvcC" => inc(&mut n.vvcc),
            b"lhvC" => inc(&mut n.lhvc),
            b"vexu" => inc(&mut n.vexu),
            b"gama" => inc(&mut n.gama),
            b"dvcC" => take(
                &mut n.dvcc,
                &mut self.dvcc,
                &mut self.invalid,
                kind,
                dolby(h),
            ),
            b"dvvC" => take(
                &mut n.dvvc,
                &mut self.dvvc,
                &mut self.invalid,
                kind,
                dolby(h),
            ),
            b"colr" => {
                let first = n
                    .colr_nclx
                    .saturating_add(n.colr_nclc)
                    .saturating_add(n.colr_icc)
                    .saturating_add(n.colr_other)
                    == 0;
                let mut c = Cur::new("colr", bytes, 0);
                let (count, v) = match c.fourcc() {
                    Err(_) => (&mut n.colr_other, None),
                    Ok(t) => match &t.0 {
                        b"nclx" => (&mut n.colr_nclx, nclx(&mut c).ok()),
                        b"nclc" => (&mut n.colr_nclc, nclc(&mut c).ok()),
                        b"prof" | b"rICC" => (&mut n.colr_icc, Some(Colr::Icc(t))),
                        _ => (&mut n.colr_other, Some(Colr::Other(t))),
                    },
                };
                inc(count);
                if v.is_none() && self.invalid.is_none() {
                    self.invalid = Some(kind);
                }
                if first {
                    self.colr = v;
                }
            }
            b"pasp" => take(
                &mut n.pasp,
                &mut self.pasp,
                &mut self.invalid,
                kind,
                pasp(bytes).ok(),
            ),
            b"clap" => {
                let v = match &prop.value {
                    PropValue::Clap(c) => Some(*c),
                    _ => None,
                };
                take(&mut n.clap, &mut self.clap, &mut self.invalid, kind, v);
            }
            b"mdcv" => take(
                &mut n.mdcv,
                &mut self.mdcv,
                &mut self.invalid,
                kind,
                mdcv(bytes).ok(),
            ),
            b"clli" => take(
                &mut n.clli,
                &mut self.clli,
                &mut self.invalid,
                kind,
                clli(bytes).ok(),
            ),
            b"amve" => take(
                &mut n.amve,
                &mut self.amve,
                &mut self.invalid,
                kind,
                amve(bytes).ok(),
            ),
            b"btrt" => take(
                &mut n.btrt,
                &mut self.btrt,
                &mut self.invalid,
                kind,
                btrt(bytes).ok(),
            ),
            b"fiel" => take(
                &mut n.fiel,
                &mut self.fiel,
                &mut self.invalid,
                kind,
                fiel(bytes).ok(),
            ),
            _ => {
                if n.other == 0 {
                    n.first_other = Some(kind);
                }
                inc(&mut n.other);
            }
        }
    }
}
