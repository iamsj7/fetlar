//! Pictures: reading the format and size from the bytes, and the drawing XML.

use super::types::Length;
use super::xml::{attr, num_i};
use crate::error::{invalid, Result};
use std::sync::Arc;

/// Picture formats Word shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    /// Scalable; needs a PNG fallback for Word before 2016 and other readers.
    Svg,
    Bmp,
}

impl ImageFormat {
    pub(crate) fn ext(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Gif => "gif",
            ImageFormat::Svg => "svg",
            ImageFormat::Bmp => "bmp",
        }
    }
    pub(crate) fn content_type(self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
            ImageFormat::Svg => "image/svg+xml",
            ImageFormat::Bmp => "image/bmp",
        }
    }
}

/// A picture, read once and usable many times. Cloning is cheap.
#[derive(Clone, Debug)]
pub struct Image {
    pub(super) data: Arc<[u8]>,
    pub(super) format: ImageFormat,
    /// For SVG: the PNG shown by readers that cannot draw SVG.
    pub(super) fallback: Option<Arc<[u8]>>,
    pub(super) width_px: u32,
    pub(super) height_px: u32,
    /// Pixels per inch as the file says (96 when it does not).
    pub(super) dpi: (f32, f32),
}

impl Image {
    /// A PNG, JPEG, GIF or BMP picture. The format and size come from the bytes. Fails with
    /// [`Error::Invalid`](crate::Error::Invalid) when the bytes are none of these (SVG needs
    /// [`Image::svg`]).
    pub fn from_bytes(data: Vec<u8>) -> Result<Image> {
        let (format, w, h) = sniff(&data)?;
        let dpi = density(&data, format);
        Ok(Image {
            data: data.into(),
            format,
            fallback: None,
            width_px: w,
            height_px: h,
            dpi,
        })
    }

    /// An SVG picture with the PNG that stands in for it where SVG is not drawn.
    pub fn svg(svg: Vec<u8>, png_fallback: Vec<u8>) -> Result<Image> {
        let (w, h) = svg_size(&svg)?;
        let (f, ..) = sniff(&png_fallback)?;
        if f != ImageFormat::Png {
            return Err(invalid("The fallback of an SVG picture must be a PNG"));
        }
        Ok(Image {
            data: svg.into(),
            format: ImageFormat::Svg,
            fallback: Some(png_fallback.into()),
            width_px: w,
            height_px: h,
            dpi: (96.0, 96.0),
        })
    }

    /// The picture file's bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn format(&self) -> ImageFormat {
        self.format
    }
    pub fn width_px(&self) -> u32 {
        self.width_px
    }
    pub fn height_px(&self) -> u32 {
        self.height_px
    }
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([
        *s.first()?,
        *s.get(1)?,
        *s.get(2)?,
        *s.get(3)?,
    ]))
}

fn le16(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 2)?;
    Some(u32::from(*s.first()?) | (u32::from(*s.get(1)?) << 8))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(
        u32::from(*s.first()?)
            | (u32::from(*s.get(1)?) << 8)
            | (u32::from(*s.get(2)?) << 16)
            | (u32::from(*s.get(3)?) << 24),
    )
}

fn sniff(b: &[u8]) -> Result<(ImageFormat, u32, u32)> {
    let bad = || invalid("The picture is not a PNG, JPEG, GIF or BMP, or is damaged");
    if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR") {
        let (w, h) = (be32(b, 16).ok_or_else(bad)?, be32(b, 20).ok_or_else(bad)?);
        return dims(ImageFormat::Png, w, h);
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        let (w, h) = (le16(b, 6).ok_or_else(bad)?, le16(b, 8).ok_or_else(bad)?);
        return dims(ImageFormat::Gif, w, h);
    }
    if b.starts_with(b"BM") {
        let w = le32(b, 18).ok_or_else(bad)?;
        let h = le32(b, 22).ok_or_else(bad)? as i32;
        return dims(ImageFormat::Bmp, w, h.unsigned_abs());
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 4 <= b.len() {
            if b.get(i) != Some(&0xFF) {
                i += 1;
                continue;
            }
            let m = *b.get(i + 1).ok_or_else(bad)?;
            if m == 0xFF {
                i += 1;
                continue;
            }
            if (0xD0..=0xD9).contains(&m) || m == 0x01 {
                i += 2;
                continue;
            }
            let len = u32::from(*b.get(i + 2).ok_or_else(bad)?) << 8
                | u32::from(*b.get(i + 3).ok_or_else(bad)?);
            if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                let h = u32::from(*b.get(i + 5).ok_or_else(bad)?) << 8
                    | u32::from(*b.get(i + 6).ok_or_else(bad)?);
                let w = u32::from(*b.get(i + 7).ok_or_else(bad)?) << 8
                    | u32::from(*b.get(i + 8).ok_or_else(bad)?);
                return dims(ImageFormat::Jpeg, w, h);
            }
            i += 2 + len as usize;
        }
        return Err(bad());
    }
    Err(bad())
}

/// Pixels per inch from the file (PNG pHYs, JPEG JFIF and EXIF, BMP), 96 when it says nothing usable.
fn density(b: &[u8], f: ImageFormat) -> (f32, f32) {
    let found = match f {
        ImageFormat::Png => png_density(b),
        ImageFormat::Jpeg => jpeg_density(b),
        ImageFormat::Bmp => {
            let per_m = |at| le32(b, at).filter(|v| *v > 0).map(|v| v as f32 * 0.0254);
            per_m(38).zip(per_m(42))
        }
        _ => None,
    };
    match found {
        Some((x, y)) if (20.0..=4800.0).contains(&x) && (20.0..=4800.0).contains(&y) => (x, y),
        _ => (96.0, 96.0),
    }
}

fn png_density(b: &[u8]) -> Option<(f32, f32)> {
    let mut i = 8;
    while i + 12 <= b.len() {
        let len = be32(b, i)? as usize;
        let kind = b.get(i + 4..i + 8)?;
        if kind == b"pHYs" {
            let (x, y) = (be32(b, i + 8)?, be32(b, i + 12)?);
            return (*b.get(i + 16)? == 1).then_some((x as f32 * 0.0254, y as f32 * 0.0254));
        }
        if kind == b"IDAT" {
            return None;
        }
        i = i.checked_add(12)?.checked_add(len)?;
    }
    None
}

fn jpeg_density(b: &[u8]) -> Option<(f32, f32)> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b.get(i) != Some(&0xFF) {
            i += 1;
            continue;
        }
        let m = *b.get(i + 1)?;
        if m == 0xFF {
            i += 1;
            continue;
        }
        if (0xD0..=0xD9).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        let len = (usize::from(*b.get(i + 2)?) << 8) | usize::from(*b.get(i + 3)?);
        let seg = b.get(i + 4..i + 2 + len)?;
        if m == 0xE0 && seg.starts_with(b"JFIF\0") {
            let units = *seg.get(7)?;
            let x = (f32::from(*seg.get(8)?) * 256.0) + f32::from(*seg.get(9)?);
            let y = (f32::from(*seg.get(10)?) * 256.0) + f32::from(*seg.get(11)?);
            match units {
                1 => return Some((x, y)),
                2 => return Some((x * 2.54, y * 2.54)),
                _ => {}
            }
        }
        if m == 0xE1 && seg.starts_with(b"Exif\0\0") {
            if let Some(d) = exif_density(seg.get(6..)?) {
                return Some(d);
            }
        }
        if m == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// XResolution, YResolution and ResolutionUnit of the first IFD of an EXIF block.
fn exif_density(t: &[u8]) -> Option<(f32, f32)> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u32> {
        let s = t.get(at..at + 2)?;
        let (a, b) = (u32::from(*s.first()?), u32::from(*s.get(1)?));
        Some(if le { a | (b << 8) } else { (a << 8) | b })
    };
    let u32_at = |at: usize| -> Option<u32> {
        if le {
            le32(t, at)
        } else {
            be32(t, at)
        }
    };
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    let (mut x, mut y, mut unit) = (None, None, 2);
    for k in 0..n.min(64) {
        let e = ifd + 2 + k * 12;
        let tag = u16_at(e)?;
        match tag {
            0x011A | 0x011B => {
                let off = u32_at(e + 8)? as usize;
                let (num, den) = (u32_at(off)?, u32_at(off + 4)?);
                if den != 0 {
                    let v = num as f32 / den as f32;
                    if tag == 0x011A {
                        x = Some(v);
                    } else {
                        y = Some(v);
                    }
                }
            }
            0x0128 => unit = u16_at(e + 8)?,
            _ => {}
        }
    }
    let k = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => return None,
    };
    Some((x? * k, y? * k))
}

fn dims(f: ImageFormat, w: u32, h: u32) -> Result<(ImageFormat, u32, u32)> {
    if w == 0 || h == 0 || w > 1_000_000 || h > 1_000_000 {
        return Err(invalid("The picture has no usable size"));
    }
    Ok((f, w, h))
}

/// Width and height of an SVG in pixels (from `width` and `height`, else the `viewBox`).
fn svg_size(b: &[u8]) -> Result<(u32, u32)> {
    let head = String::from_utf8_lossy(b.get(..b.len().min(4096)).unwrap_or_default());
    let start = head
        .find("<svg")
        .ok_or_else(|| invalid("The picture is not an SVG"))?;
    let tag = head.get(start..).unwrap_or_default();
    let tag = tag.split('>').next().unwrap_or_default();
    let get = |name: &str| -> Option<f64> {
        let key = format!("{name}=\"");
        // The first attribute of that name (not `stroke-width=` for `width=`).
        let p = tag.match_indices(&key).map(|(p, _)| p).find(|p| {
            !tag.as_bytes().get(p.wrapping_sub(1)).is_some_and(|c| {
                *p > 0 && (c.is_ascii_alphanumeric() || matches!(c, b'-' | b':' | b'_'))
            })
        })?;
        let rest = tag.get(p + key.len()..)?;
        let v = rest.split('"').next()?;
        let n: String = v
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let f: f64 = n.parse().ok()?;
        let unit = v.get(n.len()..).unwrap_or_default().trim();
        let px = match unit {
            "" | "px" => f,
            "pt" => f * 96.0 / 72.0,
            "in" => f * 96.0,
            "cm" => f * 96.0 / 2.54,
            "mm" => f * 96.0 / 25.4,
            _ => return None,
        };
        Some(px)
    };
    let (mut w, mut h) = (get("width"), get("height"));
    if w.is_none() || h.is_none() {
        if let Some(p) = tag.find("viewBox=\"") {
            let v: Vec<f64> = tag
                .get(p + 9..)
                .unwrap_or_default()
                .split('"')
                .next()
                .unwrap_or_default()
                .split([' ', ','])
                .filter_map(|s| s.parse().ok())
                .collect();
            if let [_, _, vw, vh] = v.as_slice() {
                w = w.or(Some(*vw));
                h = h.or(Some(*vh));
            }
        }
    }
    match (w, h) {
        (Some(w), Some(h)) if w >= 1.0 && h >= 1.0 && w < 1e6 && h < 1e6 => {
            Ok((w.round() as u32, h.round() as u32))
        }
        _ => Err(invalid(
            "The SVG has no width and height or viewBox to size it by",
        )),
    }
}

/// An inline picture and how it is shown.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct InlinePicture {
    pub image: Image,
    /// Width on the page; with `height` unset the height follows the picture's proportions. Both unset:
    /// the picture's own size (its DPI, 96 when the file has none), shrunk to fit the text width.
    pub width: Option<Length>,
    pub height: Option<Length>,
    /// Alternative text for screen readers.
    pub alt: Option<String>,
    /// The name Word shows in the selection pane.
    pub name: Option<String>,
    /// Mark a purely decorative picture.
    pub decorative: bool,
}

impl InlinePicture {
    pub fn new(image: Image) -> InlinePicture {
        InlinePicture {
            image,
            width: None,
            height: None,
            alt: None,
            name: None,
            decorative: false,
        }
    }
    #[must_use]
    pub fn width(mut self, w: Length) -> Self {
        self.width = Some(w);
        self
    }
    #[must_use]
    pub fn height(mut self, h: Length) -> Self {
        self.height = Some(h);
        self
    }
    #[must_use]
    pub fn alt(mut self, t: &str) -> Self {
        self.alt = Some(t.into());
        self
    }
    /// Mark the picture as decorative: screen readers skip it (Word's "Mark as decorative"). Alternative text
    /// is then not written.
    #[must_use]
    pub fn decorative(mut self) -> Self {
        self.decorative = true;
        self
    }
    #[must_use]
    pub fn name(mut self, t: &str) -> Self {
        self.name = Some(t.into());
        self
    }

    /// Size in EMU. A picture without a size is shown at its own resolution (the DPI in the file, 96 when it
    /// has none), shrunk to `max_width` (the text width) when wider.
    pub(crate) fn extent(&self, max_width: Option<Length>) -> Result<(i64, i64)> {
        let (pw, ph) = (
            f64::from(self.image.width_px),
            f64::from(self.image.height_px),
        );
        let (w, h) = match (self.width, self.height) {
            (Some(w), Some(h)) => (w.emu(), h.emu()),
            (Some(w), None) => (w.emu(), (w.emu() as f64 * ph / pw).round() as i64),
            (None, Some(h)) => ((h.emu() as f64 * pw / ph).round() as i64, h.emu()),
            (None, None) => {
                let (dx, dy) = (
                    f64::from(self.image.dpi.0.max(1.0)),
                    f64::from(self.image.dpi.1.max(1.0)),
                );
                let (mut w, mut h) = (pw * 914_400.0 / dx, ph * 914_400.0 / dy);
                if let Some(m) = max_width.filter(|m| m.0 > 0) {
                    let m = m.emu() as f64;
                    if w > m {
                        h *= m / w;
                        w = m;
                    }
                }
                (w.round() as i64, h.round().max(1.0) as i64)
            }
        };
        // Word's limit is 22 inches on a side (20,116,800 EMU).
        if w <= 0 || h <= 0 || w > 20_116_800 || h > 20_116_800 {
            return Err(invalid("A picture is 1 EMU to 22 inches on a side"));
        }
        Ok((w, h))
    }

    /// The `<w:drawing>` element. `embed` and `svg_embed` are relationship ids; `id` is a unique number.
    pub(crate) fn write(
        &self,
        o: &mut Vec<u8>,
        embed: &str,
        svg_embed: Option<&str>,
        id: u32,
        cx: i64,
        cy: i64,
    ) {
        o.extend_from_slice(b"<w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"");
        num_i(o, cx);
        o.extend_from_slice(b"\" cy=\"");
        num_i(o, cy);
        o.extend_from_slice(
            b"\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"",
        );
        num_i(o, i64::from(id));
        o.extend_from_slice(b"\" name=\"");
        match &self.name {
            Some(n) => attr(o, n),
            None => {
                o.extend_from_slice(b"Picture ");
                num_i(o, i64::from(id));
            }
        }
        o.push(b'"');
        if let Some(a) = self.alt.as_ref().filter(|_| !self.decorative) {
            o.extend_from_slice(b" descr=\"");
            attr(o, a);
            o.push(b'"');
        }
        if self.decorative {
            o.extend_from_slice(b"><a:extLst xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:ext uri=\"{C183D7F6-B498-43B3-948B-1728B52AA6E4}\"><adec:decorative xmlns:adec=\"http://schemas.microsoft.com/office/drawing/2017/decorative\" val=\"1\"/></a:ext></a:extLst></wp:docPr>");
        } else {
            o.extend_from_slice(b"/>");
        }
        o.extend_from_slice(b"<wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" noChangeAspect=\"1\"/></wp:cNvGraphicFramePr><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"");
        match &self.name {
            Some(n) => attr(o, n),
            None => {
                o.extend_from_slice(b"Picture ");
                num_i(o, i64::from(id));
            }
        }
        o.extend_from_slice(b"\"");
        if let Some(a) = self.alt.as_ref().filter(|_| !self.decorative) {
            o.extend_from_slice(b" descr=\"");
            attr(o, a);
            o.push(b'"');
        }
        o.extend_from_slice(b"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"");
        o.extend_from_slice(embed.as_bytes());
        o.extend_from_slice(b"\"");
        if let Some(s) = svg_embed {
            o.extend_from_slice(b"><a:extLst><a:ext uri=\"{96DAC541-7B7A-43D3-8B79-37D633B846F1}\"><asvg:svgBlip xmlns:asvg=\"http://schemas.microsoft.com/office/drawing/2016/SVG/main\" r:embed=\"");
            o.extend_from_slice(s.as_bytes());
            o.extend_from_slice(b"\"/></a:ext></a:extLst></a:blip>");
        } else {
            o.extend_from_slice(b"/>");
        }
        o.extend_from_slice(b"<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"");
        num_i(o, cx);
        o.extend_from_slice(b"\" cy=\"");
        num_i(o, cy);
        o.extend_from_slice(b"\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_sizes_come_from_the_bytes() {
        let png = [
            &b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"[..],
            &[0, 0, 0, 7, 0, 0, 0, 5, 8, 2, 0, 0, 0],
        ]
        .concat();
        let i = Image::from_bytes(png).unwrap();
        assert_eq!(
            (i.format(), i.width_px(), i.height_px()),
            (ImageFormat::Png, 7, 5)
        );
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[9, 0, 4, 0, 0, 0, 0]);
        let i = Image::from_bytes(gif).unwrap();
        assert_eq!(
            (i.format(), i.width_px(), i.height_px()),
            (ImageFormat::Gif, 9, 4)
        );
        let mut bmp = vec![0u8; 30];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18] = 11;
        bmp[22] = 0xFD; // -3: a bottom-up bitmap
        bmp[23] = 0xFF;
        bmp[24] = 0xFF;
        bmp[25] = 0xFF;
        let i = Image::from_bytes(bmp).unwrap();
        assert_eq!(
            (i.format(), i.width_px(), i.height_px()),
            (ImageFormat::Bmp, 11, 3)
        );
        // A JPEG: SOI, an APP0 segment, then SOF0 with 20 high and 30 wide.
        let jpeg = vec![
            0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8, 0, 20, 0, 30, 1, 1, 0x11, 0,
        ];
        let i = Image::from_bytes(jpeg).unwrap();
        assert_eq!(
            (i.format(), i.width_px(), i.height_px()),
            (ImageFormat::Jpeg, 30, 20)
        );
        assert!(Image::from_bytes(b"not a picture".to_vec()).is_err());
        assert!(Image::from_bytes(Vec::new()).is_err());
        assert!(Image::from_bytes(b"\xFF\xD8\xFF".to_vec()).is_err());
    }

    #[test]
    fn svg_sizes() {
        let svg = |tag: &str| format!("<?xml version=\"1.0\"?><svg {tag}></svg>").into_bytes();
        assert_eq!(
            svg_size(&svg("width=\"120\" height=\"60\"")).unwrap(),
            (120, 60)
        );
        assert_eq!(
            svg_size(&svg("width=\"1in\" height=\"0.5in\"")).unwrap(),
            (96, 48)
        );
        assert_eq!(svg_size(&svg("viewBox=\"0 0 30 40\"")).unwrap(), (30, 40));
        // stroke-width is not width.
        assert!(svg_size(&svg("stroke-width=\"3\"")).is_err());
        assert!(svg_size(b"<html>").is_err());
    }
}
