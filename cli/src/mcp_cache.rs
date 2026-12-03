//! A private cache of rendered `read_office_file` output, so that following `offset` through a big file
//! does not read and render it again for every page.
//!
//! Every tool call runs in a child process, so the cache is a set of files. The server makes one folder per
//! session inside a per-user folder of the temporary directory (mode 0700, owned by the user, never a
//! symlink), hands its name to each child in [`DIR_ENV`] and removes it when it exits (a folder left by a
//! crashed server is removed by the next server). Entries are files with mode 0600, one of [`SLOTS`] names chosen by the
//! SHA-256 of their key; the whole key is stored in the file and compared on every read, so one path's text can never be
//! served for another. The key holds the canonical path, the file's size, modified time, change time and
//! inode, and every option that changes the output; the file is looked at again on every call, so a changed
//! file is a miss. All entries together are capped ([`CAP`]); the least recently used go first. Unix only.

use std::path::{Path, PathBuf};

/// Environment variable the server sets for its children: the folder of this session's entries.
pub(crate) const DIR_ENV: &str = "FETLAR_MCP_INTERNAL_CACHE_DIR";
/// Largest total size of all entries, in bytes.
const CAP: u64 = 512 * 1024 * 1024;
/// One index entry (a character number and the byte it starts at) for about this many bytes of text.
const STRIDE: usize = 64 * 1024;
const MAGIC: &[u8; 8] = b"FTLCACH1";
/// An entry lives in one of this many files (`NN.ftc`, chosen by the hash of its key), so that the server can
/// remove them all from a signal handler, which can only unlink names it knows. A key that lands in a used
/// slot replaces what was there.
const SLOTS: usize = 32;

/// What identifies one rendered output.
pub(crate) struct Key {
    text: String,
}

impl Key {
    /// Whether both name the same file in the same state with the same options.
    pub(crate) fn same(&self, other: &Key) -> bool {
        self.text == other.text
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::sync::OnceLock;

    static SESSION: OnceLock<Option<PathBuf>> = OnceLock::new();

    fn uid() -> u32 {
        // SAFETY: geteuid has no arguments and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// `dir` exists, is a real folder (not a link), is ours and closed to everyone else.
    fn private(dir: &Path) -> bool {
        match std::fs::symlink_metadata(dir) {
            Ok(m) => m.is_dir() && m.uid() == uid() && m.mode() & 0o077 == 0,
            Err(_) => false,
        }
    }

    fn make_private(dir: &Path) -> bool {
        let mut b = std::fs::DirBuilder::new();
        b.mode(0o700);
        let _ = b.create(dir);
        if let Ok(m) = std::fs::symlink_metadata(dir) {
            if m.is_dir() && m.uid() == uid() && m.mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        private(dir)
    }

    fn alive(pid: u32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn user_dir() -> PathBuf {
        std::env::temp_dir().join(format!("fetlar-mcp-cache-{}", uid()))
    }

    /// The server: make this session's folder and remove those of servers that are gone.
    pub(crate) fn session_init() {
        let dir = SESSION.get_or_init(|| {
            let user = user_dir();
            if !make_private(&user) {
                return None;
            }
            if let Ok(rd) = std::fs::read_dir(&user) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let pid = name.split('-').next().and_then(|p| p.parse::<u32>().ok());
                    if pid.is_some_and(|p| p != std::process::id() && !alive(p))
                        && e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())
                    {
                        let _ = std::fs::remove_dir_all(e.path());
                    }
                }
            }
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = user.join(format!("{}-{nanos}", std::process::id()));
            let ok = make_private(&dir);
            if ok {
                prepare_cleanup(&dir);
            }
            ok.then_some(dir)
        });
        let _ = dir;
    }

    pub(crate) fn session_dir() -> Option<PathBuf> {
        SESSION.get().cloned().flatten()
    }

    pub(crate) fn session_cleanup() {
        if let Some(dir) = session_dir() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// The child: the folder the server named, when it is a private folder of ours.
    fn child_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(std::env::var_os(DIR_ENV)?);
        (dir.is_absolute() && private(&dir)).then_some(dir)
    }

    pub(crate) fn key(path: &Path, options: &str) -> Option<Key> {
        let canon = std::fs::canonicalize(path).ok()?;
        let m = std::fs::metadata(&canon).ok()?;
        if !m.is_file() {
            return None;
        }
        Some(Key {
            text: format!(
                "{}\n{}\n{}.{}\n{}.{}\n{}\n{options}",
                canon.display(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                m.ino()
            ),
        })
    }

    fn slot_of(key: &Key) -> usize {
        let h = Sha256::digest(key.text.as_bytes());
        h.first().map_or(0, |b| usize::from(*b) % SLOTS)
    }

    fn entry_path(dir: &Path, key: &Key) -> PathBuf {
        dir.join(format!("{:02}.ftc", slot_of(key)))
    }

    static CLEAN_C: OnceLock<Vec<std::ffi::CString>> = OnceLock::new();

    /// Called from the server's signal handler: unlink every possible entry and the session folder. Only
    /// `unlink` and `rmdir` are used (async-signal-safe); the names were made before.
    pub(crate) fn signal_cleanup() {
        if let Some(paths) = CLEAN_C.get() {
            for p in paths {
                // SAFETY: unlink and rmdir are async-signal-safe and the strings live for the process.
                unsafe {
                    libc::unlink(p.as_ptr());
                }
            }
            if let Some(dir) = paths.last() {
                // SAFETY: as above.
                unsafe {
                    libc::rmdir(dir.as_ptr());
                }
            }
        }
    }

    fn prepare_cleanup(dir: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let mut v = Vec::with_capacity(2 * SLOTS + 1);
        for i in 0..SLOTS {
            for name in [format!("{i:02}.ftc"), format!("t{i:02}")] {
                if let Ok(c) = std::ffi::CString::new(dir.join(name).as_os_str().as_bytes()) {
                    v.push(c);
                }
            }
        }
        if let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) {
            v.push(c);
            let _ = CLEAN_C.set(v);
        }
    }

    fn u64_at(r: &mut impl Read) -> Option<u64> {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).ok()?;
        Some(u64::from_le_bytes(b))
    }

    /// An open entry: `chars` gives characters `[start, end)` of the cached text; `total` is how many there are.
    pub(crate) struct Entry {
        file: std::fs::File,
        total: usize,
        /// (character number, byte offset in the text) of every index point, in order.
        idx: Vec<(u64, u64)>,
        text_at: u64,
        text_len: u64,
    }

    impl Entry {
        pub(crate) fn total(&self) -> usize {
            self.total
        }

        pub(crate) fn chars(&mut self, start: usize, end: usize) -> Option<String> {
            if start >= end || end > self.total {
                return Some(String::new());
            }
            // The last point at or before `start`, and the first one after `end`.
            let first = self
                .idx
                .partition_point(|p| p.0 <= start as u64)
                .checked_sub(1)?;
            let last = self.idx.partition_point(|p| p.0 <= end as u64);
            let (c0, lo) = *self.idx.get(first)?;
            let hi = self.idx.get(last).map_or(self.text_len, |p| p.1);
            if hi < lo || hi > self.text_len {
                return None;
            }
            self.file.seek(SeekFrom::Start(self.text_at + lo)).ok()?;
            let mut buf = vec![0u8; (hi - lo) as usize];
            self.file.read_exact(&mut buf).ok()?;
            let s = String::from_utf8(buf).ok()?;
            Some(
                s.chars()
                    .skip(start - usize::try_from(c0).ok()?)
                    .take(end - start)
                    .collect(),
            )
        }
    }

    pub(crate) fn open(key: &Key) -> Option<Entry> {
        let dir = child_dir()?;
        let path = entry_path(&dir, key);
        let mut file = std::fs::File::open(&path).ok()?;
        let mut rd = std::io::BufReader::new(&mut file);
        let mut magic = [0u8; 8];
        rd.read_exact(&mut magic).ok()?;
        if &magic != MAGIC {
            return None;
        }
        let klen = u64_at(&mut rd)? as usize;
        if klen != key.text.len() {
            return None;
        }
        let mut k = vec![0u8; klen];
        rd.read_exact(&mut k).ok()?;
        if k != key.text.as_bytes() {
            return None;
        }
        let total = u64_at(&mut rd)? as usize;
        let n = u64_at(&mut rd)? as usize;
        if n == 0 || n > (1 << 24) {
            return None;
        }
        let mut idx: Vec<(u64, u64)> = Vec::with_capacity(n);
        for _ in 0..n {
            let p = (u64_at(&mut rd)?, u64_at(&mut rd)?);
            if idx.last().is_some_and(|l| l.0 > p.0 || l.1 > p.1) {
                return None;
            }
            idx.push(p);
        }
        let text_len = u64_at(&mut rd)?;
        let text_at = 8 + 8 + klen as u64 + 8 + 8 + 16 * n as u64 + 8;
        drop(rd);
        if file.metadata().ok()?.len() != text_at + text_len {
            return None;
        }
        let _ = file.set_modified(std::time::SystemTime::now());
        Some(Entry {
            file,
            total,
            idx,
            text_at,
            text_len,
        })
    }

    /// Entries of every session, oldest use first, with their sizes.
    fn entries(user: &Path) -> Vec<(std::time::SystemTime, u64, PathBuf)> {
        let mut v = Vec::new();
        let Ok(rd) = std::fs::read_dir(user) else {
            return v;
        };
        for d in rd.flatten() {
            if !d.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
                continue;
            }
            let Ok(files) = std::fs::read_dir(d.path()) else {
                continue;
            };
            for f in files.flatten() {
                if let Ok(m) = f.metadata() {
                    if m.is_file() {
                        v.push((
                            m.modified().unwrap_or(std::time::UNIX_EPOCH),
                            m.len(),
                            f.path(),
                        ));
                    }
                }
            }
        }
        v.sort_by_key(|e| e.0);
        v
    }

    /// Keep `text` for the next call. Never fails the call: any problem just means no entry.
    pub(crate) fn store(key: &Key, text: &str, total: usize) {
        let Some(dir) = child_dir() else { return };
        let need =
            text.len() as u64 + 64 + key.text.len() as u64 + 8 * total.div_ceil(STRIDE) as u64;
        if need > CAP {
            return;
        }
        if let Some(user) = dir.parent() {
            let all = entries(user);
            let mut used: u64 = all.iter().map(|e| e.1).sum();
            let mut i = 0;
            while used + need > CAP && i < all.len() {
                let (_, len, p) = all[i].clone();
                if std::fs::remove_file(&p).is_ok() {
                    used = used.saturating_sub(len);
                }
                i += 1;
            }
            if used + need > CAP {
                return;
            }
        }
        // An index point about every STRIDE bytes, at the start of a character.
        let bytes = text.as_bytes();
        let mut idx: Vec<(u64, u64)> = Vec::with_capacity(bytes.len() / STRIDE + 1);
        let (mut at, mut chars) = (0usize, 0u64);
        loop {
            idx.push((chars, at as u64));
            let mut next = at + STRIDE;
            while bytes.get(next).is_some_and(|b| (b & 0xC0) == 0x80) {
                next += 1;
            }
            let Some(seg) = bytes.get(at..next.min(bytes.len())) else {
                return;
            };
            chars += seg.iter().filter(|b| (**b & 0xC0) != 0x80).count() as u64;
            at = next;
            if at >= bytes.len() {
                break;
            }
        }
        if chars != total as u64 {
            return;
        }
        let final_path = entry_path(&dir, key);
        let tmp = dir.join(format!("t{:02}", slot_of(key)));
        let written = (|| -> std::io::Result<()> {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
            w.write_all(MAGIC)?;
            w.write_all(&(key.text.len() as u64).to_le_bytes())?;
            w.write_all(key.text.as_bytes())?;
            w.write_all(&(total as u64).to_le_bytes())?;
            w.write_all(&(idx.len() as u64).to_le_bytes())?;
            for (c, b) in &idx {
                w.write_all(&c.to_le_bytes())?;
                w.write_all(&b.to_le_bytes())?;
            }
            w.write_all(&(text.len() as u64).to_le_bytes())?;
            w.write_all(text.as_bytes())?;
            w.flush()
        })();
        if written.is_ok() && std::fs::rename(&tmp, &final_path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub(crate) fn session_init() {}
    pub(crate) fn session_dir() -> Option<PathBuf> {
        None
    }
    pub(crate) fn session_cleanup() {}
    pub(crate) fn signal_cleanup() {}
    pub(crate) fn key(_: &Path, _: &str) -> Option<Key> {
        None
    }
    pub(crate) struct Entry;
    impl Entry {
        pub(crate) fn total(&self) -> usize {
            0
        }
        pub(crate) fn chars(&mut self, _: usize, _: usize) -> Option<String> {
            None
        }
    }
    pub(crate) fn open(_: &Key) -> Option<Entry> {
        None
    }
    pub(crate) fn store(_: &Key, _: &str, _: usize) {}
}

pub(crate) use imp::{
    key, open, session_cleanup, session_dir, session_init, signal_cleanup, store,
};

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Windows of a stored text of mixed one- to four-byte characters, across index points, are the same as
    /// slicing the text in memory.
    #[test]
    fn windows_of_a_stored_text_match_the_text() {
        let base = std::env::temp_dir().join(format!("fetlar-cache-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        // SAFETY (edition 2021 has no unsafe set_var): only this test sets the variable.
        std::env::set_var(DIR_ENV, &base);
        let mut text = String::new();
        let mut i = 0u32;
        while text.len() < 400_000 {
            text.push_str(match i % 5 {
                0 => "plain ascii ",
                1 => "مرحبا بالعالم ",
                2 => "日本語のテキスト ",
                3 => "😀😃 ",
                _ => "café naïve ",
            });
            i += 1;
        }
        let total = text.chars().count();
        let f = base.join("file.txt");
        std::fs::write(&f, &text).unwrap();
        let k = key(&f, "opts").unwrap();
        store(&k, &text, total);
        let mut e = open(&k).expect("stored");
        assert_eq!(e.total(), total);
        let chars: Vec<char> = text.chars().collect();
        for (a, b) in [
            (0, 10),
            (0, total),
            (total - 5, total),
            (65_530, 65_540),
            (60_000, 140_000),
            (131_000, 131_100),
            (total / 2, total / 2 + 1),
        ] {
            let want: String = chars[a..b].iter().collect();
            assert_eq!(e.chars(a, b).unwrap(), want, "{a}..{b}");
        }
        // Another key never reads this entry.
        let other = key(&f, "other options").unwrap();
        assert!(open(&other).is_none() || other.same(&k));
        let _ = std::fs::remove_dir_all(&base);
    }
}
