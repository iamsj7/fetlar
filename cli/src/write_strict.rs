//! Output without following a single symbolic link, for the MCP server (Unix).
//!
//! `fetlar write` resolves symbolic links and names the output by path, which a program that raced it could
//! turn against the caller. The MCP tool writes on behalf of a model, so there the folder is held open as a
//! file descriptor reached from an allowed root with `O_NOFOLLOW` at every step, the temporary file is
//! created in it with `O_EXCL | O_NOFOLLOW`, and the result is put in place with a rename that never follows
//! the final name (and, without `overwrite`, never replaces anything).

use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;

pub struct Spec {
    dir: OwnedFd,
    name: OsString,
    overwrite: bool,
}

static SPEC: OnceLock<Spec> = OnceLock::new();

/// A temporary file created in the held folder.
pub struct Tmp {
    pub name: OsString,
}

fn c(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::other("a name has a NUL character"))
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// The folder `root/rel`, reached one component at a time without following symbolic links.
pub fn open_dir(root: &Path, rel: &Path) -> io::Result<OwnedFd> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = check(unsafe { libc::open(c(root.as_os_str())?.as_ptr(), flags) })?;
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let mut cur = unsafe { OwnedFd::from_raw_fd(fd) };
    for comp in rel.components() {
        let std::path::Component::Normal(n) = comp else {
            return Err(io::Error::other("unexpected path component"));
        };
        let fd = check(unsafe { libc::openat(cur.as_raw_fd(), c(n)?.as_ptr(), flags) })?;
        // SAFETY: as above.
        cur = unsafe { OwnedFd::from_raw_fd(fd) };
    }
    Ok(cur)
}

/// (device, inode) of an open folder.
pub fn identity(fd: &OwnedFd) -> io::Result<(u64, u64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe { libc::fstat(fd.as_raw_fd(), &mut st) })?;
    Ok((st.st_dev as u64, st.st_ino as u64))
}

/// Make the output of this process go to `name` in `dir`.
pub fn install(dir: OwnedFd, name: OsString, overwrite: bool) {
    let _ = SPEC.set(Spec {
        dir,
        name,
        overwrite,
    });
}

pub fn active() -> Option<&'static Spec> {
    SPEC.get()
}

impl Spec {
    pub fn dir_fd(&self) -> RawFd {
        self.dir.as_raw_fd()
    }

    /// The type and permission bits of the final name, without following it; `None` if it is absent.
    fn existing(&self) -> io::Result<Option<libc::mode_t>> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::fstatat(
                self.dir.as_raw_fd(),
                c(&self.name)?.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if r < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(e)
            };
        }
        if st.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(io::Error::other(
                "the output name is not a regular file (a link, device or folder); refusing to write to it",
            ));
        }
        Ok(Some(st.st_mode & 0o7777))
    }

    pub fn create(&self) -> io::Result<(File, Tmp)> {
        let existing = self.existing()?;
        if existing.is_some() && !self.overwrite {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the file already exists",
            ));
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for attempt in 0..16u32 {
            let mut name = OsString::from(".");
            name.push(&self.name);
            name.push(format!(
                ".{}-{:x}.tmp",
                std::process::id(),
                nanos.wrapping_add(attempt)
            ));
            let flags =
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let fd = unsafe {
                libc::openat(
                    self.dir.as_raw_fd(),
                    c(&name)?.as_ptr(),
                    flags,
                    0o666 as libc::c_uint,
                )
            };
            if fd < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(e);
            }
            // SAFETY: a new descriptor that nothing else owns.
            let f = unsafe { File::from_raw_fd(fd) };
            if let Some(mode) = existing {
                check(unsafe { libc::fchmod(f.as_raw_fd(), mode) })?;
            }
            return Ok((f, Tmp { name }));
        }
        Err(io::Error::other("could not create a temporary file"))
    }

    /// Put the temporary file in place. Without `overwrite` nothing is replaced, even by a file that
    /// appeared after the check; a final name that became a link is replaced as a link, never followed.
    pub fn commit(&self, tmp: &Tmp) -> io::Result<()> {
        let dir = self.dir.as_raw_fd();
        let from = c(&tmp.name)?;
        let to = c(&self.name)?;
        if self.overwrite {
            self.existing()?;
            check(unsafe { libc::renameat(dir, from.as_ptr(), dir, to.as_ptr()) })?;
        } else {
            self.rename_no_replace(&from, &to)?;
        }
        crate::mcp_write::COMMITTED.store(true, Ordering::SeqCst);
        // Best effort: make the rename durable.
        unsafe { libc::fsync(dir) };
        Ok(())
    }

    fn rename_no_replace(&self, from: &CString, to: &CString) -> io::Result<()> {
        let dir = self.dir.as_raw_fd();
        #[cfg(target_os = "macos")]
        {
            let r = unsafe {
                libc::renameatx_np(dir, from.as_ptr(), dir, to.as_ptr(), libc::RENAME_EXCL)
            };
            if r == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
                return Err(e);
            }
        }
        #[cfg(target_os = "linux")]
        {
            let r = unsafe {
                libc::syscall(
                    libc::SYS_renameat2,
                    dir,
                    from.as_ptr(),
                    dir,
                    to.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            if r == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if !matches!(
                e.raw_os_error(),
                Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP)
            ) {
                return Err(e);
            }
        }
        // link() fails if the name exists; then the temporary name is removed.
        check(unsafe { libc::linkat(dir, from.as_ptr(), dir, to.as_ptr(), 0) })?;
        unsafe { libc::unlinkat(dir, from.as_ptr(), 0) };
        Ok(())
    }

    pub fn discard(&self, tmp: &Tmp) {
        if let Ok(n) = c(&tmp.name) {
            unsafe { libc::unlinkat(self.dir.as_raw_fd(), n.as_ptr(), 0) };
        }
    }
}
