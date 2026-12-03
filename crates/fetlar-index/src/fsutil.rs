use crate::error::{io, Result};
use std::path::Path;

/// Write a file so a reader never sees half of it: write a sibling, then rename it over the target.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp-write");
    std::fs::write(&tmp, data).map_err(|e| io(tmp.display(), &e))?;
    std::fs::rename(&tmp, path).map_err(|e| io(path.display(), &e))
}

/// Like [`write_atomic`], and the file is readable by its owner only (0600 on Unix). The sibling has a
/// name of its own so two writers do not share it.
pub(crate) fn write_atomic_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts
        .open(&tmp)
        .and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(tmp.display(), &e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(path.display(), &e)
    })
}
