//! The zip package: bounded reads, case-insensitive part names, relationships, Strict OOXML mapping.

use crate::error::{invalid, timeout, too_large, Result};
use crate::util::normpath;
use crate::Limits;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use zip::ZipArchive;

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
pub const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub const V: &str = "urn:schemas-microsoft-com:vml";
pub const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
pub const PR: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const A14: &str = "http://schemas.microsoft.com/office/drawing/2010/main";
pub const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";

/// "Strict Open XML" uses other namespace URIs for the same vocabulary; they are mapped to transitional.
const STRICT: [(&str, &str); 8] = [
    ("http://purl.oclc.org/ooxml/wordprocessingml/main", W),
    ("http://purl.oclc.org/ooxml/officeDocument/relationships", R),
    ("http://purl.oclc.org/ooxml/drawingml/main", A),
    ("http://purl.oclc.org/ooxml/presentationml/main", P),
    ("http://purl.oclc.org/ooxml/spreadsheetml/main", S),
    ("http://purl.oclc.org/ooxml/drawingml/chart", C),
    ("http://purl.oclc.org/ooxml/officeDocument/math", M),
    (
        "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
        XDR,
    ),
];

#[derive(Clone, Debug)]
pub struct Rel {
    /// Last segment of the relationship type ("styles", "image", "officeDocument").
    pub typ: String,
    /// Resolved part name, or the raw URL for external targets.
    pub target: String,
    pub external: bool,
}

/// Relationships of a part in document order (rId -> Rel).
#[derive(Default, Debug)]
pub struct Rels {
    order: Vec<(String, Rel)>,
    index: HashMap<String, usize>,
}

impl Rels {
    pub fn get(&self, rid: &str) -> Option<&Rel> {
        self.index
            .get(rid)
            .and_then(|&i| self.order.get(i))
            .map(|(_, r)| r)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Rel> {
        self.order.iter().map(|(_, r)| r)
    }
    fn insert(&mut self, rid: String, rel: Rel) {
        if let Some(slot) = self.index.get(&rid).and_then(|&i| self.order.get_mut(i)) {
            slot.1 = rel;
        } else {
            self.index.insert(rid.clone(), self.order.len());
            self.order.push((rid, rel));
        }
    }
}

type Bytes = Arc<[u8]>;

enum Source {
    /// Every read works on its own cheap clone of the archive (shared index, own cursor), so parts can be
    /// read from several threads at once.
    Zip(ZipArchive<Cursor<Bytes>>),
    Mem(HashMap<String, Vec<u8>>),
}

pub struct Package {
    src: Source,
    /// Part names and their expanded sizes.
    names: HashMap<String, u64>,
    lower: HashMap<String, String>,
    rels: Mutex<HashMap<String, Arc<Rels>>>,
    pub limits: Limits,
    /// Time budget: once it is spent, parsing stops and the read fails with [`Error::Timeout`](crate::Error).
    deadline: Option<Instant>,
    /// Calls to [`Package::over_time`] since the clock was last read.
    ticks: AtomicU32,
    /// The deadline has passed (sticky).
    expired: AtomicBool,
}

/// The total expanded size of the parts of a zip file (an Office file), from its central directory only: the
/// file is not read through. `None` when it is not a zip file or cannot be read.
pub fn unpacked_size(path: &std::path::Path) -> Option<u64> {
    let f = std::fs::File::open(path).ok()?;
    let mut z = ZipArchive::new(std::io::BufReader::new(f)).ok()?;
    let mut total = 0u64;
    for i in 0..z.len() {
        total = total.saturating_add(z.by_index_raw(i).ok()?.size());
    }
    Some(total)
}

/// How often the hot loops read the clock (every this many calls to [`Package::over_time`]).
const TICKS_PER_CLOCK_READ: u32 = 256;

/// Whether `deadline` has passed (never when there is none).
fn past(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|d| Instant::now() >= d)
}

impl Package {
    pub fn open(data: Vec<u8>, limits: Limits, deadline: Option<Instant>) -> Result<Package> {
        let max_bytes = limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
        let data: Bytes = data.into();
        let (src, names) = match ZipArchive::new(Cursor::new(data.clone())) {
            Ok(mut z) => {
                let n = z.len();
                if n as u64 > limits.max_entries {
                    return Err(too_large(format!(
                        "Office file has {} parts; limit is {}",
                        group(n as u64),
                        group(limits.max_entries)
                    )));
                }
                let mut total: u64 = 0;
                let mut names = Vec::with_capacity(n);
                for i in 0..n {
                    if i % TICKS_PER_CLOCK_READ as usize == 0 && past(deadline) {
                        return Err(timeout());
                    }
                    let f = z
                        .by_index_raw(i)
                        .map_err(|e| invalid(format!("Not a valid Office file ({e})")))?;
                    total = total.saturating_add(f.size());
                    names.push((
                        f.name().map(|c| c.into_owned()).unwrap_or_default(),
                        f.size(),
                    ));
                }
                if total > max_bytes {
                    return Err(too_large(format!(
                        "Office file expands to {:.0} MB; limit is {} MB",
                        total as f64 / 1048576.0,
                        limits.max_uncompressed_mb
                    )));
                }
                (Source::Zip(z), names)
            }
            Err(_) => {
                // A file whose end was cut off (interrupted download or save) has no central directory. Like
                // Word and LibreOffice, recover the parts from their local headers, within the same limits.
                let parts = recover_zip(&data, &limits, deadline)?;
                if parts.is_empty() {
                    return Err(invalid("Not a valid Office file (bad zip)"));
                }
                let names: Vec<(String, u64)> = parts
                    .iter()
                    .map(|(n, b)| (n.clone(), b.len() as u64))
                    .collect();
                (Source::Mem(parts.into_iter().collect()), names)
            }
        };
        let mut lower = HashMap::with_capacity(names.len());
        for (n, _) in &names {
            lower.insert(n.to_lowercase(), n.clone());
        }
        Ok(Package {
            src,
            names: names.into_iter().collect(),
            lower,
            rels: Mutex::new(HashMap::new()),
            limits,
            deadline,
            ticks: AtomicU32::new(0),
            expired: AtomicBool::new(false),
        })
    }

    /// True once the time budget is spent. Cheap enough for inner loops: the clock is read only every
    /// [`TICKS_PER_CLOCK_READ`] calls. Always false without a deadline.
    pub fn over_time(&self) -> bool {
        if self.deadline.is_none() {
            return false;
        }
        if !self.expired.load(Ordering::Relaxed) {
            let n = self.ticks.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if n.is_multiple_of(TICKS_PER_CLOCK_READ) && past(self.deadline) {
                self.expired.store(true, Ordering::Relaxed);
            }
        }
        self.expired.load(Ordering::Relaxed)
    }

    /// Whether [`Package::over_time`] or [`Package::check_time`] has seen the deadline pass.
    pub fn expired(&self) -> bool {
        self.expired.load(Ordering::Relaxed)
    }

    /// Reads the clock now; an error once the time budget is spent. For coarse steps (parts, sheets, slides).
    pub fn check_time(&self) -> Result<()> {
        if self.expired() || past(self.deadline) {
            self.expired.store(true, Ordering::Relaxed);
            return Err(timeout());
        }
        Ok(())
    }

    fn real_name(&self, name: &str) -> Option<String> {
        if self.names.contains_key(name) {
            Some(name.to_string())
        } else {
            self.lower.get(&name.to_lowercase()).cloned()
        }
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains_key(name) || self.lower.contains_key(&name.to_lowercase())
    }

    /// Expanded size of a part as the archive declares it (0 when there is no such part).
    #[cfg_attr(not(feature = "parallel"), allow(dead_code))]
    pub fn size(&self, name: &str) -> u64 {
        self.real_name(name)
            .and_then(|n| self.names.get(&n).copied())
            .unwrap_or(0)
    }

    /// The CRC-32 the zip directory records for a part (none for a part recovered without a directory).
    pub fn crc32(&self, name: &str) -> Option<u32> {
        let real = self.real_name(name)?;
        match &self.src {
            Source::Mem(_) => None,
            Source::Zip(z) => z
                .clone()
                .by_name_raw(real.as_bytes())
                .ok()
                .map(|f| f.crc32()),
        }
    }

    /// Raw bytes of a part.
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        self.check_time()?;
        let real = self
            .real_name(name)
            .ok_or_else(|| invalid(format!("There is no item named '{name}' in the archive")))?;
        match &self.src {
            Source::Mem(m) => Ok(m.get(&real).cloned().unwrap_or_default()),
            Source::Zip(z) => {
                let mut z = z.clone();
                let f = z
                    .by_name(&real)
                    .map_err(|e| invalid(format!("Could not read {real} ({e})")))?;
                let size = f.size();
                let mut out = Vec::with_capacity(size.min(64 * 1024 * 1024) as usize);
                // Bounded by the declared size, which was checked against the limit when opening.
                f.take(size + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| invalid(format!("Could not read {real} ({e})")))?;
                if out.len() as u64 > size {
                    return Err(invalid(format!("Could not read {real} (size mismatch)")));
                }
                Ok(out)
            }
        }
    }

    /// Part text with Strict OOXML namespaces mapped to transitional ones.
    pub fn text(&self, name: &str) -> Result<String> {
        let mut s = decode(self.read(name)?);
        if s.contains("http://purl.oclc.org/ooxml/") {
            for (strict, transitional) in STRICT {
                if s.contains(strict) {
                    s = s.replace(strict, transitional);
                }
            }
        }
        Ok(s)
    }

    /// Relationships of a part: rId -> (type suffix, resolved target, external).
    pub fn rels(&self, part: &str) -> Result<Arc<Rels>> {
        if let Some(r) = self.rels_cache().get(part) {
            return Ok(r.clone());
        }
        let (dir, base) = match part.rfind('/') {
            Some(i) => (
                part.get(..i).unwrap_or_default(),
                part.get(i + 1..).unwrap_or_default(),
            ),
            None => ("", part),
        };
        let rel_name = if dir.is_empty() {
            format!("_rels/{base}.rels")
        } else {
            format!("{dir}/_rels/{base}.rels")
        };
        let mut out = Rels::default();
        if self.has(&rel_name) {
            let text = self.text(&rel_name)?;
            let doc = parse_xml(&text)?;
            for rel in doc.descendants().filter(|n| {
                n.is_element()
                    && n.tag_name().namespace() == Some(PR)
                    && n.tag_name().name() == "Relationship"
            }) {
                let rid = rel.attribute("Id").unwrap_or("").to_string();
                let typ = rel.attribute("Type").unwrap_or("");
                let mut target = rel.attribute("Target").unwrap_or("").to_string();
                let external = rel
                    .attribute("TargetMode")
                    .unwrap_or("")
                    .eq_ignore_ascii_case("external");
                if !external {
                    target = if let Some(t) = target.strip_prefix('/') {
                        t.trim_start_matches('/').to_string()
                    } else if dir.is_empty() {
                        normpath(&target)
                    } else {
                        normpath(&format!("{dir}/{target}"))
                    };
                }
                let typ = typ.rsplit('/').next().unwrap_or("").to_string();
                out.insert(
                    rid,
                    Rel {
                        typ,
                        target,
                        external,
                    },
                );
            }
        }
        let out = Arc::new(out);
        self.rels_cache().insert(part.to_string(), out.clone());
        Ok(out)
    }

    /// The relationships cache. Nothing can panic while it is held, so poisoning cannot happen; it is
    /// ignored rather than handled.
    fn rels_cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Rels>>> {
        self.rels.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn rel_of_type(&self, part: &str, typ: &str) -> Result<Option<String>> {
        Ok(self
            .rels(part)?
            .iter()
            .find(|r| r.typ == typ && !r.external)
            .map(|r| r.target.clone()))
    }
}

/// XML bytes to text: UTF-8 (with or without BOM), UTF-16 with BOM, or Latin-1 when not valid UTF-8.
fn decode(data: Vec<u8>) -> String {
    if let Some(rest) = data.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let le = data.starts_with(&[0xFF, 0xFE]);
    if le || data.starts_with(&[0xFE, 0xFF]) {
        let (pairs, _) = data.get(2..).unwrap_or_default().as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|&c| {
                if le {
                    u16::from_le_bytes(c)
                } else {
                    u16::from_be_bytes(c)
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match String::from_utf8(data) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|&b| b as char).collect(),
    }
}

/// Parse XML without DTDs or entity expansion (untrusted input).
pub fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: u32::MAX,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, opts)
        .map_err(|e| invalid(format!("Malformed XML in the Office file ({e})")))
}

/// Rebuild the parts of a zip from its local file headers (stored or deflated entries).
fn recover_zip(
    data: &[u8],
    limits: &Limits,
    deadline: Option<Instant>,
) -> Result<Vec<(String, Vec<u8>)>> {
    use flate2::{Decompress, FlushDecompress, Status};
    let limit = limits.max_uncompressed_mb.saturating_mul(1024 * 1024);
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total: u64 = 0;
    let mut pos = 0usize;
    // Only called with offsets inside the 30-byte header checked below; 0 otherwise.
    let u16_at = |p: usize| match data.get(p..p + 2) {
        Some(&[a, b]) => u16::from_le_bytes([a, b]) as usize,
        _ => 0,
    };
    let u32_at = |p: usize| match data.get(p..p + 4) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]) as usize,
        _ => 0,
    };
    loop {
        if pos >= data.len() {
            break;
        }
        if past(deadline) {
            return Err(timeout());
        }
        let Some(off) = data.get(pos..).and_then(|d| find(d, b"PK\x03\x04")) else {
            break;
        };
        pos += off;
        if pos + 30 > data.len() {
            break;
        }
        let flags = u16_at(pos + 6);
        let method = u16_at(pos + 8);
        let csize = u32_at(pos + 18);
        let (nlen, xlen) = (u16_at(pos + 26), u16_at(pos + 28));
        let start = (pos + 30 + nlen + xlen).min(data.len());
        let raw_name = data
            .get((pos + 30).min(data.len())..(pos + 30 + nlen).min(data.len()))
            .unwrap_or_default();
        let name = if flags & 0x800 != 0 {
            String::from_utf8_lossy(raw_name).into_owned()
        } else {
            raw_name.iter().map(|&b| cp437(b)).collect()
        };
        let mut body: Vec<u8> = Vec::new();
        let end;
        if method == 8 {
            let chunk = if csize > 0 && flags & 0x08 == 0 {
                data.get(start..(start + csize).min(data.len()))
            } else {
                data.get(start..)
            }
            .unwrap_or_default();
            let cap = (limit - total.min(limit)) as usize + 1;
            let mut d = Decompress::new(false);
            let mut eof = false;
            body.reserve(chunk.len().min(cap).min(1 << 26));
            loop {
                if body.len() >= cap {
                    break;
                }
                if past(deadline) {
                    return Err(timeout());
                }
                if body.capacity() == body.len() {
                    body.reserve((body.len().max(4096)).min(cap - body.len()));
                }
                let before = (d.total_in(), d.total_out());
                let inp = chunk.get(d.total_in() as usize..).unwrap_or_default();
                let room = (cap - body.len()).min(body.capacity() - body.len());
                let len0 = body.len();
                body.resize(len0 + room, 0);
                let res = d.decompress(
                    inp,
                    body.get_mut(len0..).unwrap_or_default(),
                    FlushDecompress::None,
                );
                let produced = (d.total_out() - before.1) as usize;
                body.truncate(len0 + produced);
                match res {
                    Ok(Status::StreamEnd) => {
                        eof = true;
                        break;
                    }
                    Ok(_) => {
                        if (d.total_in(), d.total_out()) == before {
                            break; // input exhausted: truncated entry
                        }
                    }
                    Err(_) => {
                        body.clear();
                        break;
                    }
                }
            }
            if eof {
                end = start + d.total_in() as usize;
            } else {
                end = data.len();
                if (body.len() as u64) <= limit - total.min(limit) {
                    body.clear(); // truncated entry: skip it rather than return half a part
                }
            }
        } else if method == 0 && flags & 0x08 == 0 {
            let stop = start.saturating_add(csize).min(data.len());
            body = data.get(start..stop).unwrap_or_default().to_vec();
            end = stop;
        } else {
            end = start;
        }
        total += body.len() as u64;
        if total > limit {
            return Err(too_large(format!(
                "Office file expands to more than {} MB",
                limits.max_uncompressed_mb
            )));
        }
        if !body.is_empty() && !name.ends_with('/') && !seen.contains(&name) {
            if out.len() as u64 + 1 > limits.max_entries {
                return Err(too_large(format!(
                    "Office file has more than {} parts",
                    group(limits.max_entries)
                )));
            }
            seen.insert(name.clone());
            out.push((name, body));
        }
        pos = end.max(pos + 4);
    }
    Ok(out)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn cp437(b: u8) -> char {
    if b < 0x80 {
        return b as char;
    }
    const HI: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    HI.chars().nth((b - 0x80) as usize).unwrap_or('?')
}

/// 12345 -> "12,345"
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Duration;

    fn tiny_zip() -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("a.xml", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"<a/>").unwrap();
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn over_time_never_fires_without_a_deadline() {
        let pkg = Package::open(tiny_zip(), Limits::default(), None).unwrap();
        assert!((0..10_000).all(|_| !pkg.over_time()));
        assert!(pkg.check_time().is_ok() && !pkg.expired());
    }

    #[test]
    fn over_time_fires_within_one_clock_period_and_sticks() {
        let deadline = Instant::now() + Duration::from_millis(20);
        let pkg = Package::open(tiny_zip(), Limits::default(), Some(deadline)).unwrap();
        assert!(pkg.read("a.xml").is_ok());
        std::thread::sleep(Duration::from_millis(30));
        let calls = (1..=TICKS_PER_CLOCK_READ)
            .find(|_| pkg.over_time())
            .expect("deadline seen");
        assert!(calls <= TICKS_PER_CLOCK_READ);
        assert!(pkg.over_time() && pkg.expired());
        assert!(matches!(pkg.read("a.xml"), Err(crate::Error::Timeout(_))));
    }

    #[test]
    fn spent_deadline_stops_open() {
        let res = Package::open(tiny_zip(), Limits::default(), Some(Instant::now()));
        assert!(matches!(res, Err(crate::Error::Timeout(_))));
    }
}
