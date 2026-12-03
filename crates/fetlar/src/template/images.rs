//! Pictures for `{{%name}}`: where they may come from, and the media parts a fill adds.

use crate::error::{invalid, Result};
use crate::write::docx::Image;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Which pictures a template may use. Nothing is read from disk or the network unless allowed here.
///
/// The value of `{{%name}}` in the data is looked up in this order: a picture registered under exactly that
/// text ([`named`](Self::named)); a `data:image/png;base64,...` URI (allowed by default, up to
/// [`max_bytes`](Self::max_bytes)); a path relative to the folder given to [`dir`](Self::dir). Absolute
/// paths, `..`, links leaving the folder and URLs are always refused.
#[derive(Clone, Debug)]
pub struct ImageAccess {
    named: HashMap<String, Arc<[u8]>>,
    dir: Option<PathBuf>,
    data_uris: bool,
    max_bytes: usize,
    max_pixels: u64,
    max_pictures: usize,
    max_total_bytes: usize,
}

impl Default for ImageAccess {
    fn default() -> Self {
        ImageAccess {
            named: HashMap::new(),
            dir: None,
            data_uris: true,
            max_bytes: 10 * 1024 * 1024,
            max_pixels: 100_000_000,
            max_pictures: 1000,
            max_total_bytes: MAX_TOTAL,
        }
    }
}

impl ImageAccess {
    pub fn new() -> Self {
        Self::default()
    }
    /// Register a picture's bytes under the text the data will name it with.
    pub fn named(mut self, name: &str, bytes: Vec<u8>) -> Self {
        self.named.insert(name.to_string(), bytes.into());
        self
    }
    /// Allow pictures from files inside this folder.
    pub fn dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }
    /// Allow or refuse `data:` URIs in the data.
    pub fn data_uris(mut self, allow: bool) -> Self {
        self.data_uris = allow;
        self
    }
    /// The largest picture, in bytes (default 10 MB).
    pub fn max_bytes(mut self, n: usize) -> Self {
        self.max_bytes = n;
        self
    }

    /// The most pixels (width times height) a picture may have (default 100 million).
    pub fn max_pixels(mut self, n: u64) -> Self {
        self.max_pixels = n;
        self
    }
    /// The most different pictures one fill may add (default 1000).
    pub fn max_pictures(mut self, n: usize) -> Self {
        self.max_pictures = n;
        self
    }
    /// The most bytes all the pictures of one fill may have together (default 200 MB).
    pub fn max_total_bytes(mut self, n: usize) -> Self {
        self.max_total_bytes = n;
        self
    }

    fn resolve(&self, spec: &str) -> std::result::Result<Arc<[u8]>, String> {
        if let Some(b) = self.named.get(spec) {
            return Ok(b.clone());
        }
        if let Some(rest) = spec.strip_prefix("data:") {
            if !self.data_uris {
                return Err("pictures given as data: URIs are not allowed".into());
            }
            let (head, body) = rest
                .split_once(',')
                .ok_or("not a valid data: URI (no comma)")?;
            if !head.starts_with("image/") || !head.ends_with(";base64") {
                return Err("only data:image/...;base64,... URIs are accepted".into());
            }
            if body.len() / 4 * 3 > self.max_bytes + 3 {
                return Err(format!("the picture is over {} bytes", self.max_bytes));
            }
            let bytes = base64(body).ok_or_else(|| "the base64 text is not valid".to_string())?;
            if bytes.len() > self.max_bytes {
                return Err(format!("the picture is over {} bytes", self.max_bytes));
            }
            return Ok(bytes.into());
        }
        let Some(dir) = &self.dir else {
            return Err("it is not a registered picture, and no picture folder is allowed".into());
        };
        let p = Path::new(spec);
        if spec.contains(':')
            || spec.contains('\\')
            || spec.contains('\0')
            || p.components().any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(
                "a picture path must be relative to the picture folder, without .. or :".into(),
            );
        }
        read_confined(dir, p, self.max_bytes).map(Into::into)
    }
}

/// Read at most `max` bytes from `r`; more is an error (the size can change after any check of it).
fn read_limited<R: std::io::Read>(r: R, max: usize) -> std::result::Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::new();
    r.take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > max {
        return Err(format!("the file is over {max} bytes"));
    }
    Ok(out)
}

/// Read the file `rel` below `dir` without ever following a link below `dir`: every component is opened
/// relative to the handle of the one before it, with `O_NOFOLLOW`, and what is finally read is the handle that
/// was opened (checked to be a regular file), so swapping a link in after the check changes nothing.
#[cfg(unix)]
fn read_confined(dir: &Path, rel: &Path, max: usize) -> std::result::Result<Vec<u8>, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let cstr = |b: &[u8]| CString::new(b).map_err(|_| "a path with a NUL byte".to_string());
    let base = cstr(dir.as_os_str().as_bytes())?;
    // SAFETY: plain system calls on NUL-terminated strings; every descriptor returned is wrapped in an
    // OwnedFd at once, so it is closed exactly once.
    let mut cur: OwnedFd = unsafe {
        let fd = libc::open(
            base.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return Err(format!(
                "the picture folder: {}",
                std::io::Error::last_os_error()
            ));
        }
        OwnedFd::from_raw_fd(fd)
    };
    let comps: Vec<&std::ffi::OsStr> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect();
    for (i, c) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let name = cstr(c.as_bytes())?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if last {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: as above.
        cur = unsafe {
            let fd = libc::openat(cur.as_raw_fd(), name.as_ptr(), flags);
            if fd < 0 {
                let e = std::io::Error::last_os_error();
                return Err(
                    if e.raw_os_error() == Some(libc::ELOOP)
                        || e.raw_os_error() == Some(libc::ENOTDIR)
                    {
                        "the path goes through a link or is not a folder".to_string()
                    } else {
                        e.to_string()
                    },
                );
            }
            OwnedFd::from_raw_fd(fd)
        };
    }
    let file = std::fs::File::from(cur);
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    {
        // A second name for the file may lead outside the picture folder.
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() > 1 {
            return Err("the file has more than one hard link".into());
        }
    }
    if meta.len() > max as u64 {
        return Err(format!("the file is over {max} bytes"));
    }
    read_limited(file, max)
}

#[cfg(not(unix))]
fn read_confined(dir: &Path, rel: &Path, max: usize) -> std::result::Result<Vec<u8>, String> {
    let base = std::fs::canonicalize(dir).map_err(|e| format!("the picture folder: {e}"))?;
    let full = std::fs::canonicalize(base.join(rel)).map_err(|e| e.to_string())?;
    if !full.starts_with(&base) {
        return Err("the path leaves the picture folder".into());
    }
    let f = std::fs::File::open(&full).map_err(|e| e.to_string())?;
    if !f.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("not a regular file".into());
    }
    read_limited(f, max)
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// A picture part added to the output.
pub(crate) struct Media {
    pub name: String,
    pub data: Arc<[u8]>,
}

/// The pictures of one fill: parsed once, stored once, related from each part that shows them.
#[derive(Default)]
pub(crate) struct Store {
    pub media: Vec<Media>,
    cache: HashMap<String, (Image, usize)>,
    by_len: HashMap<usize, Vec<usize>>,
    /// Relationships added: rels part -> [(rId, target relative to the part's folder)].
    pub rels: HashMap<String, Vec<(String, String)>>,
    rel_of: HashMap<(String, usize), String>,
    total: usize,
    /// Names and ids the template already uses (a file that was filled before has pictures of ours).
    taken_media: std::collections::HashSet<String>,
    taken_rids: HashMap<String, std::collections::HashSet<String>>,
}

const MAX_TOTAL: usize = 200 * 1024 * 1024;

impl Store {
    /// Remember the part names and relationship ids already in the file, so new ones never collide.
    pub fn reserve(&mut self, names: impl Iterator<Item = String>, rels: &[(String, Vec<u8>)]) {
        self.taken_media.extend(names);
        for (part, bytes) in rels {
            let text = String::from_utf8_lossy(bytes);
            let set = self.taken_rids.entry(part.clone()).or_default();
            for chunk in text.split(" Id=\"").skip(1) {
                if let Some(id) = chunk.split('"').next() {
                    set.insert(id.to_string());
                }
            }
        }
    }

    /// The picture for `spec`, with its media index.
    pub fn get(&mut self, access: &ImageAccess, spec: &str) -> Result<(Image, usize)> {
        if let Some((i, m)) = self.cache.get(spec) {
            return Ok((i.clone(), *m));
        }
        let bytes = access
            .resolve(spec)
            .map_err(|e| invalid(format!("picture \"{}\": {e}", super::syntax::snippet(spec))))?;
        let img = Image::from_bytes(bytes.to_vec()).map_err(|e| {
            invalid(format!(
                "picture \"{}\" is not a PNG, JPEG, GIF or BMP picture ({e})",
                super::syntax::snippet(spec)
            ))
        })?;
        let pixels = u64::from(img.width_px()).saturating_mul(u64::from(img.height_px()));
        if pixels > access.max_pixels {
            return Err(invalid(format!(
                "picture \"{}\" is {} x {} pixels, over the limit of {} pixels",
                super::syntax::snippet(spec),
                img.width_px(),
                img.height_px(),
                access.max_pixels
            )));
        }
        self.total += bytes.len();
        if self.total > access.max_total_bytes {
            return Err(crate::Error::TooLarge(format!(
                "The pictures of one document are over {} bytes together",
                access.max_total_bytes
            )));
        }
        // The same bytes are stored once.
        let mut found = None;
        if let Some(c) = self.by_len.get(&bytes.len()) {
            found = c
                .iter()
                .copied()
                .find(|&i| self.media.get(i).is_some_and(|m| *m.data == *bytes));
        }
        let idx = match found {
            Some(i) => i,
            None => {
                let i = self.media.len();
                if i >= access.max_pictures {
                    return Err(crate::Error::TooLarge(format!(
                        "The document would have more than {} different pictures",
                        access.max_pictures
                    )));
                }
                let ext = img.format().ext();
                let mut n = i + 1;
                let name = loop {
                    let c = format!("word/media/fetlar{n}.{ext}");
                    // Also free of the other extensions: the relationship target is the file name.
                    if !self.taken_media.contains(&c) {
                        break c;
                    }
                    n += 1;
                };
                self.taken_media.insert(name.clone());
                self.media.push(Media {
                    name,
                    data: bytes.clone(),
                });
                self.by_len.entry(bytes.len()).or_default().push(i);
                i
            }
        };
        self.cache.insert(spec.to_string(), (img.clone(), idx));
        Ok((img, idx))
    }

    /// The relationship id by which `rels_part` (such as `word/_rels/document.xml.rels`) reaches the picture.
    pub fn rel_id(&mut self, rels_part: &str, media: usize) -> String {
        if let Some(r) = self.rel_of.get(&(rels_part.to_string(), media)) {
            return r.clone();
        }
        let taken = self.taken_rids.entry(rels_part.to_string()).or_default();
        let entry = self.rels.entry(rels_part.to_string()).or_default();
        let mut n = entry.len() + 1;
        while taken.contains(&format!("rIdFetlar{n}")) {
            n += 1;
        }
        let rid = format!("rIdFetlar{n}");
        taken.insert(rid.clone());
        let target = self
            .media
            .get(media)
            .map(|m| format!("media/{}", m.name.rsplit('/').next().unwrap_or("")))
            .unwrap_or_default();
        entry.push((rid.clone(), target));
        self.rel_of
            .insert((rels_part.to_string(), media), rid.clone());
        rid
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn base64_decodes() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64("aGVsbG8").unwrap(), b"hello");
        assert!(base64("a$b").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed_and_size_is_enforced_when_reading() {
        let root = std::env::temp_dir().join(format!("fetlar-img-{}", std::process::id()));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let base = root.join("base");
        let outside = root.join("outside");
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.png"), b"secret").unwrap();
        std::fs::write(base.join("sub/ok.png"), b"fine").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.png"), base.join("link.png")).unwrap();
        std::os::unix::fs::symlink(&outside, base.join("dirlink")).unwrap();
        std::fs::write(base.join("big.png"), vec![0u8; 100]).unwrap();
        let a = ImageAccess::new().dir(&base).max_bytes(50);
        assert_eq!(&*a.resolve("sub/ok.png").unwrap(), b"fine");
        assert!(a.resolve("link.png").unwrap_err().contains("link"));
        assert!(a
            .resolve("dirlink/secret.png")
            .unwrap_err()
            .contains("link"));
        assert!(a.resolve("big.png").unwrap_err().contains("over"));
        assert!(a.resolve("sub").is_err());
        std::fs::hard_link(outside.join("secret.png"), base.join("hard.png")).unwrap();
        assert!(a.resolve("hard.png").unwrap_err().contains("hard link"));
        // The cap holds at read time, whatever the file said it was.
        assert!(read_limited(std::io::repeat(1), 10)
            .unwrap_err()
            .contains("over"));
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap(), b"abc");
    }

    #[test]
    fn paths_stay_in_the_folder() {
        let a = ImageAccess::new().dir(std::env::temp_dir());
        for bad in [
            "../x.png",
            "/etc/passwd",
            "a/../../b.png",
            "C:\\x.png",
            "file:///x",
            "http://x/y.png",
        ] {
            assert!(a.resolve(bad).is_err(), "{bad}");
        }
        assert!(ImageAccess::new().resolve("x.png").is_err());
    }
}
