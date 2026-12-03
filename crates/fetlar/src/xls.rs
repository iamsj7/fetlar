//! Excel 97-2003 (.xls, BIFF8): the same pages and blocks as the .xlsx reader gives.
//!
//! The file is an OLE/CFB container holding a `Workbook` stream of BIFF8 records. The workbook globals are
//! read first (sheet list, shared strings, number formats, cell styles, date system), then each sheet at
//! the offset the sheet list gives. Cells go into the same grid the .xlsx reader builds, so number formats
//! (through [`crate::numfmt`]), hidden rows and columns, empty-sheet skipping, tables and title rows behave
//! the same.
//!
//! Untrusted input: the stream is capped at the expanded-size limit, every read is bounds-checked, counts
//! from the file are never trusted for allocation, and cells are capped at the cell limit.
//!
//! Not read: BIFF5 (Excel 5/95) files, formulas themselves (the cached result is shown), charts, text boxes, comments,
//! and the code page (BIFF8 text is UTF-16 or Latin-1; byte strings only exist in BIFF5).

use crate::error::{invalid, timeout, too_large, Result};
use crate::model::{Block, DocKind, Document, Kind, Page, Span};
use crate::numfmt::{builtin, general, Format};
use crate::pkg::group;
use crate::util::{rtl_text, strip};
use crate::xlsx::{merged_spans, rows_blocks};
use crate::Options;
use rustc_hash::{FxHashMap, FxHashSet};
use std::io::{Cursor, Read};

/// The OLE/CFB signature that starts every .doc, .xls and .ppt (and an encrypted .xlsx).
pub const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

const BOF: u16 = 0x0809;
const EOF: u16 = 0x000A;
const CONTINUE: u16 = 0x003C;
const FILEPASS: u16 = 0x002F;
const DATEMODE: u16 = 0x0022;
const BOUNDSHEET: u16 = 0x0085;
const SST: u16 = 0x00FC;
const FORMAT: u16 = 0x041E;
const XF: u16 = 0x00E0;
const ROW: u16 = 0x0208;
const COLINFO: u16 = 0x007D;
const WINDOW2: u16 = 0x023E;
const LABELSST: u16 = 0x00FD;
const LABEL: u16 = 0x0204;
const NUMBER: u16 = 0x0203;
const RK: u16 = 0x027E;
const MULRK: u16 = 0x00BD;
const BOOLERR: u16 = 0x0205;
const FORMULA: u16 = 0x0006;
const STRING: u16 = 0x0207;
const RSTRING: u16 = 0x00D6;
const DEFAULTROWHEIGHT: u16 = 0x0225;
const MERGEDCELLS: u16 = 0x00E5;

/// Records that sit between a formula and its string result.
const SHRFMLA: u16 = 0x04BC;
const ARRAY: u16 = 0x0221;
const TABLE: u16 = 0x0236;

const BIFF8: u16 = 0x0600;

fn damaged() -> crate::Error {
    invalid("The Excel file is damaged (its records are cut off or out of order)")
}

/// Which kind of legacy or protected file a CFB container is, by its streams.
pub enum Container {
    Workbook(Vec<u8>),
    Refused(&'static str),
}

/// Open the CFB container and read its workbook stream, or say why the file is not an .xls.
pub fn open(data: Vec<u8>, opts: &Options) -> Result<Container> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(data))
        .map_err(|e| invalid(format!("Not a readable Office file ({e})")))?;
    let name = ["/Workbook", "/Book"].into_iter().find(|n| cf.is_stream(n));
    let Some(name) = name else {
        return Ok(Container::Refused(if cf.is_stream("/EncryptedPackage") {
            "Password-protected Office file; remove the password and save it as .docx, .xlsx or .pptx"
        } else if cf.is_stream("/WordDocument") {
            "Word 97-2003 (.doc) files are not supported yet; save it as .docx"
        } else if cf.is_stream("/PowerPoint Document") {
            "PowerPoint 97-2003 (.ppt) files are not supported yet; save it as .pptx"
        } else {
            "Not a supported Office file (an OLE container without a workbook, document or presentation)"
        }));
    };
    let mut stream = cf
        .open_stream(name)
        .map_err(|e| invalid(format!("Could not read the workbook stream ({e})")))?;
    let max = opts.limits.max_uncompressed_mb.saturating_mul(1 << 20);
    if stream.len() > max {
        return Err(too_large(format!(
            "The workbook stream is {} bytes; the limit is {} MB",
            group(stream.len()),
            opts.limits.max_uncompressed_mb
        )));
    }
    let mut buf = Vec::new();
    stream
        .by_ref()
        .take(max.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| invalid(format!("Could not read the workbook stream ({e})")))?;
    Ok(Container::Workbook(buf))
}

/// Records of a BIFF stream.
struct Recs<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Recs<'a> {
    fn peek_id(&self) -> Option<u16> {
        let h = self.buf.get(self.pos..self.pos + 2)?;
        Some(u16::from_le_bytes([*h.first()?, *h.get(1)?]))
    }

    /// The next record's id and data; None at the end of the stream or when the last record is cut off.
    fn next(&mut self) -> Option<(u16, &'a [u8])> {
        let h = self.buf.get(self.pos..self.pos.checked_add(4)?)?;
        let id = u16::from_le_bytes([*h.first()?, *h.get(1)?]);
        let len = u16::from_le_bytes([*h.get(2)?, *h.get(3)?]) as usize;
        let start = self.pos + 4;
        let data = self.buf.get(start..start.checked_add(len)?)?;
        self.pos = start + len;
        Some((id, data))
    }

    /// `first` and the CONTINUE records that follow it.
    fn with_continue(&mut self, first: &'a [u8]) -> Segs<'a> {
        let mut segs = vec![first];
        while self.peek_id() == Some(CONTINUE) {
            match self.next() {
                Some((_, d)) => segs.push(d),
                None => break,
            }
        }
        Segs { segs, i: 0, p: 0 }
    }
}

/// A record split over CONTINUE records, read as one byte stream.
struct Segs<'a> {
    segs: Vec<&'a [u8]>,
    i: usize,
    p: usize,
}

impl Segs<'_> {
    fn cur_len(&self) -> usize {
        self.segs.get(self.i).map_or(0, |s| s.len())
    }

    /// Move to the next segment when this one is used up. False when there is none.
    fn fill(&mut self) -> bool {
        while self.p >= self.cur_len() {
            if self.i + 1 >= self.segs.len() {
                return false;
            }
            self.i += 1;
            self.p = 0;
        }
        true
    }

    fn u8(&mut self) -> Option<u8> {
        if !self.fill() {
            return None;
        }
        let b = *self.segs.get(self.i)?.get(self.p)?;
        self.p += 1;
        Some(b)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.u8()?, self.u8()?]))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes([
            self.u8()?,
            self.u8()?,
            self.u8()?,
            self.u8()?,
        ]))
    }

    /// Skip bytes, across CONTINUE boundaries.
    fn skip(&mut self, mut n: usize) -> Option<()> {
        while n > 0 {
            if !self.fill() {
                return None;
            }
            let k = n.min(self.cur_len() - self.p);
            self.p += k;
            n -= k;
        }
        Some(())
    }

    /// The bytes left in the whole record (for a cheap sanity bound).
    fn left(&self) -> usize {
        self.segs
            .iter()
            .skip(self.i)
            .map(|s| s.len())
            .sum::<usize>()
            .saturating_sub(self.p)
    }

    /// `cch` characters, 8-bit (Latin-1) or UTF-16. A string cut by a CONTINUE record repeats its
    /// encoding flag at the start of the next piece.
    fn chars(&mut self, cch: usize, mut wide: bool) -> Option<String> {
        let mut units: Vec<u16> = Vec::with_capacity(cch.min(self.left()));
        while units.len() < cch {
            if self.p >= self.cur_len() {
                if self.i + 1 >= self.segs.len() {
                    return None;
                }
                self.i += 1;
                self.p = 0;
                wide = self.u8()? & 1 != 0;
                continue;
            }
            let seg = self.segs.get(self.i)?;
            let rest = seg.get(self.p..)?;
            let per = if wide { 2 } else { 1 };
            let n = (cch - units.len()).min(rest.len() / per);
            if n == 0 {
                return None; // half a UTF-16 unit at the end of a piece
            }
            let bytes = rest.get(..n * per)?;
            if wide {
                units.extend(
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c)),
                );
            } else {
                units.extend(bytes.iter().map(|&b| u16::from(b)));
            }
            self.p += n * per;
        }
        Some(String::from_utf16_lossy(&units))
    }

    /// An Excel string: `cch_bytes` (1 or 2) of length, flags, optional rich-text and phonetic headers,
    /// the characters, then the rich-text runs and phonetic data (skipped: they are not the cell text).
    fn xl_string(&mut self, cch_bytes: usize) -> Option<String> {
        let cch = if cch_bytes == 1 {
            usize::from(self.u8()?)
        } else {
            usize::from(self.u16()?)
        };
        let flags = self.u8()?;
        let crun = if flags & 0x08 != 0 {
            usize::from(self.u16()?)
        } else {
            0
        };
        let cb_ext = if flags & 0x04 != 0 {
            self.u32()? as usize
        } else {
            0
        };
        let s = self.chars(cch, flags & 1 != 0)?;
        self.skip(crun * 4)?;
        self.skip(cb_ext)?;
        Some(s)
    }
}

fn le16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(at)?, *d.get(at + 1)?]))
}

fn le32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *d.get(at)?,
        *d.get(at + 1)?,
        *d.get(at + 2)?,
        *d.get(at + 3)?,
    ]))
}

fn le_f64(d: &[u8], at: usize) -> Option<f64> {
    let b = d.get(at..at + 8)?;
    let mut a = [0u8; 8];
    a.copy_from_slice(b);
    Some(f64::from_le_bytes(a))
}

/// An RK number (a 30-bit integer or the top of an f64, optionally divided by 100).
fn rk(v: u32) -> f64 {
    let x = if v & 2 != 0 {
        f64::from((v as i32) >> 2)
    } else {
        f64::from_bits(u64::from(v & 0xFFFF_FFFC) << 32)
    };
    if v & 1 != 0 {
        x / 100.0
    } else {
        x
    }
}

fn error_text(code: u8) -> &'static str {
    match code {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0F => "#VALUE!",
        0x17 => "#REF!",
        0x1D => "#NAME?",
        0x24 => "#NUM!",
        0x2A => "#N/A",
        0x2B => "#GETTING_DATA",
        _ => "#VALUE!",
    }
}

struct Sheet {
    name: String,
    offset: usize,
    /// 0 visible, 1 hidden, 2 very hidden.
    state: u8,
}

struct Globals {
    sheets: Vec<Sheet>,
    shared: Vec<String>,
    /// Number format per cell style (XF) index.
    xf_fmt: Vec<Format>,
    date1904: bool,
    /// The stream ended before the workbook globals did.
    cut_short: bool,
}

/// What one sheet's records gave.
#[derive(Default)]
struct Grid {
    cells: FxHashMap<u16, Vec<(u16, String)>>,
    hidden_rows: FxHashSet<u16>,
    hidden_cols: FxHashSet<u16>,
    /// Rows that have a ROW record, and whether rows without one are hidden (DEFAULTROWHEIGHT).
    row_records: FxHashSet<u16>,
    default_hidden: bool,
    /// Merged ranges: first row, first column, last row, last column.
    merges: Vec<(u16, u16, u16, u16)>,
    rtl: bool,
    cut: bool,
}

/// Over the deadline: stop with a timeout error.
struct Clock {
    deadline: Option<std::time::Instant>,
    ticks: u32,
}

impl Clock {
    fn tick(&mut self) -> Result<()> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 511 == 0
            && self
                .deadline
                .is_some_and(|d| std::time::Instant::now() >= d)
        {
            return Err(timeout());
        }
        Ok(())
    }
}

fn globals(buf: &[u8], opts: &Options, clock: &mut Clock) -> Result<Globals> {
    let mut recs = Recs { buf, pos: 0 };
    let mut g = Globals {
        sheets: Vec::new(),
        shared: Vec::new(),
        xf_fmt: Vec::new(),
        date1904: false,
        cut_short: false,
    };
    let mut custom: FxHashMap<u16, String> = FxHashMap::default();
    let mut xf_ids: Vec<u16> = Vec::new();
    match recs.next() {
        Some((BOF, d)) => match le16(d, 0) {
            Some(BIFF8) => {}
            Some(0x0500) => {
                return Err(invalid(
                    "Excel 5.0/95 (BIFF5) files are not supported yet; save it as .xlsx",
                ))
            }
            _ => return Err(damaged()),
        },
        _ => return Err(damaged()),
    }
    let mut depth = 0usize;
    let mut done = false;
    while let Some((id, data)) = recs.next() {
        clock.tick()?;
        match id {
            BOF => depth += 1,
            EOF => {
                if depth == 0 {
                    done = true;
                    break;
                }
                depth -= 1;
            }
            _ if depth > 0 => {}
            FILEPASS => {
                return Err(invalid(
                    "Password-protected Excel file; remove the password and save it as .xlsx",
                ))
            }
            DATEMODE => g.date1904 = le16(data, 0).is_some_and(|v| v != 0),
            BOUNDSHEET => {
                let offset = le32(data, 0).ok_or_else(damaged)? as usize;
                let state = *data.get(4).ok_or_else(damaged)?;
                let kind = *data.get(5).ok_or_else(damaged)?;
                let mut s = Segs {
                    segs: vec![data.get(6..).unwrap_or_default()],
                    i: 0,
                    p: 0,
                };
                let name = s.xl_string(1).ok_or_else(damaged)?;
                // Visible worksheets; hidden and very hidden ones only with `hidden`. Chart, macro and
                // module sheets hold no cells.
                if kind == 0 && (state & 3 == 0 || opts.hidden) {
                    g.sheets.push(Sheet {
                        name,
                        offset,
                        state: state & 3,
                    });
                }
                if g.sheets.len() as u64 > opts.limits.max_pages {
                    return Err(too_large(format!(
                        "Workbook has more than {} sheets; limit is {}",
                        opts.limits.max_pages, opts.limits.max_pages
                    )));
                }
            }
            SST => {
                let mut s = recs.with_continue(data);
                s.u32().ok_or_else(damaged)?; // total references
                let unique = s.u32().ok_or_else(damaged)? as usize;
                // Every string takes at least three bytes: a larger count is a lie.
                if unique > s.left() / 3 + 1 {
                    return Err(damaged());
                }
                for _ in 0..unique {
                    clock.tick()?;
                    match s.xl_string(2) {
                        Some(t) => g.shared.push(t),
                        None => return Err(damaged()),
                    }
                }
            }
            FORMAT => {
                let mut s = recs.with_continue(data);
                if let (Some(fid), Some(code)) = (s.u16(), s.xl_string(2)) {
                    custom.insert(fid, code);
                }
            }
            XF => xf_ids.push(le16(data, 2).ok_or_else(damaged)?),
            _ => {}
        }
    }
    if !done {
        // Cut off in the globals: the sheets listed so far can still be tried.
        if g.sheets.is_empty() {
            return Err(damaged());
        }
        g.cut_short = true;
    }
    let mut compiled: FxHashMap<String, Format> = FxHashMap::default();
    for fid in xf_ids {
        let code = custom
            .get(&fid)
            .map(String::as_str)
            .or_else(|| builtin(i64::from(fid)))
            .unwrap_or("General");
        let f = compiled
            .entry(code.to_string())
            .or_insert_with(|| Format::new(code))
            .clone();
        g.xf_fmt.push(f);
    }
    Ok(g)
}

impl Globals {
    fn number(&self, xf: u16, v: f64) -> String {
        match self.xf_fmt.get(usize::from(xf)) {
            // Excel's `_)` and `?` padding is layout: the cell text is trimmed.
            Some(f) => strip(&f.apply(v, self.date1904)).to_string(),
            None => general(v),
        }
    }
}

/// Add a cell, counting it against the cell budget. Blank values are not cells.
fn put(grid: &mut Grid, left: &mut i64, r: u16, c: u16, v: String) {
    if v.is_empty() || grid.cut || c > 255 {
        return;
    }
    if *left <= 0 {
        grid.cut = true;
        return;
    }
    *left -= 1;
    grid.cells.entry(r).or_default().push((c, v));
}

fn sheet_grid(
    buf: &[u8],
    offset: usize,
    g: &Globals,
    left: &mut i64,
    clock: &mut Clock,
    hidden: bool,
) -> Result<(Grid, usize, bool)> {
    let mut recs = Recs { buf, pos: offset };
    match recs.next() {
        Some((BOF, _)) => {}
        _ => return Err(damaged()),
    }
    let mut grid = Grid::default();
    // A formula whose text result arrives in the STRING record after it.
    let mut pending: Option<(u16, u16)> = None;
    let mut depth = 0usize;
    let mut done = false;
    while let Some((id, data)) = recs.next() {
        clock.tick()?;
        if grid.cut {
            // The cell budget is spent: nothing more is kept, so nothing more is decoded.
            done = true;
            break;
        }
        match id {
            BOF => depth += 1,
            EOF => {
                if depth == 0 {
                    done = true;
                    break;
                }
                depth -= 1;
            }
            _ if depth > 0 => {}
            DEFAULTROWHEIGHT => {
                grid.default_hidden = !hidden && le16(data, 0).is_some_and(|f| f & 2 != 0);
            }
            ROW => {
                if let Some(r) = le16(data, 0) {
                    grid.row_records.insert(r);
                }
                if !hidden && le16(data, 12).is_some_and(|f| f & 0x20 != 0) {
                    if let Some(r) = le16(data, 0) {
                        grid.hidden_rows.insert(r);
                    }
                }
            }
            COLINFO => {
                if !hidden && le16(data, 8).is_some_and(|f| f & 1 != 0) {
                    if let (Some(a), Some(b)) = (le16(data, 0), le16(data, 2)) {
                        // Excel has 256 columns here; a wider range is clamped.
                        grid.hidden_cols.extend(a..=b.min(255).max(a));
                    }
                }
            }
            MERGEDCELLS => {
                // A count, then 8-byte ranges (first row, last row, first column, last column).
                for e in data.get(2..).unwrap_or_default().as_chunks::<8>().0 {
                    if let (Some(r0), Some(r1), Some(c0), Some(c1)) =
                        (le16(e, 0), le16(e, 2), le16(e, 4), le16(e, 6))
                    {
                        if grid.merges.len() < 65_536 {
                            grid.merges
                                .push((r0.min(r1), c0.min(c1), r0.max(r1), c0.max(c1)));
                        }
                    }
                }
            }
            WINDOW2 => grid.rtl = le16(data, 0).is_some_and(|f| f & 0x40 != 0),
            NUMBER => {
                let (r, c, x) = (le16(data, 0), le16(data, 2), le16(data, 4));
                if let (Some(r), Some(c), Some(x), Some(v)) = (r, c, x, le_f64(data, 6)) {
                    put(&mut grid, left, r, c, g.number(x, v));
                }
            }
            RK => {
                let (r, c, x) = (le16(data, 0), le16(data, 2), le16(data, 4));
                if let (Some(r), Some(c), Some(x), Some(v)) = (r, c, x, le32(data, 6)) {
                    put(&mut grid, left, r, c, g.number(x, rk(v)));
                }
            }
            MULRK => {
                if let (Some(r), Some(c0)) = (le16(data, 0), le16(data, 2)) {
                    // (xf, rk) of six bytes each, then the last column.
                    let body = data
                        .get(4..data.len().saturating_sub(2))
                        .unwrap_or_default();
                    for (k, e) in body.as_chunks::<6>().0.iter().enumerate() {
                        let (Some(x), Some(v)) = (le16(e, 0), le32(e, 2)) else {
                            break;
                        };
                        let Some(c) = u16::try_from(usize::from(c0) + k).ok() else {
                            break;
                        };
                        put(&mut grid, left, r, c, g.number(x, rk(v)));
                    }
                }
            }
            LABELSST => {
                let (r, c) = (le16(data, 0), le16(data, 2));
                if let (Some(r), Some(c), Some(i)) = (r, c, le32(data, 6)) {
                    let s = g.shared.get(i as usize).cloned().unwrap_or_default();
                    put(&mut grid, left, r, c, s);
                }
            }
            LABEL | RSTRING => {
                let (r, c) = (le16(data, 0), le16(data, 2));
                if let (Some(r), Some(c)) = (r, c) {
                    let mut s = recs.with_continue(data.get(6..).unwrap_or_default());
                    if let Some(t) = s.xl_string(2) {
                        put(&mut grid, left, r, c, t);
                    }
                }
            }
            BOOLERR => {
                let (r, c) = (le16(data, 0), le16(data, 2));
                if let (Some(r), Some(c), Some(v), Some(is_err)) = (r, c, data.get(6), data.get(7))
                {
                    let t = if *is_err != 0 {
                        error_text(*v).to_string()
                    } else if *v != 0 {
                        "TRUE".into()
                    } else {
                        "FALSE".into()
                    };
                    put(&mut grid, left, r, c, t);
                }
            }
            FORMULA => {
                pending = None;
                let (r, c, x) = (le16(data, 0), le16(data, 2), le16(data, 4));
                let (Some(r), Some(c), Some(x)) = (r, c, x) else {
                    continue;
                };
                let Some(res) = data.get(6..14) else { continue };
                if res.get(6..8) == Some(&[0xFF, 0xFF]) {
                    match (res.first(), res.get(2)) {
                        (Some(0), _) => pending = Some((r, c)),
                        (Some(1), Some(b)) => put(
                            &mut grid,
                            left,
                            r,
                            c,
                            if *b != 0 { "TRUE" } else { "FALSE" }.into(),
                        ),
                        (Some(2), Some(e)) => put(&mut grid, left, r, c, error_text(*e).into()),
                        _ => {} // an empty string result
                    }
                } else if let Some(v) = le_f64(data, 6) {
                    put(&mut grid, left, r, c, g.number(x, v));
                }
            }
            STRING => {
                if let Some((r, c)) = pending.take() {
                    let mut s = recs.with_continue(data);
                    if let Some(t) = s.xl_string(2) {
                        put(&mut grid, left, r, c, t);
                    }
                }
            }
            SHRFMLA | ARRAY | TABLE => {} // keep `pending`
            _ => pending = None,
        }
    }
    Ok((grid, recs.pos, done))
}

/// A sheet's rows (None: a blank row) and its merged cells.
type RowsAndSpans = (Vec<Option<Vec<String>>>, Vec<Span>);

/// The table rows of a sheet (None: a blank row between runs of rows), like the .xlsx reader's.
fn sheet_rows(mut grid: Grid, left: &mut i64) -> Result<RowsAndSpans> {
    if grid.default_hidden {
        // Rows without a ROW record are hidden: only the rows that have one (and are not hidden) show.
        let shown: FxHashSet<u16> = grid
            .row_records
            .iter()
            .copied()
            .filter(|r| !grid.hidden_rows.contains(r))
            .collect();
        grid.cells.retain(|r, _| shown.contains(r));
        grid.hidden_rows.clear();
    }
    for r in &grid.hidden_rows {
        grid.cells.remove(r);
    }
    for cells in grid.cells.values_mut() {
        cells.sort_by_key(|(c, _)| *c); // stable: equal columns keep record order
        let mut out: Vec<(u16, String)> = Vec::with_capacity(cells.len());
        for (c, v) in cells.drain(..) {
            if grid.hidden_cols.contains(&c) {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.0 == c => last.1 = v,
                _ => out.push((c, v)),
            }
        }
        *cells = out;
    }
    let mut rows_idx: Vec<u16> = grid
        .cells
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(r, _)| *r)
        .collect();
    rows_idx.sort_unstable();
    let mut used: Vec<u16> = rows_idx
        .iter()
        .flat_map(|r| grid.cells.get(r).into_iter().flatten().map(|(c, _)| *c))
        .collect();
    used.sort_unstable();
    used.dedup();
    // The padded table is memory too: its empty slots are charged to the workbook's cell limit, so
    // scattered cells (or many small sheets) cannot add up to a huge allocation.
    let real: usize = rows_idx
        .iter()
        .map(|r| grid.cells.get(r).map_or(0, Vec::len))
        .sum();
    let extra = (rows_idx.len() as u128 * used.len() as u128).saturating_sub(real as u128);
    // Up to four slots per cell is ordinary layout and costs nothing extra: those cells were charged.
    let sparse = rows_idx.len() as u128 * used.len() as u128 > real as u128 * 4;
    if sparse && extra > u128::try_from((*left).max(0)).unwrap_or(0) {
        return Err(too_large(format!(
            "Sheet is too sparse to tabulate ({} rows x {} columns)",
            group(rows_idx.len() as u64),
            group(used.len() as u64)
        )));
    }
    if sparse {
        *left -= extra as i64;
    }
    let pos: FxHashMap<u16, usize> = used.iter().enumerate().map(|(i, c)| (*c, i)).collect();
    let mut hidden_sorted: Vec<u16> = grid.hidden_rows.iter().copied().collect();
    hidden_sorted.sort_unstable();
    let hidden_between = |a: u16, b: u16| -> usize {
        let lo = hidden_sorted.partition_point(|&h| h <= a);
        let hi = hidden_sorted.partition_point(|&h| h < b);
        hi.saturating_sub(lo)
    };
    let mut out_of: Vec<usize> = Vec::with_capacity(rows_idx.len());
    let mut out: Vec<Option<Vec<String>>> = Vec::with_capacity(rows_idx.len());
    let mut prev: Option<u16> = None;
    for &r in &rows_idx {
        if let Some(p) = prev {
            // A gap between two rows is a blank row (a table separator) unless every row in it is hidden.
            let blank = if grid.default_hidden {
                false
            } else {
                usize::from(r - p - 1) > hidden_between(p, r)
            };
            if blank {
                out.push(None);
            }
        }
        let mut line = vec![String::new(); used.len()];
        if let Some(cells) = grid.cells.get_mut(&r) {
            for (c, v) in cells.drain(..) {
                if let Some(slot) = pos.get(&c).and_then(|&j| line.get_mut(j)) {
                    *slot = v;
                }
            }
        }
        out_of.push(out.len());
        out.push(Some(line));
        prev = Some(r);
    }
    let merges: Vec<(i64, i64, i64, i64)> = grid
        .merges
        .iter()
        .map(|&(r0, c0, r1, c1)| (i64::from(r0), i64::from(c0), i64::from(r1), i64::from(c1)))
        .collect();
    let (rows_i, used_i): (Vec<i64>, Vec<i64>) = (
        rows_idx.iter().map(|&r| i64::from(r)).collect(),
        used.iter().map(|&c| i64::from(c)).collect(),
    );
    let spans = merged_spans(&merges, &rows_i, &out_of, &used_i);
    Ok((out, spans))
}

/// Blocks of one sheet: its name as a heading, then runs of non-blank rows as paragraphs and tables.
/// Kept in step with `Xlsx::sheet_blocks`.
fn sheet_blocks(
    name: &str,
    rows: Vec<Option<Vec<String>>>,
    spans: &[Span],
    rtl: bool,
) -> Option<Vec<Block>> {
    let mut blocks =
        vec![Block::text(Kind::Heading, name, Some(rtl_text(name) || rtl)).with_level(2)];
    blocks.extend(rows_blocks(rows, spans, rtl));
    Some(blocks).filter(|b| b.len() > 1)
}

/// Read the `Workbook` stream's bytes as a document.
pub fn read(buf: &[u8], opts: &Options) -> Result<Document> {
    let mut clock = Clock {
        deadline: opts.deadline,
        ticks: 0,
    };
    let g = globals(buf, opts, &mut clock)?;
    let mut left = i64::try_from(opts.limits.max_cells).unwrap_or(i64::MAX);
    let mut pages = Vec::new();
    let mut warnings = Vec::new();
    let mut cut_before = false;
    if g.cut_short {
        warnings.push("The file is cut off: part of the workbook could not be read.".into());
    }
    // Where each sheet's records were read from: two sheets cannot share records.
    let mut read_ranges: Vec<(usize, usize)> = Vec::new();
    let mut damage = g.cut_short;
    for sh in &g.sheets {
        if read_ranges
            .iter()
            .any(|&(a, b)| sh.offset >= a && sh.offset < b)
        {
            damage = true;
            warnings.push(format!(
                "Sheet \"{}\" is listed at the same place as another sheet and was skipped.",
                sh.name
            ));
            continue;
        }
        let (grid, end, complete) =
            match sheet_grid(buf, sh.offset, &g, &mut left, &mut clock, opts.hidden) {
                Ok(r) => r,
                Err(e @ (crate::Error::TooLarge(_) | crate::Error::Timeout(_))) => return Err(e),
                Err(_) => {
                    damage = true;
                    warnings.push(format!(
                        "Sheet \"{}\" could not be found in the file and was skipped.",
                        sh.name
                    ));
                    continue;
                }
            };
        read_ranges.push((sh.offset, end));
        if !complete {
            damage = true;
            warnings.push(format!(
                "Sheet \"{}\" is cut off; the cells after the cut are not shown.",
                sh.name
            ));
        }
        let (cut, rtl) = (grid.cut, grid.rtl);
        let (rows, spans) = match sheet_rows(grid, &mut left) {
            Ok(r) => r,
            Err(e @ crate::Error::TooLarge(_)) => {
                warnings.push(format!("Sheet \"{}\" was skipped: {e}.", sh.name));
                continue;
            }
            Err(e) => return Err(e),
        };
        let blocks = sheet_blocks(&sh.name, rows, &spans, rtl);
        let blocks = match (blocks, cut && !cut_before) {
            (b, true) => {
                cut_before = true;
                let msg = format!(
                    "This workbook has more than {} non-empty cells; the cells after that are not shown.",
                    group(opts.limits.max_cells)
                );
                warnings.push(format!(
                    "Sheet \"{}\": {msg} Raise the cell limit to read them.",
                    sh.name
                ));
                let mut b = b.unwrap_or_else(|| {
                    vec![Block::text(Kind::Heading, sh.name.as_str(), None).with_level(2)]
                });
                b.push(Block::text(
                    Kind::Paragraph,
                    format!("Note: {msg}"),
                    Some(false),
                ));
                Some(b)
            }
            (b, false) => b,
        };
        if let Some(blocks) = blocks {
            pages.push(Page {
                number: pages.len() + 1,
                title: Some(sh.name.clone()),
                blocks,
            });
        }
    }
    if damage && pages.is_empty() {
        return Err(damaged());
    }
    Ok(Document {
        // The same model as a .xlsx workbook, so every consumer treats it as a spreadsheet.
        kind: DocKind::Xlsx,
        pages,
        warnings,
    })
}

/// Every sheet as a cell grid (1-based row and column, the text Excel shows), for comparing workbooks.
/// Hidden sheets, rows and columns are left out unless `opts.hidden`. Cells keep their position: nothing
/// is padded or moved the way the table view does.
pub(crate) fn grids(buf: &[u8], opts: &Options) -> Result<Vec<crate::xlsx::SheetGrid>> {
    use crate::xlsx::{GridCell, SheetGrid, SheetState};
    let mut clock = Clock {
        deadline: opts.deadline,
        ticks: 0,
    };
    let g = globals(buf, opts, &mut clock)?;
    let mut left = i64::try_from(opts.limits.max_cells).unwrap_or(i64::MAX);
    let mut out = Vec::new();
    let mut read_ranges: Vec<(usize, usize)> = Vec::new();
    for sh in &g.sheets {
        if read_ranges
            .iter()
            .any(|&(a, b)| sh.offset >= a && sh.offset < b)
        {
            continue;
        }
        let (mut grid, end, _) =
            sheet_grid(buf, sh.offset, &g, &mut left, &mut clock, opts.hidden)?;
        read_ranges.push((sh.offset, end));
        if grid.default_hidden {
            let shown: FxHashSet<u16> = grid
                .row_records
                .iter()
                .copied()
                .filter(|r| !grid.hidden_rows.contains(r))
                .collect();
            grid.cells.retain(|r, _| shown.contains(r));
        }
        let mut cells = crate::xlsx::Cells::new();
        for (r, row) in &grid.cells {
            if grid.hidden_rows.contains(r) {
                continue;
            }
            for (c, v) in row {
                if grid.hidden_cols.contains(c) {
                    continue;
                }
                // 0-based on disk; a later record for the same cell wins, as in the table view.
                cells.insert(
                    (u32::from(*r) + 1, u32::from(*c) + 1),
                    GridCell {
                        value: v.clone(),
                        formula: None,
                    },
                );
            }
        }
        cells.finish();
        out.push(SheetGrid {
            name: sh.name.clone(),
            state: match sh.state {
                0 => SheetState::Visible,
                1 => SheetState::Hidden,
                _ => SheetState::VeryHidden,
            },
            cells,
        });
    }
    if g.cut_short && out.is_empty() {
        return Err(damaged());
    }
    Ok(out)
}

#[cfg(test)]
// Test code: building records by hand is clearest with direct indexing and unwrap.
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::RenderOptions;

    fn rec(id: u16, data: &[u8]) -> Vec<u8> {
        let mut v = id.to_le_bytes().to_vec();
        v.extend((data.len() as u16).to_le_bytes());
        v.extend_from_slice(data);
        v
    }

    fn u16s(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// A workbook with the given SST records (SST then CONTINUEs) and the cell records of one sheet.
    fn workbook(sst: &[Vec<u8>], cells: &[Vec<u8>]) -> Vec<u8> {
        let bof = |t: u16| {
            let mut d = BIFF8.to_le_bytes().to_vec();
            d.extend(t.to_le_bytes());
            d.extend([0u8; 12]);
            rec(BOF, &d)
        };
        let mut globals = bof(5);
        let mut bs = vec![0u8; 4]; // offset, patched below
        bs.extend([0, 0, 1, 0, b'S']);
        let bs_at = globals.len();
        globals.extend(rec(BOUNDSHEET, &bs));
        for s in sst {
            globals.extend(s);
        }
        globals.extend(rec(EOF, &[]));
        let off = globals.len() as u32;
        globals[bs_at + 4..bs_at + 8].copy_from_slice(&off.to_le_bytes());
        let mut out = globals;
        out.extend(bof(0x10));
        for c in cells {
            out.extend(c);
        }
        out.extend(rec(EOF, &[]));
        out
    }

    fn cell(id: u16, r: u16, c: u16, rest: &[u8]) -> Vec<u8> {
        let mut d = r.to_le_bytes().to_vec();
        d.extend(c.to_le_bytes());
        d.extend_from_slice(rest);
        rec(id, &d)
    }

    fn text(buf: &[u8]) -> String {
        read(buf, &Options::default())
            .unwrap()
            .to_text(&RenderOptions::default())
    }

    #[test]
    fn sst_skips_rich_runs_and_phonetics_and_joins_continue_pieces() {
        // String 0: rich (2 runs) and phonetic (6 bytes). String 1: UTF-16 cut by a CONTINUE that switches
        // to 8-bit. String 2 follows right after.
        let mut sst = 3u32.to_le_bytes().to_vec();
        sst.extend(3u32.to_le_bytes());
        sst.extend(3u16.to_le_bytes());
        sst.push(0x0C); // rich + phonetic, 8-bit
        sst.extend(2u16.to_le_bytes());
        sst.extend(6u32.to_le_bytes());
        sst.extend(b"abc");
        sst.extend([0u8; 8]); // runs
        sst.extend([9u8; 6]); // phonetic
        sst.extend(4u16.to_le_bytes());
        sst.push(1); // UTF-16
        sst.extend(u16s("مر")); // two of four characters
        let cont: Vec<u8> = [vec![0u8], b"xy".to_vec()] // the rest is 8-bit
            .concat();
        let mut cont2 = Vec::new();
        cont2.extend(2u16.to_le_bytes());
        cont2.push(0);
        cont2.extend(b"ok");
        let sst = [rec(SST, &sst), rec(CONTINUE, &cont), rec(CONTINUE, &cont2)];
        let cells = [
            cell(LABELSST, 0, 0, &[0, 0, 0, 0, 0, 0]),
            cell(LABELSST, 1, 0, &[0, 0, 1, 0, 0, 0]),
            cell(LABELSST, 2, 0, &[0, 0, 2, 0, 0, 0]),
            // out of range: an empty cell, not an error
            cell(LABELSST, 3, 0, &[0, 0, 99, 0, 0, 0]),
        ];
        let t = text(&workbook(&sst, &cells));
        assert!(t.contains("abc"), "{t}");
        assert!(t.contains("مرxy"), "{t}");
        assert!(t.contains("ok"), "{t}");
    }

    #[test]
    fn numbers_blanks_and_label_records() {
        let mut mulrk = Vec::new();
        mulrk.extend(0u16.to_le_bytes()); // xf
        mulrk.extend(((5u32 << 2) | 2).to_le_bytes()); // integer 5
        mulrk.extend(0u16.to_le_bytes());
        mulrk.extend((((-7i32) as u32) << 2 | 2).to_le_bytes()); // integer -7
        mulrk.extend(2u16.to_le_bytes()); // last column
        let rk100 = (12_345u32 << 2) | 3; // 123.45
        let mut label = 3u16.to_le_bytes().to_vec();
        label.push(0);
        label.extend(b"lbl");
        let mut num = vec![0u8, 0];
        num.extend(0.5f64.to_le_bytes());
        let cells = [
            cell(MULRK, 0, 0, &mulrk),
            cell(RK, 1, 0, &[&[0, 0][..], &rk100.to_le_bytes()].concat()),
            cell(LABEL, 2, 0, &[&[0, 0][..], &label].concat()),
            cell(0x0201, 3, 0, &[0, 0]), // BLANK
            cell(0x0203, 4, 0, &num),
            // BOOLERR: FALSE and #N/A
            cell(BOOLERR, 5, 0, &[0, 0, 0, 0]),
            cell(BOOLERR, 5, 1, &[0, 0, 0x2A, 1]),
        ];
        let t = text(&workbook(&[], &cells));
        let rows: Vec<&str> = t.lines().collect();
        assert_eq!(
            rows,
            ["S", "5\t-7", "123.45\t", "lbl\t", "0.5", "FALSE\t#N/A"]
        );
    }

    #[test]
    fn broken_streams_are_errors() {
        assert!(read(&[], &Options::default()).is_err());
        assert!(read(&rec(EOF, &[]), &Options::default()).is_err());
        let mut ok = workbook(&[], &[cell(RK, 0, 0, &[0, 0, 0, 0, 0, 0])]);
        assert!(read(&ok, &Options::default()).is_ok());
        ok.pop(); // a cut-off last record: the cells before it are kept, and it is said
        let doc = read(&ok, &Options::default()).unwrap();
        assert!(doc.warnings.iter().any(|w| w.contains("cut off")));
        // Cut off before any sheet starts: nothing to show.
        assert!(read(ok.get(..20).unwrap(), &Options::default()).is_err());
        // A shared string count far above what the record can hold.
        let mut sst = u32::MAX.to_le_bytes().to_vec();
        sst.extend(u32::MAX.to_le_bytes());
        assert!(read(&workbook(&[rec(SST, &sst)], &[]), &Options::default()).is_err());
        // A sheet offset beyond the stream.
        let mut w = workbook(&[], &[]);
        w[4 + 16 + 4..4 + 16 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&w, &Options::default()).is_err());
    }

    /// A workbook of sheets (each a list of cell records); `listings` are indexes into `sheets`, one
    /// BOUNDSHEET each, so a sheet can be listed any number of times.
    fn multi(sheets: &[Vec<Vec<u8>>], listings: &[usize]) -> Vec<u8> {
        let bof = |t: u16| {
            let mut d = BIFF8.to_le_bytes().to_vec();
            d.extend(t.to_le_bytes());
            d.extend([0u8; 12]);
            rec(BOF, &d)
        };
        let bs_len = 4 + 6 + 3; // record header, body with a one-letter name
        let globals_len = bof(5).len() + listings.len() * bs_len + 4;
        let bodies: Vec<Vec<u8>> = sheets
            .iter()
            .map(|cells| {
                let mut b = bof(0x10);
                for c in cells {
                    b.extend(c);
                }
                b.extend(rec(EOF, &[]));
                b
            })
            .collect();
        let mut starts = Vec::new();
        let mut at = globals_len;
        for b in &bodies {
            starts.push(at);
            at += b.len();
        }
        let mut out = bof(5);
        for &i in listings {
            let mut bs = (starts[i] as u32).to_le_bytes().to_vec();
            bs.extend([0, 0, 1, 0, b'S']);
            out.extend(rec(BOUNDSHEET, &bs));
        }
        out.extend(rec(EOF, &[]));
        for b in &bodies {
            out.extend(b);
        }
        out
    }

    fn num_cell(r: u16, c: u16, v: f64) -> Vec<u8> {
        let mut d = vec![0u8, 0];
        d.extend(v.to_le_bytes());
        cell(NUMBER, r, c, &d)
    }

    #[test]
    fn a_hidden_sheet_keeps_its_visibility_in_the_grids() {
        let sheet = vec![num_cell(0, 0, 1.0)];
        let mut book = multi(&[sheet.clone(), sheet], &[0, 1]);
        // The two BOUNDSHEET records follow the opening BOF; byte 4 of a body is the state.
        let bof_len = 4 + 2 + 2 + 12;
        let bs_len = 4 + 6 + 3;
        book[bof_len + 4 + 4] = 1;
        book[bof_len + bs_len + 4 + 4] = 2;
        let shown = grids(&book, &Options::default()).unwrap();
        assert!(shown.is_empty(), "hidden sheets are left out by default");
        let all = grids(
            &book,
            &Options {
                hidden: true,
                ..Options::default()
            },
        )
        .unwrap();
        let states: Vec<_> = all.iter().map(|g| g.state).collect();
        assert_eq!(
            states,
            [
                crate::xlsx::SheetState::Hidden,
                crate::xlsx::SheetState::VeryHidden
            ]
        );
    }

    #[test]
    fn a_sheet_listed_many_times_is_read_once() {
        let sheet: Vec<Vec<u8>> = (0..50).map(|i| num_cell(i, 0, f64::from(i))).collect();
        let listings = vec![0usize; 500];
        let doc = read(&multi(&[sheet], &listings), &Options::default()).unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.warnings.len(), 499);
    }

    #[test]
    fn scattered_cells_are_charged_for_their_padded_table() {
        // Cells at (i, 0) and (i, i): 2,000 rows by 2,000 columns when tabulated, from 4,000 cells.
        let sheet: Vec<Vec<u8>> = (0..2000u16)
            .flat_map(|i| [num_cell(i, 0, 1.0), num_cell(i, i % 256, 2.0)])
            .collect();
        // 200 columns used at most (256 columns exist): 2,000 x 256 slots. With a small limit it is refused.
        let mut o = Options::default();
        o.limits.max_cells = 10_000;
        let doc = read(&multi(std::slice::from_ref(&sheet), &[0]), &o).unwrap();
        assert!(doc.pages.is_empty(), "the padded table is over the limit");
        assert!(doc.warnings.iter().any(|w| w.contains("too sparse")));
        // Many such sheets share one budget.
        let mut o = Options::default();
        o.limits.max_cells = 700_000;
        let sheets: Vec<Vec<Vec<u8>>> = vec![sheet; 4];
        let doc = read(&multi(&sheets, &[0, 1, 2, 3]), &o).unwrap();
        assert!(doc.pages.len() < 4, "{} pages", doc.pages.len());
    }

    #[test]
    fn a_bad_sheet_offset_skips_only_that_sheet() {
        let good = vec![num_cell(0, 0, 7.0)];
        let mut w = multi(&[good], &[0, 0]);
        // Point the second listing past the end of the stream.
        let second = 20 + 13 + 4;
        w[second..second + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let doc = read(&w, &Options::default()).unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert!(doc
            .warnings
            .iter()
            .any(|w| w.contains("could not be found")));
    }

    #[test]
    fn rstring_default_hidden_rows_and_wide_columns() {
        let mut rs = vec![0u8, 0];
        rs.extend(2u16.to_le_bytes());
        rs.push(0);
        rs.extend(b"hi");
        rs.extend(0u16.to_le_bytes()); // no formatting runs
        let mut row = vec![0u8; 16];
        row[0] = 1; // row 1 has a ROW record and is shown
        let cells = vec![
            rec(DEFAULTROWHEIGHT, &[2, 0, 0, 0]), // rows are hidden unless a ROW record says otherwise
            rec(ROW, &row),
            cell(RSTRING, 1, 0, &rs),
            num_cell(0, 0, 1.0),   // row 0 has no ROW record: hidden
            num_cell(1, 300, 2.0), // column 300 does not exist in BIFF8
        ];
        let t = text(&multi(&[cells], &[0]));
        assert_eq!(t, "S\nhi");
    }
}
