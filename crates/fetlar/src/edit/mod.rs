//! Editing Word, Excel and PowerPoint files in place.
//!
//! Change one thing in a real document (a date in a contract, a figure in a budget, a word on a slide)
//! without touching anything else. The XML parts are patched where the edit is; every other part of the zip
//! is copied byte for byte, and inside a touched part only the touched paragraph, row or cell changes.
//!
//! - **Word:** replace text (formatting kept), insert or delete a paragraph, insert a table row, add a
//!   comment, accept or reject all tracked changes. Edits are **tracked changes** unless
//!   [`EditOptions::track`] is false.
//! - **Excel:** set a cell's value or formula; its style and number format stay.
//! - **PowerPoint:** replace text in slides and speaker notes. The format has no tracked changes.
//!
//! A batch is atomic: every edit is checked against the file, and if one fails nothing is returned.
//!
//! ```no_run
//! use fetlar::edit::{edit, Edit, EditOptions};
//! let bytes = std::fs::read("contract.docx").unwrap();
//! let edits = [Edit::Replace {
//!     find: "30 days".into(), with: "45 days".into(), expect: Some(1), slide: None, notes: false,
//! }];
//! let (out, report) = edit(&bytes, None, &edits, &EditOptions::default()).unwrap();
//! std::fs::write("contract-edited.docx", out).unwrap();
//! println!("{} edits applied", report.applied.len());
//! ```

mod docx;
mod pptx;
mod runs;
mod script;
mod xlsx;
mod xmlx;

use crate::error::{invalid, too_large, Result};
use crate::pkg::Package;
use crate::{InputFormat, Limits};
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Write};
use std::time::Instant;

pub use script::{from_values, parse_script};

/// The most edits in one call.
pub const MAX_EDITS: usize = 10_000;

/// One change to a file.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Edit {
    /// Replace every match of `find` (exact, case-sensitive, within one paragraph) with `with`. `expect`
    /// fails the edit unless there are exactly that many matches. `slide` limits it to one PowerPoint slide
    /// (from 1), `notes` to speaker notes.
    Replace {
        find: String,
        with: String,
        expect: Option<usize>,
        slide: Option<usize>,
        notes: bool,
    },
    /// Excel: set a cell, `"Sheet!B3"` or `"B3"` (the first sheet).
    Set { cell: String, value: CellValue },
    /// Word: a new paragraph after the one paragraph that contains `find`.
    InsertParagraphAfter { find: String, text: String },
    /// Word: delete the one paragraph that contains `find`.
    DeleteParagraph { find: String },
    /// Word: a new table row after the one row that contains `find`, one text per cell.
    InsertRowAfter { find: String, cells: Vec<String> },
    /// Word: a comment on the first match of `find`.
    Comment { find: String, text: String },
    /// Word: accept every tracked change.
    AcceptChanges,
    /// Word: reject every tracked change.
    RejectChanges,
}

/// What a cell is set to.
#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Number(f64),
    Text(String),
    Bool(bool),
    /// A formula without the leading `=`.
    Formula(String),
}

/// How an edit behaves.
#[derive(Clone, Debug)]
pub struct EditOptions {
    /// Word: make text edits tracked changes (default true).
    pub track: bool,
    /// Author of tracked changes and comments (default "Fetlar").
    pub author: String,
    /// Date of tracked changes and comments, UTC ISO 8601; `None` is now.
    pub date: Option<String>,
    /// Edit a digitally signed file anyway (the signature stops being valid).
    pub force: bool,
    pub limits: Limits,
    /// Give up with a timeout error after this instant.
    pub deadline: Option<Instant>,
}

impl Default for EditOptions {
    fn default() -> Self {
        EditOptions {
            track: true,
            author: "Fetlar".into(),
            date: None,
            force: false,
            limits: Limits::default(),
            deadline: None,
        }
    }
}

/// What one edit did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The edit's place in the list, from 1.
    pub edit: usize,
    /// Where: `paragraph 12`, `Budget!C14`, `slide 4`.
    pub location: String,
    /// How many places it changed (matches replaced, cells set).
    pub count: usize,
}

/// What a batch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditReport {
    pub applied: Vec<Applied>,
    /// Text edits are tracked changes.
    pub tracked: bool,
    /// Things to know about the result.
    pub notes: Vec<String>,
}

/// The names in an Excel workbook that a formula can refer to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkbookNames {
    pub sheets: Vec<String>,
    pub defined_names: Vec<String>,
    pub tables: Vec<String>,
}

/// The sheet, defined and table names of an Excel workbook, for checking the formulas of `Set` edits.
pub fn workbook_names(bytes: &[u8]) -> Result<WorkbookNames> {
    let pkg = Package::open(bytes.to_vec(), Limits::default(), None)?;
    if detect(&pkg)? != Kind::Xlsx {
        return Err(invalid("Not an Excel file"));
    }
    xlsx::names(&pkg)
}

/// The kind of Office file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Docx,
    Xlsx,
    Pptx,
}

impl Edit {
    fn name(&self) -> &'static str {
        match self {
            Edit::Replace { .. } => "replace",
            Edit::Set { .. } => "set",
            Edit::InsertParagraphAfter { .. } => "insert_paragraph_after",
            Edit::DeleteParagraph { .. } => "delete_paragraph",
            Edit::InsertRowAfter { .. } => "insert_row_after",
            Edit::Comment { .. } => "comment",
            Edit::AcceptChanges => "accept_changes",
            Edit::RejectChanges => "reject_changes",
        }
    }

    fn fits(&self, kind: Kind) -> bool {
        match (self, kind) {
            (Edit::Set { .. }, Kind::Xlsx) => true,
            (Edit::Replace { .. }, Kind::Docx | Kind::Pptx) => true,
            (Edit::Set { .. } | Edit::Replace { .. }, _) => false,
            (_, Kind::Docx) => true,
            _ => false,
        }
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Docx => "Word",
        Kind::Xlsx => "Excel",
        Kind::Pptx => "PowerPoint",
    }
}

/// The state of a batch: the file, the parts changed so far, and the numbers handed out.
pub(crate) struct Ctx<'a> {
    pub pkg: Package,
    pub opts: &'a EditOptions,
    /// Changed and new parts by lower-case name: (name, bytes).
    store: BTreeMap<String, (String, Vec<u8>)>,
    boms: HashSet<String>,
    /// The last id given to a tracked change or comment.
    pub last_id: u32,
    pub date: String,
    pub applied: Vec<Applied>,
    pub notes: Vec<String>,
    /// Word: the styles that hide their text.
    pub hidden_styles: HashSet<String>,
    /// Bytes of the changed parts in `store`.
    held: u64,
}

impl Ctx<'_> {
    pub fn fresh_id(&mut self) -> u32 {
        self.last_id = self.last_id.saturating_add(1);
        self.last_id
    }

    pub fn tick(&self) -> Result<()> {
        self.pkg.check_time()
    }

    pub fn has(&self, name: &str) -> bool {
        self.store.contains_key(&name.to_ascii_lowercase()) || self.pkg.has(name)
    }

    /// The part as text (UTF-8), with the changes so far.
    pub fn text(&mut self, name: &str) -> Result<String> {
        let key = name.to_ascii_lowercase();
        let bytes = match self.store.get(&key) {
            Some((_, b)) => b.clone(),
            None => self.pkg.read(name)?,
        };
        let bytes = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            Some(rest) => {
                self.boms.insert(key);
                rest.to_vec()
            }
            None => bytes,
        };
        let s = String::from_utf8(bytes).map_err(|_| {
            invalid(format!(
                "{name} is not UTF-8 text; this file cannot be edited in place"
            ))
        })?;
        if s.contains("http://purl.oclc.org/ooxml/") {
            return Err(invalid(
                "Strict Open XML files cannot be edited in place; save a copy as an ordinary .docx, .xlsx or .pptx first",
            ));
        }
        Ok(s)
    }

    /// Replace (or add) a part. The changed parts of the whole call, held until the file is written, stay
    /// within `Limits::max_uncompressed_mb` together (not each on its own).
    pub fn put(&mut self, name: &str, text: String) -> Result<()> {
        let key = name.to_ascii_lowercase();
        let max = self
            .opts
            .limits
            .max_uncompressed_mb
            .saturating_mul(1024 * 1024);
        let before = self.store.get(&key).map_or(0, |(_, b)| b.len() as u64);
        let after = self
            .held
            .saturating_sub(before)
            .saturating_add(text.len() as u64 + 3);
        if after > max {
            return Err(too_large(format!(
                "The edited parts are larger than the {} MB limit together (at {name})",
                self.opts.limits.max_uncompressed_mb
            )));
        }
        let mut bytes = Vec::with_capacity(text.len() + 3);
        if self.boms.contains(&key) {
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        bytes.extend_from_slice(text.as_bytes());
        self.held = self
            .held
            .saturating_sub(before)
            .saturating_add(bytes.len() as u64);
        self.store.insert(key, (name.to_string(), bytes));
        Ok(())
    }

    /// A part parsed for editing. A part with elements nested deeper than [`max_depth`] is refused: the
    /// editor walks paragraphs, containers and tracked changes recursively, and a hostile file can nest them
    /// millions deep.
    pub fn parse<'t>(&self, name: &str, text: &'t str) -> Result<roxmltree::Document<'t>> {
        let doc = crate::pkg::parse_xml(text)?;
        let max = max_depth(&self.opts.limits);
        // Ids are given in document order, a parent's before its children's.
        let mut depth: Vec<u32> = Vec::new();
        for (k, n) in doc.descendants().enumerate() {
            if k % 65_536 == 0 {
                self.tick()?;
            }
            let d = n
                .parent()
                .and_then(|p| depth.get(p.id().get_usize()).copied())
                .map_or(0, |d| d + u32::from(n.is_element()));
            let at = n.id().get_usize();
            if depth.len() <= at {
                depth.resize(at + 1, 0);
            }
            if let Some(slot) = depth.get_mut(at) {
                *slot = d;
            }
            if d as usize > max {
                return Err(invalid(format!(
                    "{name} has elements nested more than {max} deep, too deeply to edit in place"
                )));
            }
        }
        Ok(doc)
    }

    /// The largest `id="N"` in the parts (after the changes so far).
    pub fn max_id(&mut self, parts: &[String]) -> Result<u32> {
        let mut m = 0;
        for p in parts {
            if self.has(p) {
                let t = self.text(p)?;
                m = m.max(crate::template::docx::max_numeric_id(t.as_bytes()));
            }
        }
        Ok(m)
    }
}

/// How deep the elements of a part may nest to be edited: as deep as the reader follows them (inline content
/// to 256 levels, block content to four elements per level of `Limits::max_nesting`).
pub(crate) fn max_depth(limits: &Limits) -> usize {
    limits
        .max_nesting
        .saturating_mul(4)
        .max(crate::docx::MAX_INLINE_DEPTH)
}

/// Apply `edits` to an Office file and return the new file and what was done.
///
/// `format` is for text formats, which cannot be edited (pass `None`: Office files are told by their
/// contents). Every edit must fit the file (Word: replace, paragraphs, rows, comments, accept and reject;
/// Excel: set; PowerPoint: replace) and find its target, or nothing is returned.
pub fn edit(
    bytes: &[u8],
    format: Option<InputFormat>,
    edits: &[Edit],
    opts: &EditOptions,
) -> Result<(Vec<u8>, EditReport)> {
    if format.is_some() {
        return Err(invalid(
            "Only Word, Excel and PowerPoint files can be edited in place (not CSV, TSV, HTML or text)",
        ));
    }
    if edits.is_empty() {
        return Err(invalid(
            "There is nothing to edit: the list of edits is empty",
        ));
    }
    if edits.len() > MAX_EDITS {
        return Err(too_large(format!(
            "An edit call holds at most {MAX_EDITS} edits; this one has {}",
            edits.len()
        )));
    }
    xmlx::check_attr_text(&opts.author, "The author")?;
    if let Some(d) = &opts.date {
        xmlx::check_attr_text(d, "The date")?;
    }
    let pkg = Package::open(bytes.to_vec(), opts.limits, opts.deadline)?;
    let kind = detect(&pkg)?;
    for (i, e) in edits.iter().enumerate() {
        if !e.fits(kind) {
            return Err(invalid(format!(
                "Edit {}: \"{}\" does not apply to a {} file{}",
                i + 1,
                e.name(),
                kind_name(kind),
                match (e, kind) {
                    (Edit::Replace { .. }, Kind::Xlsx) => " (use \"set\" to change a cell)",
                    (Edit::Set { .. }, _) => " (\"set\" changes a cell of an Excel workbook)",
                    _ => "",
                }
            )));
        }
    }
    check_signature(bytes, opts)?;
    let mut ctx = Ctx {
        pkg,
        opts,
        store: BTreeMap::new(),
        boms: HashSet::new(),
        last_id: 0,
        date: opts.date.clone().unwrap_or_else(xmlx::now_utc),
        applied: Vec::new(),
        notes: Vec::new(),
        hidden_styles: HashSet::new(),
        held: 0,
    };
    let tracked = match kind {
        Kind::Docx => {
            docx::apply(&mut ctx, edits)?;
            opts.track
        }
        Kind::Xlsx => {
            xlsx::apply(&mut ctx, edits)?;
            false
        }
        Kind::Pptx => {
            pptx::apply(&mut ctx, edits)?;
            ctx.notes
                .push("PowerPoint has no tracked changes: the text was replaced directly.".into());
            false
        }
    };
    let out = write_package(bytes, &ctx)?;
    Ok((
        out,
        EditReport {
            applied: ctx.applied,
            tracked,
            notes: ctx.notes,
        },
    ))
}

/// Word, Excel or PowerPoint, from the first element of the main part.
fn detect(pkg: &Package) -> Result<Kind> {
    let main = pkg
        .rel_of_type("", "officeDocument")?
        .ok_or_else(|| invalid("Not an Office document (no main part)"))?;
    let head = pkg.read(&main)?;
    let head =
        String::from_utf8_lossy(head.get(..head.len().min(4096)).unwrap_or(&[])).into_owned();
    let mut rest = head.as_str();
    while let Some(i) = rest.find('<') {
        rest = rest.get(i + 1..).unwrap_or("");
        if rest.starts_with('?') || rest.starts_with('!') {
            continue;
        }
        let name: String = rest
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/')
            .collect();
        let local = name.rsplit(':').next().unwrap_or("");
        return match local {
            "document" => Ok(Kind::Docx),
            "workbook" => Ok(Kind::Xlsx),
            "presentation" => Ok(Kind::Pptx),
            _ => Err(invalid(
                "Only Word, Excel and PowerPoint files can be edited in place",
            )),
        };
    }
    Err(invalid("Not an Office document (the main part is empty)"))
}

/// The largest content types or relationships part [`has_macros`] reads; a larger one counts as macros.
const MACRO_CHECK_PART: u64 = 16 * 1024 * 1024;
/// The most bytes of such parts [`has_macros`] reads in all; past it the file counts as macros.
const MACRO_CHECK_TOTAL: u64 = 64 * 1024 * 1024;

/// Whether an Office file holds macros, whatever its name says: a VBA project part (`vbaProject.bin`,
/// `vbaData.xml`), a content type (`Default` or `Override` in `[Content_Types].xml`) for a VBA project or a
/// macro-enabled main part, or a relationship of the VBA project type. It fails closed: a package that is
/// not a zip, has no content types, or has a content types or relationships part that cannot be read,
/// decoded or parsed, or is too large to check, counts as holding macros.
pub fn has_macros(bytes: &[u8]) -> Result<bool> {
    use std::io::Read;
    let Ok(mut z) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return Ok(true);
    };
    let mut types: Option<String> = None;
    let mut rels: Vec<String> = Vec::new();
    for name in z.file_names() {
        let Ok(name) = name else {
            return Ok(true);
        };
        let low = name.to_ascii_lowercase();
        let file = low.rsplit(['/', '\\']).next().unwrap_or("");
        if file.starts_with("vbaproject") || file.starts_with("vbadata") {
            return Ok(true);
        }
        if low == "[content_types].xml" {
            if types.is_some() {
                return Ok(true);
            }
            types = Some(name.to_string());
        } else if low.ends_with(".rels") {
            rels.push(name.to_string());
        }
    }
    let Some(types) = types else {
        return Ok(true);
    };
    let mut budget = MACRO_CHECK_TOTAL;
    // The part as text, or None when it cannot be read, decoded or is too large.
    let mut read = |z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str| -> Option<String> {
        let f = z.by_name(name).ok()?;
        if f.size() > MACRO_CHECK_PART || f.size() > budget {
            return None;
        }
        let mut buf = Vec::new();
        f.take(MACRO_CHECK_PART + 1).read_to_end(&mut buf).ok()?;
        let len = buf.len() as u64;
        if len > MACRO_CHECK_PART || len > budget {
            return None;
        }
        budget -= len;
        let body = buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf);
        String::from_utf8(body.to_vec()).ok()
    };
    let Some(text) = read(&mut z, &types) else {
        return Ok(true);
    };
    let Ok(doc) = crate::pkg::parse_xml(&text) else {
        return Ok(true);
    };
    let macro_type = |t: &str| {
        let t = t.to_ascii_lowercase();
        t.contains("vbaproject") || t.contains("macroenabled")
    };
    if doc
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "Default" | "Override"))
        .any(|n| n.attribute("ContentType").is_some_and(macro_type))
    {
        return Ok(true);
    }
    for r in rels {
        let Some(text) = read(&mut z, &r) else {
            return Ok(true);
        };
        let Ok(doc) = crate::pkg::parse_xml(&text) else {
            return Ok(true);
        };
        if doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
            .any(|n| {
                n.attribute("Type")
                    .is_some_and(|t| t.to_ascii_lowercase().contains("vbaproject"))
            })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A signed file is refused unless `force`.
fn check_signature(bytes: &[u8], opts: &EditOptions) -> Result<()> {
    if opts.force {
        return Ok(());
    }
    let z = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
    let signed = z
        .file_names()
        .filter_map(|n| n.ok())
        .any(|n| n.to_ascii_lowercase().starts_with("_xmlsignatures/"));
    let rels_signed = z
        .file_names()
        .filter_map(|n| n.ok())
        .any(|n| n.eq_ignore_ascii_case("_rels/.rels"))
        && {
            let mut z = z.clone();
            z.by_name("_rels/.rels").is_ok_and(|f| {
                use std::io::Read;
                let mut s = String::new();
                f.take(1 << 20).read_to_string(&mut s).is_ok() && s.contains("digital-signature")
            })
        };
    if signed || rels_signed {
        return Err(invalid(
            "The file is digitally signed, and editing it would make the signature invalid. Edit it anyway with --force (the signature will no longer be valid).",
        ));
    }
    Ok(())
}

/// The new package: changed parts rewritten, new parts at the end, everything else copied as it is.
fn write_package(bytes: &[u8], ctx: &Ctx) -> Result<Vec<u8>> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
    let zerr = |e: zip::result::ZipError| invalid(format!("Could not write the file ({e})"));
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let fopts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut done: HashSet<String> = HashSet::new();
    for i in 0..z.len() {
        if i % 256 == 0 {
            ctx.tick()?;
        }
        let f = z.by_index_raw(i).map_err(zerr)?;
        let name = f.name().map(|c| c.into_owned()).map_err(zerr)?;
        let key = name.to_ascii_lowercase();
        match ctx.store.get(&key) {
            Some((_, body)) => {
                drop(f);
                out.start_file(name, fopts).map_err(zerr)?;
                out.write_all(body)
                    .map_err(|e| invalid(format!("Could not write the file ({e})")))?;
                done.insert(key);
            }
            None => out.raw_copy_file(f).map_err(zerr)?,
        }
    }
    for (key, (name, body)) in &ctx.store {
        if done.contains(key) {
            continue;
        }
        out.start_file(name.clone(), fopts).map_err(zerr)?;
        out.write_all(body)
            .map_err(|e| invalid(format!("Could not write the file ({e})")))?;
    }
    Ok(out.finish().map_err(zerr)?.into_inner())
}

/// `n` things in places: `paragraph 3`, `paragraphs 3, 7 and 9`.
pub(crate) fn places(kind: &str, nums: &[usize]) -> String {
    let mut v: Vec<usize> = nums.to_vec();
    v.dedup();
    match v.as_slice() {
        [] => String::new(),
        [one] => format!("{kind} {one}"),
        many => {
            let shown: Vec<String> = many.iter().take(5).map(usize::to_string).collect();
            let more = many.len().saturating_sub(5);
            if more > 0 {
                format!("{kind}s {} and {more} more", shown.join(", "))
            } else if let Some((last, head)) = shown.split_last() {
                format!("{kind}s {} and {last}", head.join(", "))
            } else {
                String::new()
            }
        }
    }
}
