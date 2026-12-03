//! Embedded fonts (Word's obfuscated `.odttf` parts) and the check for fonts a document names that this machine
//! does not have.
//!
//! Embedding follows ECMA-376 Part 1, 17.8.1 (obfuscated fonts): each font becomes `word/fonts/fontN.odttf`, a
//! copy of the TrueType file whose first 32 bytes are XORed with a 16-byte key made from a GUID, the GUID being
//! stored as `w:fontKey` on the `w:embedRegular` (and Bold, Italic, BoldItalic) element of `word/fontTable.xml`.
//!
//! The key is the GUID's 32 hex digits, written in the order of the GUID string
//! (`{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}` without braces and dashes: `AAAAAAAABBBBCCCCDDDDEEEEEEEEEEEE`),
//! read as 16 bytes and then reversed: `key[0]` is the last two hex digits of the string, `key[15]` the first
//! two. Byte `i` of the first 32 bytes of the font is XORed with `key[i % 16]`. (LibreOffice's reader picks the
//! same bytes: string offsets 35, 33, ..., 1 of the braced GUID.) The operation is its own inverse.

use crate::error::{invalid, Result};
use rustc_hash::FxHashSet;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Largest single font file accepted.
pub const MAX_FONT_BYTES: usize = 20 * 1024 * 1024;
/// Largest total of embedded font files.
pub const MAX_FONTS_TOTAL_BYTES: usize = 64 * 1024 * 1024;
/// Most fonts in one document.
pub const MAX_FONTS: usize = 32;

/// Which slot of a family a font fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontSlot {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl FontSlot {
    fn tag(self) -> &'static str {
        match self {
            FontSlot::Regular => "embedRegular",
            FontSlot::Bold => "embedBold",
            FontSlot::Italic => "embedItalic",
            FontSlot::BoldItalic => "embedBoldItalic",
        }
    }
    fn order(self) -> u8 {
        match self {
            FontSlot::Regular => 0,
            FontSlot::Bold => 1,
            FontSlot::Italic => 2,
            FontSlot::BoldItalic => 3,
        }
    }
}

/// A TrueType font to embed in the document, checked when it is made.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedFont {
    pub(crate) data: Arc<[u8]>,
    family: String,
    slot: FontSlot,
    warnings: Vec<String>,
}

impl EmbeddedFont {
    /// Read a TrueType font file (`.ttf`). Refuses fonts whose license forbids embedding (`OS/2` `fsType` bit 1, or bit 9: bitmaps only),
    /// PostScript-flavoured OpenType (`.otf` with CFF outlines, which Word does not embed), collections
    /// (`.ttc`) and files that are not fonts. Fails with [`Error::Invalid`](crate::Error).
    pub fn from_bytes(data: Vec<u8>) -> Result<EmbeddedFont> {
        if data.len() > MAX_FONT_BYTES {
            return Err(invalid(format!(
                "A font to embed is at most {} MB",
                MAX_FONT_BYTES / (1024 * 1024)
            )));
        }
        let magic = data.get(..4).unwrap_or(&[]);
        match magic {
            [0, 1, 0, 0] | b"true" => {}
            b"OTTO" => {
                return Err(invalid(
                    "This is a PostScript-flavoured OpenType font (.otf with CFF outlines); Word embeds TrueType fonts only. Use the .ttf of the family",
                ))
            }
            b"ttcf" => {
                return Err(invalid(
                    "A font collection (.ttc) cannot be embedded; use one .ttf file per style",
                ))
            }
            _ => return Err(invalid("The file to embed is not a TrueType font (.ttf)")),
        }
        let mut cur = std::io::Cursor::new(&*data);
        let sfnt = Sfnt::open(&mut cur, 0).map_err(|_| invalid("The font file is damaged"))?;
        let names = sfnt
            .names(&mut cur)
            .map_err(|_| invalid("The font file has no readable name table"))?;
        let Some(family) = names.family.clone().filter(|f| !f.is_empty()) else {
            return Err(invalid("The font has no family name"));
        };
        let mut warnings = Vec::new();
        let os2 = sfnt.table(&mut cur, b"OS/2", 4096).ok().flatten();
        let fs_type = os2
            .as_deref()
            .and_then(|t| u16_at(t, 8))
            .unwrap_or_default();
        // Bit 9: only bitmaps may be embedded, never the outlines of a TrueType font.
        if fs_type & 0x0200 != 0 {
            return Err(invalid(format!(
                "The font \"{family}\" allows bitmap embedding only (OS/2 fsType {fs_type:#06x}): its license forbids embedding the outlines. Ask the font's author for an embeddable license"
            )));
        }
        // Bits 1 to 3 are exclusive. Before OS/2 version 3 a font may set several, and the least restrictive
        // one wins (OpenType spec); from version 3 on, any restriction bit counts.
        let version = os2.as_deref().and_then(|t| u16_at(t, 0)).unwrap_or(0);
        let (restricted, preview_only) = if version <= 2 && fs_type & 0x0008 != 0 {
            (false, false)
        } else if version <= 2 && fs_type & 0x0004 != 0 {
            (false, true)
        } else {
            (fs_type & 0x0002 != 0, fs_type & 0x0004 != 0)
        };
        // Bit 1: restricted license, no embedding at all.
        if restricted {
            return Err(invalid(format!(
                "The font \"{family}\" is marked restricted-license (OS/2 fsType {fs_type:#06x}): its license forbids embedding. Ask the font's author for an embeddable license"
            )));
        }
        // Bit 2: preview and print only; Word opens such a document read-only for the font's sake.
        if preview_only {
            warnings.push(format!(
                "The font \"{family}\" allows preview and print embedding only (OS/2 fsType {fs_type:#06x}): readers can view and print the document but not edit it with this font"
            ));
        }
        let fs_selection = os2.as_deref().and_then(|t| u16_at(t, 62)).unwrap_or(0);
        let mac_style = sfnt
            .table(&mut cur, b"head", 64)
            .ok()
            .flatten()
            .and_then(|t| u16_at(&t, 44))
            .unwrap_or(0);
        let sub = names.subfamily.as_deref().unwrap_or("").to_lowercase();
        let bold = fs_selection & 0x20 != 0 || mac_style & 1 != 0 || sub.contains("bold");
        let italic = fs_selection & 0x01 != 0
            || mac_style & 2 != 0
            || sub.contains("italic")
            || sub.contains("oblique");
        if sfnt.has_table(b"fvar") {
            warnings.push(format!(
                "The font \"{family}\" is a variable font; Word uses its default instance only. Embed static instances (one file per style) instead"
            ));
        }
        let slot = match (bold, italic) {
            (false, false) => FontSlot::Regular,
            (true, false) => FontSlot::Bold,
            (false, true) => FontSlot::Italic,
            (true, true) => FontSlot::BoldItalic,
        };
        Ok(EmbeddedFont {
            data: data.into(),
            family,
            slot,
            warnings,
        })
    }
    /// The family name Word will list the font under (the font's own name ID 1).
    pub fn family(&self) -> &str {
        &self.family
    }
    /// Which style of the family this file is.
    pub fn slot(&self) -> FontSlot {
        self.slot
    }
    /// Things worth telling the author: preview and print only licensing, variable fonts.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// Check a set of fonts to embed: count, total size, one file per slot of a family.
pub(crate) fn check_set(fonts: &[EmbeddedFont]) -> Result<()> {
    if fonts.len() > MAX_FONTS {
        return Err(invalid(format!(
            "At most {MAX_FONTS} fonts can be embedded in one document"
        )));
    }
    let total: usize = fonts.iter().map(|f| f.data.len()).sum();
    if total > MAX_FONTS_TOTAL_BYTES {
        return Err(invalid(format!(
            "The fonts to embed are over {} MB together",
            MAX_FONTS_TOTAL_BYTES / (1024 * 1024)
        )));
    }
    let mut seen: FxHashSet<(String, u8)> = FxHashSet::default();
    for f in fonts {
        if !seen.insert((f.family.to_lowercase(), f.slot.order())) {
            return Err(invalid(format!(
                "Two fonts to embed are both the {:?} style of \"{}\"",
                f.slot, f.family
            )));
        }
    }
    Ok(())
}

/// The 16-byte key of a GUID string such as `{3F2504E0-4F89-41D3-9A0C-0305E82C3301}` (braces and dashes are
/// ignored): the GUID's hex digits as bytes, in reverse order. `None` if it is not 32 hex digits.
pub(crate) fn guid_key(guid: &str) -> Option<[u8; 16]> {
    let digits: Vec<u8> = guid
        .bytes()
        .filter(|b| !matches!(b, b'{' | b'}' | b'-'))
        .collect();
    if digits.len() != 32 {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, pair) in digits.chunks(2).enumerate() {
        let hi = hex_val(*pair.first()?)?;
        let lo = hex_val(*pair.get(1)?)?;
        // The first pair of the string goes last.
        *key.get_mut(15 - i)? = (hi << 4) | lo;
    }
    Some(key)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Obfuscate (or, applied again, restore) a font: the first 32 bytes are XORed with the GUID's key.
pub fn obfuscate(font: &[u8], guid: &str) -> Option<Vec<u8>> {
    let key = guid_key(guid)?;
    let mut out = font.to_vec();
    for (i, b) in out.iter_mut().take(32).enumerate() {
        *b ^= key.get(i % 16).copied().unwrap_or(0);
    }
    Some(out)
}

/// A GUID string `{XXXXXXXX-XXXX-4XXX-8XXX-XXXXXXXXXXXX}` made from the font and its number, so the same input
/// gives the same file. Distinct fonts get distinct GUIDs; Word only needs them to differ within a document.
fn make_guid(data: &[u8], n: usize) -> String {
    let mut h = [
        0xcbf2_9ce4_8422_2325_u64 ^ n as u64,
        0x8422_2325_cbf2_9ce4_u64 ^ (n as u64).rotate_left(17),
    ];
    for (i, &b) in data.iter().enumerate() {
        let k = i & 1;
        if let Some(x) = h.get_mut(k) {
            *x ^= u64::from(b);
            *x = x.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let [a, b] = h;
    let b0 = (b >> 56) as u8;
    format!(
        "{{{:08X}-{:04X}-4{:03X}-{:X}{:03X}-{:012X}}}",
        (a >> 32) as u32,
        (a >> 16) as u16,
        (a & 0xFFF) as u16,
        8 + (b0 & 3),
        ((b >> 48) & 0xFFF) as u16,
        b & 0xFFFF_FFFF_FFFF
    )
}

/// What `finish` writes for the fonts: the parts to add, the font table and its relationships.
pub(crate) struct FontParts {
    /// `word/fonts/fontN.odttf` and its bytes.
    pub files: Vec<(String, Vec<u8>)>,
    pub font_table: Vec<u8>,
    pub font_table_rels: Vec<u8>,
}

pub(crate) fn build_parts(fonts: &[EmbeddedFont]) -> FontParts {
    use super::xml::{attr, DECL};
    // Group by family, keeping the order the families first appear in.
    let mut families: Vec<(String, Vec<(FontSlot, usize)>)> = Vec::new();
    for (i, f) in fonts.iter().enumerate() {
        match families
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(&f.family))
        {
            Some((_, v)) => v.push((f.slot, i)),
            None => families.push((f.family.clone(), vec![(f.slot, i)])),
        }
    }
    let mut files = Vec::new();
    let mut rels = String::new();
    let mut table = Vec::new();
    table.extend_from_slice(DECL);
    table.extend_from_slice(
        format!(
            "<w:fonts xmlns:w=\"{}\" xmlns:r=\"{}\">",
            super::NS_W,
            super::NS_R
        )
        .as_bytes(),
    );
    for (name, mut slots) in families {
        slots.sort_by_key(|(s, _)| s.order());
        table.extend_from_slice(b"<w:font w:name=\"");
        attr(&mut table, &name);
        table.extend_from_slice(
            b"\"><w:charset w:val=\"00\"/><w:family w:val=\"auto\"/><w:pitch w:val=\"variable\"/>",
        );
        for (slot, i) in slots {
            let Some(f) = fonts.get(i) else { continue };
            let n = files.len() + 1;
            let guid = make_guid(&f.data, n);
            let part = format!("word/fonts/font{n}.odttf");
            let obf = obfuscate(&f.data, &guid).unwrap_or_else(|| f.data.to_vec());
            files.push((part, obf));
            let rid = format!("rId{n}");
            rels.push_str(&format!(
                "<Relationship Id=\"{rid}\" Type=\"{}/font\" Target=\"fonts/font{n}.odttf\"/>",
                super::REL
            ));
            table.extend_from_slice(
                format!("<w:{} r:id=\"{rid}\" w:fontKey=\"{guid}\"/>", slot.tag()).as_bytes(),
            );
        }
        table.extend_from_slice(b"</w:font>");
    }
    table.extend_from_slice(b"</w:fonts>");
    let mut font_table_rels = Vec::new();
    font_table_rels.extend_from_slice(DECL);
    font_table_rels.extend_from_slice(
        format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rels}</Relationships>"
        )
        .as_bytes(),
    );
    FontParts {
        files,
        font_table: table,
        font_table_rels,
    }
}

// --------------------------------------------------------------------------------------- sfnt reading

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([*s.first()?, *s.get(1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([
        *s.first()?,
        *s.get(1)?,
        *s.get(2)?,
        *s.get(3)?,
    ]))
}

#[derive(Default)]
struct FontNames {
    /// Name ID 1.
    family: Option<String>,
    /// Name ID 2.
    subfamily: Option<String>,
    /// Name ID 16.
    typographic: Option<String>,
}

struct Sfnt {
    /// Tag, offset, length.
    tables: Vec<([u8; 4], u32, u32)>,
}

impl Sfnt {
    /// The table directory of the font that starts at `at`.
    fn open<R: Read + Seek>(r: &mut R, at: u64) -> std::io::Result<Sfnt> {
        r.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 12];
        r.read_exact(&mut head)?;
        let n = usize::from(u16_at(&head, 4).unwrap_or(0));
        if n == 0 || n > 256 {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
        let mut dir = vec![0u8; n * 16];
        r.read_exact(&mut dir)?;
        let mut tables = Vec::with_capacity(n);
        for rec in dir.as_chunks::<16>().0 {
            let tag = [
                rec.first().copied().unwrap_or(0),
                rec.get(1).copied().unwrap_or(0),
                rec.get(2).copied().unwrap_or(0),
                rec.get(3).copied().unwrap_or(0),
            ];
            tables.push((
                tag,
                u32_at(&rec[..], 8).unwrap_or(0),
                u32_at(&rec[..], 12).unwrap_or(0),
            ));
        }
        Ok(Sfnt { tables })
    }
    fn has_table(&self, tag: &[u8; 4]) -> bool {
        self.tables.iter().any(|(t, ..)| t == tag)
    }
    /// A table's bytes, at most `max` of them (`None` if the font has no such table).
    fn table<R: Read + Seek>(
        &self,
        r: &mut R,
        tag: &[u8; 4],
        max: usize,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let Some((_, off, len)) = self.tables.iter().find(|(t, ..)| t == tag) else {
            return Ok(None);
        };
        let len = (*len as usize).min(max);
        r.seek(SeekFrom::Start(u64::from(*off)))?;
        let mut buf = vec![0u8; len];
        let mut got = 0;
        while got < len {
            let n = r.read(buf.get_mut(got..).unwrap_or(&mut []))?;
            if n == 0 {
                break;
            }
            got += n;
        }
        buf.truncate(got);
        Ok(Some(buf))
    }
    fn names<R: Read + Seek>(&self, r: &mut R) -> std::io::Result<FontNames> {
        let t = self
            .table(r, b"name", 1 << 20)?
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        Ok(parse_names(&t))
    }
}

/// The names of a `name` table. Windows (platform 3) and Unicode (0) records are UTF-16BE; Macintosh (1)
/// records are read as Latin-1, which is exact for the ASCII family names fonts use there.
fn parse_names(t: &[u8]) -> FontNames {
    let count = usize::from(u16_at(t, 2).unwrap_or(0));
    let base = usize::from(u16_at(t, 4).unwrap_or(0));
    let mut best: [Option<(u8, String)>; 3] = [None, None, None];
    for i in 0..count {
        let at = 6 + i * 12;
        let (Some(plat), Some(lang), Some(id), Some(len), Some(off)) = (
            u16_at(t, at),
            u16_at(t, at + 4),
            u16_at(t, at + 6),
            u16_at(t, at + 8),
            u16_at(t, at + 10),
        ) else {
            break;
        };
        let slot = match id {
            1 => 0,
            2 => 1,
            16 => 2,
            _ => continue,
        };
        let start = base + usize::from(off);
        let Some(raw) = t.get(start..start + usize::from(len)) else {
            continue;
        };
        // Preference: Windows English, other Windows, Unicode, Macintosh.
        let rank = match (plat, lang) {
            (3, 0x409) => 0,
            (3, _) => 1,
            (0, _) => 2,
            (1, _) => 3,
            _ => continue,
        };
        let text = if plat == 1 {
            raw.iter().map(|&b| b as char).collect::<String>()
        } else {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        };
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        if let Some(cell) = best.get_mut(slot) {
            if cell.as_ref().is_none_or(|(r, _)| rank < *r) {
                *cell = Some((rank, text));
            }
        }
    }
    let [family, subfamily, typographic] = best;
    FontNames {
        family: family.map(|x| x.1),
        subfamily: subfamily.map(|x| x.1),
        typographic: typographic.map(|x| x.1),
    }
}

// ------------------------------------------------------------------------------- installed fonts

/// Fonts every Word install has (or substitutes without anyone noticing), and the ones this writer picks
/// itself (Calibri, Calibri Light, and Arial for Arabic and other complex scripts). Lower case.
const ALWAYS: &[&str] = &[
    "calibri",
    "calibri light",
    "cambria",
    "cambria math",
    "arial",
    "arial black",
    "arial narrow",
    "times new roman",
    "courier new",
    "verdana",
    "tahoma",
    "georgia",
    "segoe ui",
    "symbol",
    "wingdings",
    "webdings",
    "consolas",
    "candara",
    "corbel",
    "constantia",
    "trebuchet ms",
    "comic sans ms",
    "impact",
    "century gothic",
    "palatino linotype",
    "book antiqua",
    "garamond",
    "microsoft sans serif",
    "lucida console",
    "aptos",
    "aptos display",
    "aptos narrow",
    "aptos serif",
    "aptos mono",
    "traditional arabic",
    "simplified arabic",
    "sakkal majalla",
    "arabic typesetting",
    "ms gothic",
    "ms mincho",
    "simsun",
    "simhei",
    "malgun gothic",
    "yu gothic",
    "yu mincho",
    "ms ui gothic",
];

/// Whether Word has the font on every machine (so no warning is worth giving).
pub fn is_always_available(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    n.is_empty() || n.starts_with('+') || ALWAYS.contains(&n.as_str())
}

struct Scan {
    families: HashSet<String>,
    /// The scan finished within the time cap; if not, a missing font proves nothing.
    complete: bool,
}

static SCAN: Mutex<Option<Arc<Scan>>> = Mutex::new(None);

const SCAN_CAP: Duration = Duration::from_secs(3);

fn font_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        v.push("/System/Library/Fonts".into());
        v.push("/Library/Fonts".into());
        v.push("/Applications/Microsoft Word.app/Contents/Resources/DFonts".into());
        if let Some(h) = &home {
            v.push(h.join("Library/Fonts"));
        }
    } else if cfg!(windows) {
        if let Some(w) = std::env::var_os("WINDIR") {
            v.push(Path::new(&w).join("Fonts"));
        }
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            v.push(Path::new(&l).join("Microsoft/Windows/Fonts"));
        }
    } else {
        v.push("/usr/share/fonts".into());
        v.push("/usr/local/share/fonts".into());
        if let Some(h) = &home {
            v.push(h.join(".local/share/fonts"));
            v.push(h.join(".fonts"));
        }
    }
    v
}

fn scan() -> Arc<Scan> {
    let mut slot = SCAN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(s) = slot.as_ref() {
        return Arc::clone(s);
    }
    let s = Arc::new(scan_folders(&font_folders(), SCAN_CAP));
    *slot = Some(Arc::clone(&s));
    s
}

fn scan_folders(folders: &[PathBuf], cap: Duration) -> Scan {
    let deadline = Instant::now() + cap;
    let mut families = HashSet::new();
    let mut complete = true;
    let mut stack: Vec<(PathBuf, u8)> = folders.iter().map(|p| (p.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            if Instant::now() >= deadline {
                complete = false;
                return Scan { families, complete };
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 6 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .map(str::to_ascii_lowercase);
            if matches!(ext.as_deref(), Some("ttf" | "otf" | "ttc" | "otc")) {
                if let Ok(mut f) = std::fs::File::open(&p) {
                    families_of(&mut f, &mut families);
                }
            }
        }
    }
    Scan { families, complete }
}

/// Add the family names of the font file (or of every font in a collection) to `out`, in lower case.
fn families_of<R: Read + Seek>(r: &mut R, out: &mut HashSet<String>) {
    let mut head = [0u8; 12];
    if r.seek(SeekFrom::Start(0)).is_err() || r.read_exact(&mut head).is_err() {
        return;
    }
    let offsets: Vec<u64> = if head.starts_with(b"ttcf") {
        let n = u32_at(&head, 8).unwrap_or(0).min(64);
        let mut buf = vec![0u8; n as usize * 4];
        if r.read_exact(&mut buf).is_err() {
            return;
        }
        buf.as_chunks::<4>()
            .0
            .iter()
            .map(|c| u64::from(u32::from_be_bytes(*c)))
            .collect()
    } else {
        vec![0]
    };
    for off in offsets {
        let Ok(sfnt) = Sfnt::open(r, off) else {
            continue;
        };
        if let Ok(n) = sfnt.names(r) {
            for name in [n.family, n.typographic].into_iter().flatten() {
                out.insert(name.to_lowercase());
            }
        }
    }
}

/// Whether the font is known to be absent from this machine: not one Word always has, and not among the
/// families of the font files in the system and user font folders. The folders are read on the first call that
/// gets this far, within a few seconds; if the time runs out the answer is `false` (unknown is not missing).
pub fn is_missing(name: &str) -> bool {
    if is_always_available(name) {
        return false;
    }
    let s = scan();
    s.complete && !s.families.contains(&name.trim().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// A minimal valid TrueType file: head, name and OS/2 tables only.
    pub(crate) fn test_font(
        family: &str,
        sub: &str,
        fs_type: u16,
        bold: bool,
        italic: bool,
    ) -> Vec<u8> {
        let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        let mut name = Vec::new();
        let recs = [(1u16, utf16(family)), (2, utf16(sub))];
        name.extend_from_slice(&[0, 0, 0, recs.len() as u8, 0, (6 + 12 * recs.len()) as u8]);
        let mut off = 0u16;
        for (id, s) in &recs {
            for v in [3u16, 1, 0x409, *id, s.len() as u16, off] {
                name.extend_from_slice(&v.to_be_bytes());
            }
            off += s.len() as u16;
        }
        for (_, s) in &recs {
            name.extend_from_slice(s);
        }
        let mut head = vec![0u8; 54];
        head[44..46].copy_from_slice(&(u16::from(bold) | u16::from(italic) << 1).to_be_bytes());
        let mut os2 = vec![0u8; 78];
        os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
        os2[62..64].copy_from_slice(&(u16::from(italic) | u16::from(bold) << 5).to_be_bytes());
        let tables: [(&[u8; 4], Vec<u8>); 3] = [(b"OS/2", os2), (b"head", head), (b"name", name)];
        let mut out = vec![0, 1, 0, 0, 0, 3, 0, 32, 0, 1, 0, 0];
        let mut pos = 12 + 16 * 3;
        let mut body = Vec::new();
        for (tag, t) in &tables {
            out.extend_from_slice(*tag);
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&(pos as u32).to_be_bytes());
            out.extend_from_slice(&(t.len() as u32).to_be_bytes());
            body.extend_from_slice(t);
            pos += t.len();
        }
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn reads_family_and_slot() {
        let f = EmbeddedFont::from_bytes(test_font("Space Grotesk", "Bold Italic", 0, true, true))
            .unwrap();
        assert_eq!(f.family(), "Space Grotesk");
        assert_eq!(f.slot(), FontSlot::BoldItalic);
        assert!(f.warnings().is_empty());
        let f = EmbeddedFont::from_bytes(test_font("X", "Regular", 0, false, false)).unwrap();
        assert_eq!(f.slot(), FontSlot::Regular);
    }

    #[test]
    fn license_bits() {
        let e =
            EmbeddedFont::from_bytes(test_font("X", "Regular", 0x0002, false, false)).unwrap_err();
        assert!(e.to_string().contains("forbids embedding"), "{e}");
        let f = EmbeddedFont::from_bytes(test_font("X", "Regular", 0x0004, false, false)).unwrap();
        assert_eq!(f.warnings().len(), 1);
        EmbeddedFont::from_bytes(test_font("X", "Regular", 0x0008, false, false)).unwrap();
        // Bitmap-only embedding does not cover the outlines.
        let e =
            EmbeddedFont::from_bytes(test_font("X", "Regular", 0x0200, false, false)).unwrap_err();
        assert!(e.to_string().contains("bitmap embedding only"), "{e}");
        // Several exclusive bits (OS/2 version 0): the least restrictive wins.
        let f = EmbeddedFont::from_bytes(test_font("X", "Regular", 0x000A, false, false)).unwrap();
        assert!(f.warnings().is_empty());
        let f = EmbeddedFont::from_bytes(test_font("X", "Regular", 0x0006, false, false)).unwrap();
        assert_eq!(f.warnings().len(), 1);
    }

    #[test]
    fn refuses_other_files() {
        assert!(EmbeddedFont::from_bytes(b"OTTO....".to_vec())
            .unwrap_err()
            .to_string()
            .contains("TrueType"));
        assert!(EmbeddedFont::from_bytes(b"ttcf....".to_vec()).is_err());
        assert!(EmbeddedFont::from_bytes(b"hello world".to_vec()).is_err());
        assert!(EmbeddedFont::from_bytes(Vec::new()).is_err());
        let mut t = test_font("X", "Regular", 0, false, false);
        t.truncate(30);
        assert!(EmbeddedFont::from_bytes(t).is_err());
    }

    #[test]
    fn guid_key_is_reversed_digit_order() {
        let k = guid_key("{00112233-4455-6677-8899-AABBCCDDEEFF}").unwrap();
        assert_eq!(
            k,
            [
                0xFF, 0xEE, 0xDD, 0xCC, 0xBB, 0xAA, 0x99, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22,
                0x11, 0x00
            ]
        );
        assert!(guid_key("{1234}").is_none());
        assert!(guid_key("{0011223G-4455-6677-8899-AABBCCDDEEFF}").is_none());
    }

    #[test]
    fn obfuscation_touches_32_bytes_and_inverts() {
        let font: Vec<u8> = (0..100u8).collect();
        let g = "{00112233-4455-6677-8899-AABBCCDDEEFF}";
        let o = obfuscate(&font, g).unwrap();
        assert_ne!(o[..32], font[..32]);
        assert_eq!(o[32..], font[32..]);
        assert_eq!(o[0], 0xFF);
        assert_eq!(o[16], 16 ^ 0xFF);
        assert_eq!(obfuscate(&o, g).unwrap(), font);
    }

    #[test]
    fn guids_are_well_formed_and_differ() {
        let a = make_guid(b"abc", 1);
        let b = make_guid(b"abc", 2);
        assert_ne!(a, b);
        assert!(guid_key(&a).is_some(), "{a}");
        assert_eq!(a.len(), 38);
    }

    #[test]
    fn duplicate_slots_are_refused() {
        let a = EmbeddedFont::from_bytes(test_font("X", "Regular", 0, false, false)).unwrap();
        assert!(check_set(&[a.clone(), a]).is_err());
    }

    #[test]
    fn names_decode() {
        let f = test_font("Café Sans", "Regular", 0, false, false);
        let mut c = std::io::Cursor::new(&f[..]);
        let mut set = HashSet::new();
        families_of(&mut c, &mut set);
        assert!(set.contains("café sans"));
    }

    #[test]
    fn always_available() {
        assert!(is_always_available("Calibri"));
        assert!(is_always_available(" arial "));
        assert!(is_always_available("+Body"));
        assert!(!is_always_available("Space Grotesk"));
    }

    #[test]
    fn scan_finds_fonts_in_a_folder_and_caps_time() {
        let dir = std::env::temp_dir().join(format!("fetlar-fonts-scan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(
            dir.join("sub/a.ttf"),
            test_font("Brand Face", "Regular", 0, false, false),
        )
        .unwrap();
        std::fs::write(dir.join("junk.ttf"), b"nope").unwrap();
        let s = scan_folders(std::slice::from_ref(&dir), Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(s.complete);
        assert!(s.families.contains("brand face"));
        assert_eq!(s.families.len(), 1);
    }

    #[test]
    fn document_with_embedded_fonts_is_complete_and_reads_back() {
        use crate::write::docx::{DocxOptions, DocxWriter, ParaFormat, RunFormat};
        let regular = test_font("Brand Sans", "Regular", 0, false, false);
        let bold = test_font("Brand Sans", "Bold", 0, true, false);
        let opts = DocxOptions::default()
            .embed_font(EmbeddedFont::from_bytes(regular.clone()).unwrap())
            .embed_font(EmbeddedFont::from_bytes(bold.clone()).unwrap());
        let mut w = DocxWriter::new(Vec::new(), opts).unwrap();
        w.text_paragraph(
            &ParaFormat::new(),
            "Hello",
            &RunFormat::new().font("Brand Sans"),
        )
        .unwrap();
        let bytes = w.finish().unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut text = |n: &str| {
            let mut s = String::new();
            z.by_name(n).unwrap().read_to_string(&mut s).unwrap();
            s
        };
        let table = text("word/fontTable.xml");
        assert!(table.contains("<w:font w:name=\"Brand Sans\">"), "{table}");
        let rels = text("word/_rels/fontTable.xml.rels");
        assert!(
            rels.contains("relationships/font\" Target=\"fonts/font1.odttf\""),
            "{rels}"
        );
        assert!(text("word/_rels/document.xml.rels").contains("fontTable.xml"));
        let ct = text("[Content_Types].xml");
        assert!(ct.contains("application/vnd.openxmlformats-officedocument.obfuscatedFont"));
        assert!(ct.contains("/word/fontTable.xml"));
        assert!(text("word/settings.xml").contains("<w:embedTrueTypeFonts/>"));
        // Each key opens its own file back to the original bytes.
        for (n, orig) in [(1, &regular), (2, &bold)] {
            let slot = if n == 1 { "embedRegular" } else { "embedBold" };
            let at = table
                .find(&format!("<w:{slot} r:id=\"rId{n}\" w:fontKey=\""))
                .unwrap();
            let rest = &table[at..];
            let k = rest.find("w:fontKey=\"").unwrap() + "w:fontKey=\"".len();
            let guid = &rest[k..k + 38];
            let mut f = Vec::new();
            z.by_name(&format!("word/fonts/font{n}.odttf"))
                .unwrap()
                .read_to_end(&mut f)
                .unwrap();
            assert_ne!(f[..32], orig[..32]);
            assert_eq!(obfuscate(&f, guid).unwrap(), *orig);
        }
        let doc = crate::read_bytes(bytes, &crate::Options::default()).unwrap();
        assert!(doc
            .to_markdown(&crate::RenderOptions::default())
            .contains("Hello"));
    }
}
