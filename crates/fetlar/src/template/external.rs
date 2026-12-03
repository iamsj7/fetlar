//! What a template package refers to or carries beyond the document itself: an attached template, remote
//! pictures, embedded objects, ActiveX controls, fields that read other files (DDE, INCLUDETEXT ...), external
//! workbooks, connections, ribbon customizations, web add-ins, macros.
//!
//! Everything is found by parsing the package, never by matching text:
//!
//! - Zip entry names are checked (no `..`, absolute or drive-letter names, no names that differ only in case).
//! - `[Content_Types].xml` is parsed; macro, VBA data and ActiveX parts are refused whatever they are named.
//! - The main part is the one `_rels/.rels` names as `officeDocument`, and it must be `/word/document.xml` or
//!   `/xl/workbook.xml`.
//! - Every part whose name ends in `.rels` (any case) is parsed. Relationships are checked against an
//!   allowlist of types that are internal and safe in Word and Excel files (see [`allowed_type`]); the only
//!   external relationship allowed is a hyperlink to an `http`, `https` or `mailto` address. A few types are
//!   removed when external references are stripped (attached template, signatures, ribbon and add-in
//!   parts); anything else makes the fill fail.
//! - The relationships are followed from the package root. Parts nothing refers to are dropped from the
//!   output when external references are stripped (an unreferenced part is never read by Office, so only an
//!   attacker has a use for it).
//! - Word fields are read with a streaming XML parser: the instruction of each field is joined from all its
//!   `w:instrText` runs, entities are decoded, and a field of a dangerous kind is refused.
//!
//! The results are findings. A fill reports them as warnings; with
//! [`FillOptions::strip_external`](super::FillOptions) the removable ones are removed and the others make it
//! fail.

use super::{Action, Archive, Entry, TemplateKind, Warning, WarningKind};
use crate::error::{invalid, Result};
use quick_xml::XmlVersion;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

const V: XmlVersion = XmlVersion::Implicit1_0;

/// Part sizes above this are not read as XML for the checks below (a rels part or settings part that large
/// is not an Office file).
const MAX_SMALL_PART: usize = 32 * 1024 * 1024;
/// More findings than this are not listed one by one; the fill is refused instead.
const MAX_FINDINGS: usize = 2000;

pub(super) struct Finding {
    pub part: String,
    pub message: String,
    /// Removed by the overrides (`true`) or reason to refuse (`false`).
    pub removable: bool,
    /// The part this is about: when that part is dropped from the output the finding no longer matters.
    pub about: Option<String>,
}

#[derive(Default)]
pub(super) struct External {
    pub findings: Vec<Finding>,
    /// Parts to write instead of the template's own when external references are stripped.
    pub overrides: HashMap<String, Vec<u8>>,
    /// Parts left out of the output when external references are stripped (nothing refers to them).
    pub dropped: HashSet<String>,
    /// Parts the filler renders itself in which `w:dirty` is removed when external references are stripped.
    pub dirty: HashSet<String>,
    /// Parts that are positively not XML (picture magic numbers, or reached only by picture, font and printer
    /// relationships). Every other part is read as XML, and one that cannot be is a finding.
    pub binary: HashSet<String>,
    /// A reason to refuse the template however it is filled (a macro project).
    pub hard: Option<String>,
}

/// What a fill with `strip_external` does to the template's parts.
pub(super) struct StripPlan<'a> {
    pub over: &'a HashMap<String, Vec<u8>>,
    pub dropped: &'a HashSet<String>,
    pub dirty: &'a HashSet<String>,
}

impl External {
    pub fn plan(&self, strip: bool) -> StripPlan<'_> {
        static NO_OVER: std::sync::LazyLock<HashMap<String, Vec<u8>>> =
            std::sync::LazyLock::new(HashMap::new);
        static NO_SET: std::sync::LazyLock<HashSet<String>> =
            std::sync::LazyLock::new(HashSet::new);
        if strip {
            StripPlan {
                over: &self.overrides,
                dropped: &self.dropped,
                dirty: &self.dirty,
            }
        } else {
            StripPlan {
                over: &NO_OVER,
                dropped: &NO_SET,
                dirty: &NO_SET,
            }
        }
    }

    fn live(&self, f: &Finding) -> bool {
        !f.about.as_ref().is_some_and(|a| self.dropped.contains(a))
    }

    pub fn warnings(&self, strip: bool) -> Vec<Warning> {
        let mut v: Vec<Warning> = self
            .findings
            .iter()
            .map(|f| Warning {
                kind: WarningKind::External,
                part: f.part.clone(),
                message: match (strip, f.removable, self.live(f)) {
                    (true, _, false) => format!("{} (left out: nothing refers to it)", f.message),
                    (true, true, _) => format!("{} (removed)", f.message),
                    (true, false, _) => f.message.clone(),
                    (false, _, _) => format!(
                        "{} (kept; FillOptions::strip_external removes or refuses it)",
                        f.message
                    ),
                },
            })
            .collect();
        if strip && !self.dropped.is_empty() {
            let mut names: Vec<&String> = self.dropped.iter().collect();
            names.sort();
            let shown: Vec<&str> = names.iter().take(5).map(|s| s.as_str()).collect();
            v.push(Warning {
                kind: WarningKind::External,
                part: shown.first().copied().unwrap_or("").to_string(),
                message: format!(
                    "{} part(s) that no relationship refers to were left out of the output ({}{})",
                    names.len(),
                    shown.join(", "),
                    if names.len() > shown.len() {
                        ", ..."
                    } else {
                        ""
                    }
                ),
            });
        }
        v
    }

    /// The error for a fill that must not keep what the template refers to.
    pub fn refusal(&self) -> Option<String> {
        let bad: Vec<&Finding> = self
            .findings
            .iter()
            .filter(|f| !f.removable && self.live(f))
            .collect();
        if bad.is_empty() {
            return None;
        }
        let mut m = format!(
            "The template refers to something outside the file or carries something this fill does not keep, and external references are not allowed ({} found):",
            bad.len()
        );
        for f in bad.iter().take(20) {
            m.push_str(&format!("\n  - {} ({})", f.message, f.part));
        }
        Some(m)
    }

    fn add(&mut self, part: &str, message: String, removable: bool, about: Option<&str>) {
        let n = self.findings.len();
        if n < MAX_FINDINGS {
            self.findings.push(Finding {
                part: part.to_string(),
                message,
                removable,
                about: about.map(str::to_string),
            });
        } else if n == MAX_FINDINGS {
            // Never lose a refusal to the cap: this one is about no part, so it always counts.
            self.findings.push(Finding {
                part: String::new(),
                message: format!("more than {MAX_FINDINGS} problems in the package"),
                removable: false,
                about: None,
            });
        }
    }
}

fn clip(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(80).collect();
    if s.chars().count() > 80 {
        format!("{t}...")
    } else {
        t
    }
}

// ---------------------------------------------------------------------------------------------------------
// Names

/// Zip entry names that no Office file has: they could write outside the folder a file is unpacked to, or
/// make two readers see different parts.
pub(super) fn check_names(names: &[String]) -> Result<()> {
    let mut seen: HashSet<String> = HashSet::with_capacity(names.len());
    for n in names {
        let bad = n.is_empty()
            || n.contains('\\')
            || n.starts_with('/')
            || n.split('/').any(|c| c == "..")
            || n.as_bytes().get(1) == Some(&b':')
            || n.chars().any(char::is_control);
        if bad {
            return Err(invalid(format!(
                "The template has a part with an unsafe name (\"{}\"): names with .., a leading /, a backslash or a drive letter are refused",
                clip(n)
            )));
        }
        if !seen.insert(n.to_lowercase()) {
            return Err(invalid(format!(
                "The template has two parts with the same name (\"{}\"; part names are not case sensitive)",
                clip(n)
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// XML helpers

fn parse_opts<'a>() -> roxmltree::ParsingOptions<'a> {
    roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 5_000_000,
        ..Default::default()
    }
}

/// The text of an XML part and the length of its byte order mark. UTF-16 and invalid UTF-8 are errors.
pub(super) fn xml_text(bytes: &[u8]) -> std::result::Result<(usize, &str), String> {
    if bytes.len() > MAX_SMALL_PART {
        return Err("it is too large".into());
    }
    utf8_text(bytes)
}

/// Like [`xml_text`] without the size limit (for parts that are streamed, not parsed into a tree).
pub(super) fn utf8_text(bytes: &[u8]) -> std::result::Result<(usize, &str), String> {
    let bom = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let s = std::str::from_utf8(bytes.get(bom..).unwrap_or(&[]))
        .map_err(|_| "it is not UTF-8 text (UTF-16 parts are not supported)".to_string())?;
    if s.contains('\0') {
        return Err("it is not UTF-8 text (UTF-16 parts are not supported)".into());
    }
    Ok((bom, s))
}

/// Delete byte ranges (of the text after the BOM) from a part.
fn cut(bytes: &[u8], bom: usize, mut ranges: Vec<Range<usize>>) -> Vec<u8> {
    ranges.sort_by_key(|r| r.start);
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(bytes.get(..bom).unwrap_or(&[]));
    let mut at = bom;
    for r in ranges {
        let (s, e) = (r.start + bom, r.end + bom);
        if s < at {
            // Inside what was already cut.
            at = at.max(e);
            continue;
        }
        out.extend_from_slice(bytes.get(at..s).unwrap_or(&[]));
        at = e;
    }
    out.extend_from_slice(bytes.get(at..).unwrap_or(&[]));
    out
}

// ---------------------------------------------------------------------------------------------------------
// [Content_Types].xml

pub(super) struct ContentTypes {
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
}

impl ContentTypes {
    pub fn parse(bytes: &[u8]) -> Result<ContentTypes> {
        let (_, text) = xml_text(bytes)
            .map_err(|e| invalid(format!("[Content_Types].xml could not be read: {e}")))?;
        let doc = roxmltree::Document::parse_with_options(text, parse_opts())
            .map_err(|e| invalid(format!("[Content_Types].xml is not valid XML ({e})")))?;
        let mut c = ContentTypes {
            defaults: HashMap::new(),
            overrides: HashMap::new(),
        };
        for n in doc.descendants().filter(roxmltree::Node::is_element) {
            match n.tag_name().name() {
                "Default" => {
                    if let (Some(e), Some(t)) =
                        (n.attribute("Extension"), n.attribute("ContentType"))
                    {
                        c.defaults.insert(e.to_lowercase(), t.to_string());
                    }
                }
                "Override" => {
                    if let (Some(p), Some(t)) =
                        (n.attribute("PartName"), n.attribute("ContentType"))
                    {
                        c.overrides
                            .insert(p.trim_start_matches('/').to_lowercase(), t.to_string());
                    }
                }
                _ => {}
            }
        }
        Ok(c)
    }

    /// The content type of the part with this name (lower case, no leading slash).
    fn of(&self, lower: &str) -> Option<&str> {
        if let Some(t) = self.overrides.get(lower) {
            return Some(t);
        }
        let ext = lower.rsplit_once('.')?.1;
        self.defaults.get(ext).map(String::as_str)
    }

    /// Macros, VBA data and ActiveX parts: anywhere in the types (any extension, any case, entities decoded)
    /// or in the names of the parts.
    pub fn check_macros(&self, names: &[String]) -> Result<()> {
        let hit = |s: &str| {
            let l = s.to_ascii_lowercase();
            ["vbaproject", "vbadata", "activex", "macroenabled"]
                .into_iter()
                .find(|w| l.contains(w))
        };
        let from = self
            .defaults
            .iter()
            .flat_map(|(k, v)| [k.as_str(), v.as_str()])
            .chain(
                self.overrides
                    .iter()
                    .flat_map(|(k, v)| [k.as_str(), v.as_str()]),
            )
            .chain(names.iter().map(String::as_str));
        for s in from {
            match hit(s) {
                Some("activex") => {
                    return Err(invalid(
                        "Templates with ActiveX controls are not supported (remove the controls and save the template again)",
                    ))
                }
                Some(_) => {
                    return Err(invalid(
                        "Macro-enabled templates are not supported (save the template as .docx or .xlsx)",
                    ))
                }
                None => {}
            }
        }
        Ok(())
    }
}

/// The content types with a template type of the main part (a .dotx, .xltx) changed to the document's;
/// `None` when it is not a template.
pub(super) fn retarget_main(ct: &[u8], main: &str, wanted: &str) -> Option<Vec<u8>> {
    let (bom, text) = xml_text(ct).ok()?;
    let doc = roxmltree::Document::parse_with_options(text, parse_opts()).ok()?;
    let mut edits: Vec<Range<usize>> = Vec::new();
    for n in doc.descendants().filter(roxmltree::Node::is_element) {
        if n.tag_name().name() != "Override" {
            continue;
        }
        let Some(part) = n.attribute("PartName") else {
            continue;
        };
        if !part.eq_ignore_ascii_case(main) {
            continue;
        }
        if let Some(a) = n.attribute_node("ContentType") {
            if a.value().contains(".template.main+xml") {
                edits.push(a.range_value());
            }
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(ct.len());
    let mut at = 0usize;
    edits.sort_by_key(|r| r.start);
    for r in edits {
        out.extend_from_slice(ct.get(at..r.start + bom)?);
        out.extend_from_slice(wanted.as_bytes());
        at = r.end + bom;
    }
    out.extend_from_slice(ct.get(at..)?);
    Some(out)
}

// ---------------------------------------------------------------------------------------------------------
// Relationships

struct Rel {
    ty: String,
    target: String,
    mode: Mode,
    range: Range<usize>,
}

#[derive(PartialEq, Eq)]
enum Mode {
    Internal,
    External,
    Unknown,
}

fn parse_rels(text: &str) -> std::result::Result<Vec<Rel>, String> {
    let doc = roxmltree::Document::parse_with_options(text, parse_opts())
        .map_err(|e| format!("it is not valid XML ({e})"))?;
    let mut v = Vec::new();
    for n in doc.descendants().filter(roxmltree::Node::is_element) {
        if n.tag_name().name() != "Relationship" {
            continue;
        }
        let mode = match n.attribute("TargetMode") {
            None => Mode::Internal,
            Some(m) if m.eq_ignore_ascii_case("internal") => Mode::Internal,
            Some(m) if m.eq_ignore_ascii_case("external") => Mode::External,
            Some(_) => Mode::Unknown,
        };
        v.push(Rel {
            ty: n.attribute("Type").unwrap_or("").to_string(),
            target: n.attribute("Target").unwrap_or("").to_string(),
            mode,
            range: n.range(),
        });
        if v.len() > 200_000 {
            return Err("it has too many relationships".into());
        }
    }
    Ok(v)
}

/// What the main part must be, per kind.
fn main_name(kind: TemplateKind) -> &'static str {
    match kind {
        TemplateKind::Docx => "word/document.xml",
        TemplateKind::Xlsx => "xl/workbook.xml",
    }
}

/// The kind of file, from the `officeDocument` relationship of the package: exactly one, internal, naming
/// `/word/document.xml` or `/xl/workbook.xml` in the standard letter case.
pub(super) fn main_part(ar: &mut Archive, names: &[String]) -> Result<TemplateKind> {
    let not_office = || {
        invalid("Not a Word or Excel file (no officeDocument relationship to word/document.xml or xl/workbook.xml)")
    };
    let Some(root) = names.iter().find(|n| n.eq_ignore_ascii_case("_rels/.rels")) else {
        return Err(not_office());
    };
    let bytes = super::read_part(ar, root)?;
    let (_, text) =
        xml_text(&bytes).map_err(|e| invalid(format!("{root} could not be read: {e}")))?;
    let rels = parse_rels(text).map_err(|e| invalid(format!("{root} could not be read: {e}")))?;
    let main: Vec<&Rel> = rels
        .iter()
        .filter(|r| rel_name(&r.ty) == Some("officeDocument"))
        .collect();
    let [m] = main.as_slice() else {
        return Err(if main.is_empty() {
            not_office()
        } else {
            invalid("The template has more than one main document (several officeDocument relationships)")
        });
    };
    if m.mode != Mode::Internal {
        return Err(invalid(
            "The main document of the template is not inside the file",
        ));
    }
    let target = match resolve("", &m.target) {
        Ok(Some(t)) => t,
        _ => return Err(not_office()),
    };
    for kind in [TemplateKind::Docx, TemplateKind::Xlsx] {
        if target == main_name(kind) {
            if !names.iter().any(|n| n == main_name(kind)) {
                return Err(invalid(format!(
                    "The main document must be named {} exactly (the template has it with other letter case)",
                    main_name(kind)
                )));
            }
            return Ok(kind);
        }
    }
    Err(invalid(format!(
        "The main document of the template is {} (a Word file's must be /word/document.xml, an Excel file's /xl/workbook.xml)",
        clip(&m.target)
    )))
}

const OOXML: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const OPC: &str = "http://schemas.openxmlformats.org/package/2006/relationships/";
const MS: &str = "http://schemas.microsoft.com/office/";

/// The part of a relationship type after the well-known prefix (`image`, `metadata/core-properties`), or
/// `None` for a type outside Office's own namespaces.
fn rel_name(ty: &str) -> Option<&str> {
    if let Some(r) = ty.strip_prefix(OOXML) {
        return Some(r);
    }
    if let Some(r) = ty.strip_prefix(OPC) {
        return Some(r);
    }
    let rest = ty.strip_prefix(MS)?;
    let (_, name) = rest.split_once("/relationships/")?;
    Some(name)
}

/// Relationship types that are internal and safe in a Word or Excel file: they point at parts that hold text,
/// styles, data or pictures and nothing that runs, connects or loads.
///
/// Left out on purpose (refused): `oleObject`, `package` (embedded files), `control` and the ActiveX types,
/// `aFChunk` (altChunk: imports another document), `subDocument`, `externalLink` and `externalLinkPath`,
/// `connections`, `queryTable`, `volatileDependencies`, `macrosheet`, `dialogsheet`, `vbaProject` and
/// `vbaProjectSignature`, `mailMergeSource`, `frame`, web add-in parts, `customUI` and every type this list
/// does not know. A few are removed when external references are stripped: see [`removable`].
fn allowed_type(name: &str) -> bool {
    matches!(
        name,
        // Package level
        "officeDocument"
            | "metadata/core-properties"
            | "metadata/thumbnail"
            | "extended-properties"
            | "custom-properties"
            // Word
            | "styles"
            | "stylesWithEffects"
            | "numbering"
            | "settings"
            | "webSettings"
            | "fontTable"
            | "font"
            | "theme"
            | "themeOverride"
            | "footnotes"
            | "endnotes"
            | "comments"
            | "commentsExtended"
            | "commentsIds"
            | "commentsExtensible"
            | "people"
            | "header"
            | "footer"
            | "glossaryDocument"
            | "customXml"
            | "customXmlProps"
            // Pictures, drawings, charts, diagrams
            | "image"
            | "hdphoto"
            | "drawing"
            | "vmlDrawing"
            | "chart"
            | "chartsheet"
            | "chartUserShapes"
            | "chartStyle"
            | "chartColorStyle"
            | "diagramData"
            | "diagramLayout"
            | "diagramQuickStyle"
            | "diagramColors"
            | "diagramDrawing"
            | "printerSettings"
            // Excel
            | "worksheet"
            | "sharedStrings"
            | "calcChain"
            | "table"
            | "tableSingleCells"
            | "pivotTable"
            | "pivotCacheDefinition"
            | "pivotCacheRecords"
            | "sheetMetadata"
            | "threadedComment"
            | "person"
            | "ctrlProp"
            | "slicer"
            | "slicerCache"
            | "rdRichValue"
            | "rdRichValueStructure"
            | "rdRichValueTypes"
            | "rdArray"
            | "richStyles"
    )
}

/// Types that are removed (with the part they point to) when external references are stripped, from the
/// sources they normally hang off. From any other source they are refused.
fn removable(name: &str, source: &str, source_is_settings: bool) -> Option<&'static str> {
    let root = source.is_empty();
    match name {
        "attachedTemplate" if source_is_settings => Some("an attached template"),
        "digital-signature/origin" | "digital-signature/signature"
            if root || source.starts_with("_xmlsignatures/") =>
        {
            Some("a digital signature (void once the file is filled)")
        }
        "ui/extensibility" if root => Some("a ribbon customization (customUI)"),
        "webextensiontaskpanes" | "webextension"
            if root
                || source.starts_with("word/webextensions/")
                || source.starts_with("xl/webextensions/")
                || source.starts_with("webextensions/") =>
        {
            Some("a web add-in task pane")
        }
        _ => None,
    }
}

/// An `http`, `https` or `mailto` address.
fn safe_link(t: &str) -> bool {
    let t = t.trim();
    if t.chars().any(char::is_control) {
        return false;
    }
    let l = t.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The lower-cased name of the part an internal target leads to, from the folder of its source. `Ok(None)` for
/// a target with no part (an anchor in the same part).
fn resolve(source_dir: &str, target: &str) -> std::result::Result<Option<String>, String> {
    let t = target.split('#').next().unwrap_or("");
    if t.is_empty() {
        return Ok(None);
    }
    if t.contains('\\') || t.chars().any(char::is_control) {
        return Err("the target has a backslash or control character".into());
    }
    let t = percent_decode(t).ok_or("the target is not valid percent-encoded text")?;
    if t.split('/').next().is_some_and(|f| f.contains(':')) || t.starts_with("//") {
        return Err("the target of an internal relationship looks like an address".into());
    }
    let joined = if let Some(abs) = t.strip_prefix('/') {
        abs.to_string()
    } else if source_dir.is_empty() {
        t.clone()
    } else {
        format!("{source_dir}/{t}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for c in joined.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("the target leaves the package".into());
                }
            }
            c => parts.push(c),
        }
    }
    Ok(Some(parts.join("/").to_lowercase()))
}

/// The part (lower case, `""` for the package) a relationships part belongs to.
fn rels_source(lower: &str) -> Option<String> {
    let (dir, file) = lower.rsplit_once('/').unwrap_or(("", lower));
    let base = file.strip_suffix(".rels")?;
    let sdir = if dir == "_rels" {
        ""
    } else {
        dir.strip_suffix("/_rels")?
    };
    Some(if sdir.is_empty() {
        base.to_string()
    } else {
        format!("{sdir}/{base}")
    })
}

fn dir_of(lower: &str) -> &str {
    lower.rsplit_once('/').map_or("", |x| x.0)
}

// ---------------------------------------------------------------------------------------------------------
// The scan

fn is_image_name(lower: &str) -> bool {
    matches!(
        lower.rsplit_once('.').map(|x| x.1),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "emf"
                | "wmf"
                | "svg"
                | "webp"
                | "ico"
                | "jfif"
                | "wdp"
                | "hdp"
        )
    )
}

/// The first bytes of a picture, a nested package, an OLE file or a PDF: parts that are positively not XML.
fn binary_magic(h: &[u8]) -> bool {
    !looks_xml(h)
        && (h.starts_with(b"\x89PNG")
            || h.starts_with(&[0xFF, 0xD8, 0xFF])
            || h.starts_with(b"GIF8")
            || h.starts_with(b"II*\0")
            || h.starts_with(b"MM\0*")
            || h.starts_with(b"RIFF")
            || h.starts_with(b"PK\x03\x04")
            || h.starts_with(&[0xD0, 0xCF, 0x11, 0xE0])
            || h.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A])
            || h.starts_with(b"%PDF")
            || h.starts_with(b"BM")
            || (h.starts_with(&[1, 0, 0, 0]) && h.get(40..44) == Some(b" EMF".as_slice())))
}

/// A part that is UTF-8 (a byte order mark is allowed) and starts with `<` after white space is XML, whatever
/// else it contains. A start that is all white space is treated as XML too (it cannot be shown otherwise).
pub(super) fn looks_xml(head: &[u8]) -> bool {
    let h = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    match h.iter().find(|b| !b.is_ascii_whitespace()) {
        Some(b) => *b == b'<',
        None => !h.is_empty(),
    }
}

/// Relationship types whose targets are not XML.
fn binary_type(name: &str) -> bool {
    matches!(
        name,
        "image" | "hdphoto" | "font" | "printerSettings" | "metadata/thumbnail"
    )
}

/// Parts that only exist for something outside the file or something that runs.
fn risky_part(lower: &str) -> Option<&'static str> {
    const PREFIXES: [(&str, &str); 10] = [
        ("word/embeddings/", "an embedded object"),
        ("xl/embeddings/", "an embedded object"),
        ("word/activex/", "an ActiveX control"),
        ("xl/activex/", "an ActiveX control"),
        ("xl/externallinks/", "a link to an external workbook"),
        ("xl/querytables/", "an external data query"),
        ("customui/", "a ribbon customization"),
        ("word/webextensions/", "a web add-in"),
        ("xl/webextensions/", "a web add-in"),
        ("webextensions/", "a web add-in"),
    ];
    for (p, what) in PREFIXES {
        if lower.starts_with(p) {
            return Some(what);
        }
    }
    if lower == "xl/connections.xml" {
        return Some("an external data connection");
    }
    None
}

const BAD_TYPES: [(&str, &str); 7] = [
    ("oleobject", "an embedded object"),
    ("externallink", "a link to an external workbook"),
    ("connections", "an external data connection"),
    ("querytable", "an external data query"),
    ("customui", "a ribbon customization"),
    ("webextension", "a web add-in"),
    ("subdocument", "a subdocument"),
];

pub(super) fn scan(
    ar: &mut Archive,
    entries: &[Entry],
    kind: TemplateKind,
    cts: &ContentTypes,
) -> External {
    let mut ext = External::default();
    let lower: Vec<String> = entries.iter().map(|e| e.name.to_lowercase()).collect();
    let index: HashMap<&str, usize> = lower
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let copy = |i: usize| {
        entries
            .get(i)
            .is_some_and(|e| matches!(e.action, Action::Copy))
    };

    let mut heads: Vec<Vec<u8>> = vec![Vec::new(); entries.len()];
    // 1. What the parts are: names, content types, encodings, OLE files. Whether a part is XML is decided by
    // what it starts with, never by its name or extension.
    for (i, e) in entries.iter().enumerate() {
        let l = lower.get(i).map_or("", String::as_str);
        if e.name.ends_with('/') {
            continue;
        }
        let name = e.name.as_str();
        if let Some(what) = risky_part(l) {
            ext.add(name, format!("{what} ({name})"), false, Some(name));
        }
        if let Some(t) = cts.of(l) {
            let tl = t.to_ascii_lowercase();
            for (w, what) in BAD_TYPES {
                if tl.contains(w) {
                    ext.add(
                        name,
                        format!("{what} (content type {})", clip(t)),
                        false,
                        Some(name),
                    );
                    break;
                }
            }
        }
        let head = ar
            .by_index(i)
            .ok()
            .map(|f| {
                use std::io::Read;
                let mut h = Vec::with_capacity(4096);
                let _ = f.take(4096).read_to_end(&mut h);
                h
            })
            .unwrap_or_default();
        if head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) && !is_image_name(l) {
            ext.add(
                name,
                format!("{name} is an OLE compound file (an embedded object or a macro project)"),
                false,
                Some(name),
            );
        }
        if binary_magic(&head) {
            ext.binary.insert(e.name.clone());
        }
        if let Some(h) = heads.get_mut(i) {
            *h = head.clone();
        }
        if head.starts_with(&[0xFF, 0xFE])
            || head.starts_with(&[0xFE, 0xFF])
            || (head.first() == Some(&b'<') && head.get(1) == Some(&0))
            || (head.first() == Some(&0) && head.get(1) == Some(&b'<'))
        {
            ext.add(
                name,
                format!("{name} is UTF-16 text, which is not supported"),
                false,
                Some(name),
            );
        }
    }

    // 2. Relationships: classify, collect the graph.
    let mut edges: HashMap<String, Vec<(String, String)>> = HashMap::new();
    // The settings parts, as the relationships say (not by name).
    let mut settings_set: HashSet<String> = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        let l = lower.get(i).map_or("", String::as_str);
        if !l.ends_with(".rels") {
            continue;
        }
        let Ok(bytes) = super::read_part(ar, &e.name) else {
            continue;
        };
        let Ok((_, text)) = xml_text(&bytes) else {
            continue;
        };
        let Ok(rels) = parse_rels(text) else { continue };
        let sdir = rels_source(l).map_or(String::new(), |s| dir_of(&s).to_string());
        for r in rels.iter().filter(|r| rel_name(&r.ty) == Some("settings")) {
            if let Ok(Some(t)) = resolve(&sdir, &r.target) {
                settings_set.insert(t);
            }
        }
    }
    for (i, e) in entries.iter().enumerate() {
        let l = lower.get(i).map_or("", String::as_str);
        if !l.ends_with(".rels") {
            continue;
        }
        let name = e.name.as_str();
        let Ok(bytes) = super::read_part(ar, name) else {
            ext.add(name, format!("{name} could not be read"), false, Some(name));
            continue;
        };
        let (bom, text) = match xml_text(&bytes) {
            Ok(x) => x,
            Err(m) => {
                ext.add(
                    name,
                    format!("{name} could not be checked: {m}"),
                    false,
                    Some(name),
                );
                continue;
            }
        };
        let rels = match parse_rels(text) {
            Ok(r) => r,
            Err(m) => {
                ext.add(
                    name,
                    format!("{name} could not be checked: {m}"),
                    false,
                    Some(name),
                );
                continue;
            }
        };
        let source = rels_source(l);
        let src = source.clone().unwrap_or_default();
        let sdir = dir_of(&src).to_string();
        let mut cuts: Vec<Range<usize>> = Vec::new();
        for r in &rels {
            let tl = r.ty.to_ascii_lowercase();
            if tl.contains("vbaproject") || tl.contains("vbadata") || tl.contains("activex") {
                ext.hard.get_or_insert_with(|| {
                    "Macro-enabled templates are not supported (save the template as .docx or .xlsx)"
                        .to_string()
                });
            }
            let tname = rel_name(&r.ty);
            let short = tname.map_or_else(|| clip(&r.ty), str::to_string);
            let target = clip(&r.target);
            if r.mode == Mode::Unknown {
                ext.add(
                    name,
                    format!("a relationship of type {short} with an unknown TargetMode"),
                    false,
                    Some(name),
                );
                continue;
            }
            // Only a part with a place in the package (not a stray `.rels` file) has a source.
            if let Some(why) = source
                .as_ref()
                .and_then(|_| tname.and_then(|t| removable(t, &src, settings_set.contains(&src))))
            {
                let can = copy(i);
                if can {
                    cuts.push(r.range.clone());
                }
                ext.add(
                    name,
                    format!("{why} ({short} to {target})"),
                    can,
                    Some(name),
                );
                continue;
            }
            let external = r.mode == Mode::External;
            match tname {
                Some("hyperlink") => {
                    // The settings part has no use for a link: it is how an attached template hides.
                    if external && (!safe_link(&r.target) || settings_set.contains(&src)) {
                        ext.add(
                            name,
                            format!("a hyperlink to {target}, which is not an http, https or mailto address"),
                            false,
                            Some(name),
                        );
                    }
                }
                Some(t) if allowed_type(t) => {
                    if t == "settings"
                        && !matches!(
                            resolve(&sdir, &r.target),
                            Ok(Some(ref p)) if p == "word/settings.xml" || p == "word/glossary/settings.xml"
                        )
                    {
                        ext.add(
                            name,
                            format!("a settings relationship to {target}, which is not word/settings.xml"),
                            false,
                            Some(name),
                        );
                    }
                    if external {
                        ext.add(
                            name,
                            format!("a relationship of type {short} to {target} outside the file"),
                            false,
                            Some(name),
                        );
                    }
                }
                _ => {
                    ext.add(
                        name,
                        format!("a relationship of type {short} to {target}, which is not a type that is safe to keep"),
                        false,
                        Some(name),
                    );
                }
            }
            if external || tname.is_none() || source.is_none() {
                continue;
            }
            match resolve(&sdir, &r.target) {
                Ok(Some(t)) => edges
                    .entry(src.clone())
                    .or_default()
                    .push((tname.unwrap_or_default().to_string(), t)),
                Ok(None) => {}
                Err(m) => ext.add(
                    name,
                    format!("a relationship of type {short} to {target}: {m}"),
                    false,
                    Some(name),
                ),
            }
        }
        if !cuts.is_empty() {
            ext.overrides
                .insert(name.to_string(), cut(&bytes, bom, cuts));
        }
    }

    // 3. Reachability from the package root; what nothing refers to is dropped when stripping.
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    seen.insert(String::new());
    queue.push_back(String::new());
    while let Some(s) = queue.pop_front() {
        for (_, t) in edges.get(&s).map(Vec::as_slice).unwrap_or(&[]) {
            if seen.insert(t.clone()) {
                queue.push_back(t.clone());
            }
        }
    }
    // Parts only picture, font and printer relationships lead to are binary data.
    let (mut bin_edge, mut xml_edge): (HashSet<&str>, HashSet<&str>) =
        (HashSet::new(), HashSet::new());
    for list in edges.values() {
        for (ty, t) in list {
            if binary_type(ty) {
                bin_edge.insert(t.as_str());
            } else {
                xml_edge.insert(t.as_str());
            }
        }
    }
    for t in bin_edge.difference(&xml_edge) {
        if let Some(&k) = index.get(*t) {
            if let Some(e) = entries.get(k) {
                let xml = heads.get(k).is_some_and(|h| looks_xml(h));
                if !xml {
                    ext.binary.insert(e.name.clone());
                }
            }
        }
    }
    // A removed relationship leads nowhere: its target is not followed.
    for (i, e) in entries.iter().enumerate() {
        let l = lower.get(i).map_or("", String::as_str);
        if l == "[content_types].xml" || e.name.ends_with('/') || !copy(i) {
            continue;
        }
        let reachable = match rels_source(l) {
            Some(src) if l.ends_with(".rels") => seen.contains(&src),
            _ => seen.contains(l),
        };
        if !reachable {
            ext.dropped.insert(e.name.clone());
        }
    }

    // 4. Word: settings and fields, in every part that is XML whatever it is called.
    if kind == TemplateKind::Docx {
        for (i, e) in entries.iter().enumerate() {
            if e.name.ends_with('/') || ext.binary.contains(&e.name) {
                continue;
            }
            let name = e.name.as_str();
            let Ok(bytes) = super::read_part(ar, name) else {
                ext.add(name, format!("{name} could not be read"), false, Some(name));
                continue;
            };
            let verdict = utf8_text(&bytes).and_then(|(_, t)| {
                let t = t.trim_start();
                if t.is_empty() || t.starts_with('<') {
                    Ok(())
                } else {
                    Err("it is not XML".to_string())
                }
            });
            if let Err(m) = verdict {
                ext.add(
                    name,
                    format!("{name} could not be checked: {m}"),
                    false,
                    Some(name),
                );
                continue;
            }
            check_settings(ar, entries, i, copy(i), &mut ext);
            check_fields(ar, e, copy(i), &mut ext);
        }
    }
    ext
}

/// The part as it will be written: with the cuts earlier checks made, else as the template has it.
fn current(ar: &mut Archive, ext: &External, name: &str) -> Option<Vec<u8>> {
    match ext.overrides.get(name) {
        Some(b) => Some(b.clone()),
        None => super::read_part(ar, name).ok(),
    }
}

fn has(bytes: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && bytes.windows(needle.len()).any(|w| w == needle)
}

/// A settings part (found by what it holds): the attached template, auto-updating fields, a mail merge data source.
fn check_settings(
    ar: &mut Archive,
    entries: &[Entry],
    i: usize,
    copyable: bool,
    ext: &mut External,
) {
    let Some(e) = entries.get(i) else { return };
    let Some(bytes) = current(ar, ext, &e.name) else {
        return;
    };
    if !has(&bytes, b"attachedTemplate")
        && !has(&bytes, b"updateFields")
        && !has(&bytes, b"mailMerge")
    {
        return;
    }
    let name = e.name.as_str();
    let (bom, text) = match xml_text(&bytes) {
        Ok(x) => x,
        Err(m) => {
            ext.add(
                name,
                format!("{name} could not be checked: {m}"),
                false,
                Some(name),
            );
            return;
        }
    };
    let doc = match roxmltree::Document::parse_with_options(text, parse_opts()) {
        Ok(d) => d,
        Err(err) => {
            ext.add(
                name,
                format!("{name} could not be checked: it is not valid XML ({err})"),
                false,
                Some(name),
            );
            return;
        }
    };
    let mut cuts: Vec<Range<usize>> = Vec::new();
    for n in doc.descendants().filter(roxmltree::Node::is_element) {
        match n.tag_name().name() {
            "attachedTemplate" => {
                cuts.push(n.range());
                ext.add(
                    name,
                    "an attached template (the attachedTemplate setting)".to_string(),
                    copyable,
                    Some(name),
                );
            }
            "updateFields" => {
                cuts.push(n.range());
                ext.add(
                    name,
                    "the updateFields setting makes Word refresh all fields when the file opens"
                        .to_string(),
                    copyable,
                    Some(name),
                );
            }
            "connectString" | "dataSource"
                if n.ancestors().any(|a| a.tag_name().name() == "mailMerge") =>
            {
                ext.add(
                    name,
                    "a mail merge data source".to_string(),
                    false,
                    Some(name),
                );
            }
            _ => {}
        }
    }
    if copyable && !cuts.is_empty() {
        ext.overrides
            .insert(name.to_string(), cut(&bytes, bom, cuts));
    }
}

/// Fields that read other files or run things. Kinds are compared after the instruction is joined, decoded
/// and stripped of whitespace, quotes and backslashes, so how Word (or an attacker) splits and spells it does
/// not matter. (`ADDIN` holds data for add-ins such as reference managers and is not on the list.)
const DANGEROUS_FIELDS: [&str; 9] = [
    "DDEAUTO",
    "DDE",
    "INCLUDETEXT",
    "INCLUDEPICTURE",
    "INCLUDE",
    "LINK",
    "IMPORT",
    "DATABASE",
    "MACROBUTTON",
];

fn field_problem(instr: &str) -> Option<&'static str> {
    let compact: String = instr
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_control()
                && !matches!(
                    *c,
                    '"' | '\'' | '\\' | '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}'
                )
                && !is_format_char(*c)
        })
        .flat_map(char::to_uppercase)
        .collect();
    DANGEROUS_FIELDS
        .into_iter()
        .find(|f| compact.starts_with(f))
}

/// Zero-width and other invisible format characters (category Cf) that can sit inside a field name.
fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
    )
}

struct Field {
    /// Instruction text written directly in this field (not in fields nested in the instruction).
    own: String,
    in_instr: bool,
    /// A field began inside the instruction before its first word was complete: the kind is computed.
    computed: bool,
}

impl Field {
    fn first_word_done(&self) -> bool {
        self.own.trim_start().chars().any(char::is_whitespace)
    }
}

#[derive(Default)]
struct FieldScan {
    problems: Vec<String>,
    dirty: bool,
}

fn flag(scan: &mut FieldScan, instr: &str, computed: bool) {
    if computed {
        let m = "a field whose kind is decided by another field inside its instruction".to_string();
        if !scan.problems.contains(&m) {
            scan.problems.push(m);
        }
    }
    if let Some(f) = field_problem(instr) {
        let m = format!("a {f} field reads something outside the file or runs something");
        if !scan.problems.contains(&m) {
            scan.problems.push(m);
        }
    }
}

fn scan_fields(bytes: &[u8]) -> std::result::Result<FieldScan, String> {
    use quick_xml::events::Event;
    let mut out = FieldScan::default();
    let mut r = quick_xml::Reader::from_reader(bytes);
    let mut stack: Vec<Field> = Vec::new();
    let mut orphan = String::new();
    let mut in_text = 0u32;
    let mut any = false;
    loop {
        let ev = r.read_event().map_err(|e| e.to_string())?;
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                any = true;
                let empty = matches!(ev, Event::Empty(_));
                let local = e.local_name();
                match local.as_ref() {
                    "fldChar" => {
                        let mut ty = String::new();
                        for a in e.attributes() {
                            let a = a.map_err(|e| e.to_string())?;
                            match a.key.local_name().as_ref() {
                                "fldCharType" => {
                                    ty = a
                                        .normalized_value(V)
                                        .map_err(|e| e.to_string())?
                                        .trim()
                                        .to_ascii_lowercase();
                                }
                                "dirty" => out.dirty = true,
                                _ => {}
                            }
                        }
                        match ty.as_str() {
                            "begin" => {
                                if !orphan.is_empty() {
                                    flag(&mut out, &orphan, false);
                                    orphan.clear();
                                }
                                if let Some(o) = stack.last_mut() {
                                    if o.in_instr && !o.first_word_done() {
                                        o.computed = true;
                                    }
                                }
                                stack.push(Field {
                                    own: String::new(),
                                    in_instr: true,
                                    computed: false,
                                });
                            }
                            "separate" => {
                                if let Some(f) = stack.last_mut() {
                                    if f.in_instr {
                                        f.in_instr = false;
                                        flag(&mut out, &f.own, f.computed);
                                    }
                                }
                            }
                            "end" => {
                                if let Some(f) = stack.pop() {
                                    if f.in_instr {
                                        flag(&mut out, &f.own, f.computed);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    "fldSimple" => {
                        for a in e.attributes() {
                            let a = a.map_err(|e| e.to_string())?;
                            match a.key.local_name().as_ref() {
                                "instr" => {
                                    let v = a.normalized_value(V).map_err(|e| e.to_string())?;
                                    flag(&mut out, &v, false);
                                }
                                "dirty" => out.dirty = true,
                                _ => {}
                            }
                        }
                    }
                    "instrText" | "delInstrText" if !empty => in_text += 1,
                    _ => {}
                }
            }
            Event::End(ref e) => {
                if matches!(e.local_name().as_ref(), "instrText" | "delInstrText") {
                    in_text = in_text.saturating_sub(1);
                }
            }
            Event::Text(ref t) if in_text > 0 => {
                let s = t.xml_content(V);
                push_instr(&mut stack, &mut orphan, &s);
            }
            Event::CData(ref t) if in_text > 0 => {
                let s = t.xml_content(V);
                push_instr(&mut stack, &mut orphan, &s);
            }
            Event::GeneralRef(ref g) if in_text > 0 => {
                let c = match g.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c,
                    None => match g.xml_content(V).as_ref() {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        other => return Err(format!("unknown entity &{other};")),
                    },
                };
                let mut b = [0u8; 4];
                push_instr(&mut stack, &mut orphan, c.encode_utf8(&mut b));
            }
            Event::DocType(_) => return Err("it has a DOCTYPE".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    if !any {
        return Err("it is not XML (no element)".into());
    }
    for f in &stack {
        if f.in_instr {
            flag(&mut out, &f.own, f.computed);
        }
    }
    if !orphan.is_empty() {
        flag(&mut out, &orphan, false);
    }
    Ok(out)
}

fn push_instr(stack: &mut [Field], orphan: &mut String, s: &str) {
    match stack.last_mut() {
        Some(f) if f.in_instr => f.own.push_str(s),
        _ => orphan.push_str(s),
    }
}

fn check_fields(ar: &mut Archive, e: &Entry, copyable: bool, ext: &mut External) {
    let Some(bytes) = current(ar, ext, &e.name) else {
        return;
    };
    if !has(&bytes, b"nstr") && !has(&bytes, b"dirty") {
        return;
    }
    let name = e.name.as_str();
    match scan_fields(&bytes) {
        Ok(s) => {
            for p in s.problems {
                ext.add(name, p, false, Some(name));
            }
            if s.dirty {
                let msg = "fields marked w:dirty (Word refreshes them when the file opens)";
                match (copyable, strip_dirty(&bytes)) {
                    (true, Some(out)) => {
                        ext.overrides.insert(name.to_string(), out);
                        ext.add(name, msg.to_string(), true, Some(name));
                    }
                    (false, Some(_)) => {
                        ext.dirty.insert(name.to_string());
                        ext.add(name, msg.to_string(), true, Some(name));
                    }
                    (_, None) => ext.add(
                        name,
                        format!("{msg}; they could not be cleaned"),
                        false,
                        Some(name),
                    ),
                }
            }
        }
        Err(m) => ext.add(
            name,
            format!("{name} could not be checked for fields: {m}"),
            false,
            Some(name),
        ),
    }
}

/// The part without its `w:dirty` attributes on fields.
pub(super) fn strip_dirty(src: &[u8]) -> Option<Vec<u8>> {
    use quick_xml::events::{attributes::Attribute, BytesStart, Event};
    let mut r = quick_xml::Reader::from_reader(src);
    let mut w = quick_xml::Writer::new(Vec::with_capacity(src.len()));
    loop {
        let ev = r.read_event().ok()?;
        match ev {
            Event::Eof => break,
            Event::Start(ref e) | Event::Empty(ref e)
                if matches!(e.local_name().as_ref(), "fldChar" | "fldSimple") =>
            {
                let mut n = BytesStart::new(e.name().as_ref().to_string());
                for a in e.attributes() {
                    let a = a.ok()?;
                    if a.key.local_name().as_ref() == "dirty" {
                        continue;
                    }
                    // The raw value may hold `"` when it was written between single quotes.
                    let value = a.value.replace('"', "&quot;");
                    n.push_attribute(Attribute {
                        key: a.key,
                        value: value.into(),
                    });
                }
                let out = if matches!(ev, Event::Empty(_)) {
                    Event::Empty(n)
                } else {
                    Event::Start(n)
                };
                w.write_event(out).ok()?;
            }
            other => w.write_event(other).ok()?,
        }
    }
    Some(w.into_inner())
}

impl External {
    /// Called when the template's parts are final: the content types of dropped parts go too.
    pub fn finish(&mut self, ar: &mut Archive, entries: &[Entry]) {
        if self.dropped.is_empty() {
            return;
        }
        let Some(e) = entries.iter().find(|e| e.name == "[Content_Types].xml") else {
            return;
        };
        let bytes = match &e.action {
            Action::Bytes(b) => b.clone(),
            _ => match super::read_part(ar, &e.name) {
                Ok(b) => b,
                Err(_) => return,
            },
        };
        let Ok((bom, text)) = xml_text(&bytes) else {
            return;
        };
        let Ok(doc) = roxmltree::Document::parse_with_options(text, parse_opts()) else {
            return;
        };
        let gone: HashSet<String> = self.dropped.iter().map(|n| n.to_lowercase()).collect();
        let mut cuts = Vec::new();
        for n in doc.descendants().filter(roxmltree::Node::is_element) {
            if n.tag_name().name() == "Override"
                && n.attribute("PartName")
                    .is_some_and(|p| gone.contains(&p.trim_start_matches('/').to_lowercase()))
            {
                cuts.push(n.range());
            }
        }
        if !cuts.is_empty() {
            let out = cut(&bytes, bom, cuts);
            self.overrides.insert(e.name.clone(), out);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn field_kinds_survive_splitting_and_spelling() {
        for (i, hit) in [
            (" INCLUDEPICTURE \"x\" ", true),
            (" \"INCLUDETEXT\" x", true),
            (" DDEAUTO c:\\\\x", true),
            (" d\u{200B}de x", true),
            ("\u{00A0}link x", true),
            (" PAGE ", false),
            (" TOC \\o \"1-3\" ", false),
            (" PRINTDATE ", false),
            (" ADDIN ZOTERO_ITEM CSL_CITATION {}", false),
            (" IF 1 = 1 \"a\" \"b\" ", false),
        ] {
            assert_eq!(field_problem(i).is_some(), hit, "{i:?}");
        }
    }

    #[test]
    fn fields_are_joined_decoded_and_nested() {
        let w = |inner: &str| format!("<w:p xmlns:w=\"w\">{inner}</w:p>");
        let f = |parts: &[&str]| {
            let runs: String = parts
                .iter()
                .map(|p| {
                    format!("<w:r><w:instrText xml:space=\"preserve\">{p}</w:instrText></w:r>")
                })
                .collect();
            w(&format!(
                "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>{runs}<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>x</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>"
            ))
        };
        let n = |x: String| scan_fields(x.as_bytes()).unwrap().problems.len();
        assert_eq!(n(f(&[" PAGE "])), 0);
        assert_eq!(n(f(&[" DDE", "AUTO x"])), 1);
        assert_eq!(n(f(&[" &#73;NCLUDETEXT x"])), 1);
        assert_eq!(n(f(&[" &quot;INCLUDETEXT&quot; x"])), 1);
        assert_eq!(
            n(w(
                "<w:fldSimple w:instr=' INCLUDEPICTURE \"x\" '><w:r/></w:fldSimple>"
            )),
            1
        );
        let nested = w("<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>QUOTE \"INCLUDETEXT\"</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r><w:r><w:instrText> x</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
        assert!(n(nested) >= 1);
    }

    #[test]
    fn dirty_is_removed() {
        let src = "<w:p xmlns:w=\"w\"><w:fldSimple w:instr=\"PAGE\" w:dirty='true'><w:r/></w:fldSimple><w:r><w:fldChar w:fldCharType=\"begin\" w:dirty=\"1\"/></w:r></w:p>";
        let out = String::from_utf8(strip_dirty(src.as_bytes()).unwrap()).unwrap();
        assert!(!out.contains("dirty"), "{out}");
        assert!(out.contains("w:instr=\"PAGE\""), "{out}");
    }

    #[test]
    fn names_are_checked() {
        let ok = vec!["a/b.xml".to_string(), "[Content_Types].xml".to_string()];
        assert!(check_names(&ok).is_ok());
        for bad in ["../x", "/x", "a\\b", "C:x", "a/../b"] {
            assert!(check_names(&[bad.to_string()]).is_err(), "{bad}");
        }
        assert!(check_names(&["a/B.xml".to_string(), "A/b.xml".to_string()]).is_err());
    }

    #[test]
    fn targets_resolve() {
        assert_eq!(
            resolve("word", "media/a%20b.png").unwrap().unwrap(),
            "word/media/a b.png"
        );
        assert_eq!(
            resolve("word", "../docProps/core.xml").unwrap().unwrap(),
            "docprops/core.xml"
        );
        assert_eq!(resolve("word", "/xl/a.xml").unwrap().unwrap(), "xl/a.xml");
        assert!(resolve("", "../x").is_err());
        assert!(resolve("word", "http://x/y").is_err());
        assert!(resolve("word", "a\\b").is_err());
        assert_eq!(resolve("word", "#top").unwrap(), None);
    }
}
