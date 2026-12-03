//! Two .xlsx files compared sheet by sheet: each sheet pair is read, compared and dropped, so memory follows
//! the largest sheet, not the workbook, and a sheet that is byte for byte the same in both files is not read
//! at all.

use super::sheet::{diff_sheets, SheetSource};
use super::{align::Ctx, open, Change, DiffOptions, Loaded};
use crate::error::Result;
use crate::pkg::{parse_xml, Package};
use crate::xlsx::{GridReader, SheetGrid, Xlsx};
use std::borrow::Cow;

/// The part's bytes when the parts are the same: equal size and CRC-32 from the zip directory (cheap, and
/// proof of a difference when they are not), then the bytes themselves, because a matching CRC alone is not
/// proof.
fn same_bytes(pa: &Package, a: &str, pb: &Package, b: &str) -> Result<Option<Vec<u8>>> {
    if pa.size(a) != pb.size(b) {
        return Ok(None);
    }
    if let (Some(x), Some(y)) = (pa.crc32(a), pb.crc32(b)) {
        if x != y {
            return Ok(None);
        }
    }
    let (x, y) = (pa.read(a)?, pb.read(b)?);
    Ok((x == y).then_some(x))
}

fn same_part(pa: &Package, a: &str, pb: &Package, b: &str) -> Result<bool> {
    Ok(same_bytes(pa, a, pb, b)?.is_some())
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// What reading this sheet part would use, at most: (cells with content, bytes of formula text). `None` when
/// a formula is longer than a formula may be (reading it is an error).
fn upper_bounds(xml: &[u8]) -> Option<(u64, u64)> {
    let (mut cells, mut formulas) = (0u64, 0u64);
    let mut at = 0;
    while let Some(p) = xml
        .get(at..)
        .and_then(|t| t.iter().position(|b| *b == b'<'))
        .map(|p| p + at)
    {
        at = p + 1;
        let (Some(&name), Some(&next)) = (xml.get(p + 1), xml.get(p + 2)) else {
            break;
        };
        if !matches!(next, b' ' | b'>' | b'/' | b'\t' | b'\n' | b'\r') {
            continue;
        }
        match name {
            b'c' => {
                // A cell written as `<c .../>` has no content; the tag's end says which.
                let end = find(xml, b">", p)?;
                if xml.get(end.saturating_sub(1)) != Some(&b'/') {
                    cells += 1;
                }
            }
            b'f' => {
                let end = find(xml, b"</f>", p).unwrap_or(xml.len());
                let len = end - p;
                if len > crate::xlsx::MAX_FORMULA_CHARS {
                    return None;
                }
                formulas += len as u64;
            }
            _ => {}
        }
    }
    Some((cells, formulas))
}

struct Lazy<'p> {
    old: GridReader<'p>,
    new: GridReader<'p>,
    /// Whether what a cell's displayed value depends on besides its sheet (shared strings, styles, the date
    /// system) is the same in both files. Worked out once, when first needed.
    context_same: Option<bool>,
}

impl Lazy<'_> {
    fn context_same(&mut self) -> Result<bool> {
        if let Some(c) = self.context_same {
            return Ok(c);
        }
        let mut same = self.old.date1904 == self.new.date1904;
        if same {
            let (co, cn) = (self.old.context_parts()?, self.new.context_parts()?);
            for (x, y) in co.iter().zip(&cn) {
                let x = x.as_deref().filter(|p| self.old.package().has(p));
                let y = y.as_deref().filter(|p| self.new.package().has(p));
                same = match (x, y) {
                    (None, None) => true,
                    (Some(x), Some(y)) => same_part(self.old.package(), x, self.new.package(), y)?,
                    _ => false,
                };
                if !same {
                    break;
                }
            }
        }
        self.context_same = Some(same);
        Ok(same)
    }
}

impl SheetSource<'static> for Lazy<'_> {
    fn read_old(&mut self, i: usize) -> Result<Cow<'static, SheetGrid>> {
        self.old.read(i).map(Cow::Owned)
    }

    fn read_new(&mut self, j: usize) -> Result<Cow<'static, SheetGrid>> {
        self.new.read(j).map(Cow::Owned)
    }

    fn identical(&mut self, i: usize, j: usize) -> Result<bool> {
        if !self.context_same()? {
            return Ok(false);
        }
        let (Some(x), Some(y)) = (self.old.sheet_part(i), self.new.sheet_part(j)) else {
            return Ok(self.old.sheet_part(i).is_none() && self.new.sheet_part(j).is_none());
        };
        let Some(xml) = same_bytes(self.old.package(), x, self.new.package(), y)? else {
            return Ok(false);
        };
        // Reading the sheet would count its cells and formulas against the limits of the workbook; charge
        // them the same way, and read it after all if they might not fit.
        let Some((cells, formulas)) = upper_bounds(&xml) else {
            return Ok(false);
        };
        let formulas = formulas.saturating_mul(4);
        if !(self.old.can_skip(cells, formulas) && self.new.can_skip(cells, formulas)) {
            return Ok(false);
        }
        self.old.skip(cells, formulas);
        self.new.skip(cells, formulas);
        Ok(true)
    }
}

pub(super) fn diff_workbooks(
    a: &Loaded,
    b: &Loaded,
    opts: &DiffOptions,
    ctx: &Ctx,
) -> Result<Vec<Change>> {
    let (pa, ma, _) = open(a.data.clone(), opts)?;
    let (pb, mb, _) = open(b.data.clone(), opts)?;
    let (sa, sb) = (pa.text(&ma)?, pb.text(&mb)?);
    let (da, db) = (parse_xml(&sa)?, parse_xml(&sb)?);
    let old = GridReader::new(Xlsx::new(&pa, &ma, false, opts.read.hidden)?, &da)?;
    let new = GridReader::new(Xlsx::new(&pb, &mb, false, opts.read.hidden)?, &db)?;
    let meta = |r: &GridReader| -> Vec<(String, crate::xlsx::SheetState)> {
        r.entries
            .iter()
            .map(|e| (e.name.clone(), e.state))
            .collect()
    };
    let (mo, mn) = (meta(&old), meta(&new));
    let mut src = Lazy {
        old,
        new,
        context_same: None,
    };
    let out = diff_sheets(&mo, &mn, &mut src, ctx)?;
    if pa.expired() || pb.expired() {
        return Err(crate::error::timeout());
    }
    Ok(out)
}
