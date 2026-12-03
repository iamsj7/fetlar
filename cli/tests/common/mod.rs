//! Shared test helpers.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::PathBuf;

/// A folder in the system temporary folder that is deleted when this value is
/// dropped, including when the test panics.
pub struct TempDir(PathBuf);

impl TempDir {
    /// A fresh, empty folder at `path` (anything already there is removed first).
    pub fn at(path: PathBuf) -> TempDir {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp folder");
        TempDir(path)
    }

    /// Like `at`, with the path resolved (macOS /var is a link to /private/var).
    pub fn resolved(path: PathBuf) -> TempDir {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp folder");
        TempDir(std::fs::canonicalize(&path).expect("canonicalize"))
    }
}

impl Deref for TempDir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A minimal valid TrueType file (head, name and OS/2 tables, no outlines) for tests that embed fonts.
pub fn test_font(family: &str, sub: &str, fs_type: u16, bold: bool, italic: bool) -> Vec<u8> {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let recs = [(1u16, utf16(family)), (2, utf16(sub))];
    let mut name = vec![0, 0, 0, recs.len() as u8, 0, (6 + 12 * recs.len()) as u8];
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
    head[44..46].copy_from_slice(&(u16::from(bold) | (u16::from(italic) << 1)).to_be_bytes());
    let mut os2 = vec![0u8; 78];
    os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
    os2[62..64].copy_from_slice(&(u16::from(italic) | (u16::from(bold) << 5)).to_be_bytes());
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

/// Stop a server the way AI tools do: SIGTERM first (so it can tidy up), then a kill if it does not end.
pub fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
