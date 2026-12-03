//! `fetlar update`: replace this program with the latest (or a chosen) published version.
//!
//! This is the only place in Fetlar that talks to the network, and only when the user runs it. Nothing
//! checks for updates in the background, at start-up, or from the MCP server.

use clap::Parser;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// Where downloads live (the same default as install.sh).
const DEFAULT_BASE: &str = "https://fetlar.dev/dl";
/// Environment variable: use another download base (a mirror, or a local server for tests).
const BASE_ENV: &str = "FETLAR_DL_BASE";
/// Oldest version `fetlar update` installs: 0.5.3 is the first public and the first signed release.
const MIN_VERSION: Version = Version(0, 5, 3);
/// Largest download or unpacked program accepted.
const MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Largest text file (latest.json, SHA256SUMS) accepted.
const MAX_TEXT: u64 = 1024 * 1024;
const MAX_REDIRECTS: u32 = 5;
/// Fetlar's release signing key (minisign public key, base64). Release checksums are signed offline with the
/// matching secret key; verify by hand with `minisign -Vm SHA256SUMS -x SHA256SUMS.sig -P <this key>`.
const RELEASE_PUBKEY: &str = "RWRxNSKFydwfQgglI2+/8tk7KUu9AAOHy8ZKHOtiqZEuTW90hL4R1blO";
const NOT_SIGNED: &str = "this download is not signed by Fetlar; nothing was changed.";
const INSTALL_HINT: &str = "curl -fsSL https://fetlar.dev/install.sh | sh";

/// Update Fetlar to the latest version, or to one you choose.
///
/// Downloads the build for this system from fetlar.dev, checks its size and SHA-256 checksum against both
/// latest.json and the version's SHA256SUMS, unpacks it next to this program, runs it once to confirm
/// its version, and only then replaces this program. Any failure leaves the current program untouched.
///
/// Privacy: Fetlar never checks for updates by itself. It contacts the network only when you run
/// `fetlar update`; the MCP server (`fetlar mcp`) never does. FETLAR_DL_BASE changes the download
/// address (https only, or http on localhost).
///
/// If this program is in a folder you cannot write to, nothing is changed and the command to install a copy
/// you own is printed. It never uses sudo.
#[derive(Parser)]
#[command(
    name = "fetlar update",
    after_help = "Exit codes: 0 up to date or updated, 10 (with --check) an update is available, 1 error (no network, no build for this system, checksum mismatch, folder not writable)."
)]
struct Args {
    /// Only say whether a newer version exists; change nothing
    #[arg(long, conflicts_with_all = ["version", "force"])]
    check: bool,

    /// Install this exact version (0.5.3 or newer) instead of the latest; an older one than you have needs --force
    #[arg(long, value_name = "X.Y.Z")]
    version: Option<String>,

    /// Allow installing an older version, or reinstalling the same one
    #[arg(long)]
    force: bool,

    /// Replace this file instead of the running program (for tests)
    #[cfg(feature = "test-hooks")]
    #[arg(long, value_name = "PATH", hide = true)]
    target_path: Option<PathBuf>,

    /// Trust this minisign public key instead of Fetlar's release key (for tests)
    #[cfg(feature = "test-hooks")]
    #[arg(long, value_name = "KEY", hide = true)]
    test_pubkey: Option<String>,
}

impl Args {
    #[cfg(feature = "test-hooks")]
    fn target_override(&self) -> Option<PathBuf> {
        self.target_path.clone()
    }
    #[cfg(not(feature = "test-hooks"))]
    fn target_override(&self) -> Option<PathBuf> {
        None
    }
    #[cfg(feature = "test-hooks")]
    fn key_override(&self) -> Option<&str> {
        self.test_pubkey.as_deref()
    }
    #[cfg(not(feature = "test-hooks"))]
    fn key_override(&self) -> Option<&str> {
        None
    }
}

/// What to do for the wanted version: install it, say nothing is needed, or refuse (with the reason).
#[derive(Debug, PartialEq)]
enum Plan {
    Install,
    UpToDate,
    Refuse(String),
}

fn plan(current: Version, wanted: Version, pinned: bool, force: bool) -> Plan {
    let floor = || {
        Plan::Refuse(format!(
            "Fetlar updates start at {MIN_VERSION}; {wanted} cannot be installed with `fetlar update`."
        ))
    };
    if pinned && wanted < MIN_VERSION {
        return floor();
    }
    if wanted == current && !force {
        return Plan::UpToDate;
    }
    if wanted < current && !force {
        return if pinned {
            Plan::Refuse(format!(
                "Fetlar {wanted} is older than the {current} you have. Add --force to install it anyway."
            ))
        } else {
            Plan::UpToDate
        };
    }
    if wanted < MIN_VERSION {
        return floor();
    }
    Plan::Install
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Version(u64, u64, u64);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// "1.2.3": three plain numbers, nothing else.
fn parse_version(s: &str) -> Option<Version> {
    let mut it = s.trim().split('.');
    let mut n = || {
        let p = it.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<u64>().ok()
    };
    let v = Version(n()?, n()?, n()?);
    it.next().is_none().then_some(v)
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    #[serde(default)]
    files: Vec<LatestFile>,
}

#[derive(Deserialize)]
struct LatestFile {
    #[serde(default)]
    platform: String,
    file: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
}

/// The release targets that can run here, best first, with the platform names latest.json uses.
fn candidates(os: &str, arch: &str, rosetta: bool) -> Vec<(&'static str, &'static str)> {
    let arm = arch == "aarch64" || arch == "arm64" || (os == "macos" && rosetta);
    match (os, arm) {
        ("macos", true) => vec![("aarch64-apple-darwin", "macos-arm64")],
        ("macos", false) => vec![("x86_64-apple-darwin", "macos-x64")],
        ("linux", true) => vec![
            ("aarch64-unknown-linux-musl", "linux-arm64"),
            ("aarch64-unknown-linux-gnu", "linux-arm64"),
        ],
        ("linux", false) => vec![
            ("x86_64-unknown-linux-musl", "linux-x64"),
            ("x86_64-unknown-linux-gnu", "linux-x64"),
        ],
        ("windows", true) => vec![("aarch64-pc-windows-msvc", "windows-arm64")],
        ("windows", false) => vec![("x86_64-pc-windows-msvc", "windows-x64")],
        _ => vec![],
    }
}

/// Whether this process is an Intel build running on an Apple Silicon Mac (Rosetta 2).
fn translated() -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut val: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        // SAFETY: a valid NUL-terminated name and a buffer of the length passed.
        let rc = unsafe {
            libc::sysctlbyname(
                c"sysctl.proc_translated".as_ptr(),
                (&mut val as *mut libc::c_int).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        rc == 0 && val == 1
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn archive_ext(os: &str) -> &'static str {
    if os == "windows" {
        "zip"
    } else {
        "tar.gz"
    }
}

fn archive_name(v: Version, target: &str, os: &str) -> String {
    format!("fetlar-v{v}-{target}.{}", archive_ext(os))
}

/// Lines of "<sha256>  <file>" (a `*` before the name marks binary mode and is ignored).
fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let (hash, rest) = l.trim().split_once(char::is_whitespace)?;
            let file = rest.trim_start().trim_start_matches('*');
            let ok = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
            (ok && !file.is_empty()).then(|| (hash.to_ascii_lowercase(), file.to_string()))
        })
        .collect()
}

/// Scheme, host (lower case) and the rest of the URL; refuses user names and anything that is not
/// https (http only for localhost and 127.0.0.1).
fn split_url(url: &str) -> Result<(&str, String, &str), String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("{url} is not an address Fetlar can use"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err(format!("{url} is not an address Fetlar can use"));
    }
    let host = authority.to_ascii_lowercase();
    let name = host.rsplit_once(':').map_or(host.as_str(), |(h, _)| h);
    let loopback = name == "127.0.0.1" || name == "localhost";
    match scheme {
        "https" => {}
        "http" if loopback => {}
        _ => return Err(format!("{url}: only https addresses are allowed")),
    }
    Ok((if scheme == "https" { "https" } else { "http" }, host, tail))
}

fn is_loopback(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    name == "127.0.0.1" || name == "localhost"
}

fn dl_base() -> Result<String, String> {
    let base = match std::env::var(BASE_ENV) {
        Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
        _ => DEFAULT_BASE.to_string(),
    };
    split_url(&base).map_err(|e| format!("{BASE_ENV}: {e}"))?;
    Ok(base)
}

fn agent(loopback: bool) -> ureq::Agent {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let mut b = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(concat!("fetlar/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(600)))
        .tls_config(tls);
    if loopback {
        b = b.proxy(None);
    }
    b.build().new_agent()
}

fn net_error(url: &str, e: ureq::Error) -> String {
    let host = split_url(url).map(|(_, h, _)| h).unwrap_or_default();
    match e {
        ureq::Error::Timeout(_) => {
            format!("timed out talking to {host}. Check your connection and try again.")
        }
        ureq::Error::Io(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
            format!("could not reach {host}. Are you offline? Nothing was changed.")
        }
        other => format!("could not download from {host}: {other}"),
    }
}

/// GET with redirects followed by hand: only to https on the same host or fetlar.dev (http only between
/// loopback addresses).
fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut current = url.to_string();
    let (_, first_host, _) = split_url(&current)?;
    for _ in 0..=MAX_REDIRECTS {
        let (scheme, host, _) = split_url(&current)?;
        let resp = agent(is_loopback(&host))
            .get(&current)
            .call()
            .map_err(|e| net_error(&current, e))?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("the server sent a redirect without a destination")?
                .to_string();
            let next = if loc.contains("://") {
                loc
            } else if loc.starts_with('/') && !loc.starts_with("//") {
                format!("{scheme}://{host}{loc}")
            } else {
                return Err(format!("unexpected redirect to {loc}"));
            };
            let (nscheme, nhost, _) = split_url(&next)?;
            let same = nhost == first_host || nhost == "fetlar.dev";
            if !same || (nscheme == "http" && !is_loopback(&nhost)) {
                return Err(format!(
                    "the server redirected to {nhost}, which Fetlar does not follow. Nothing was changed."
                ));
            }
            current = next;
            continue;
        }
        if status == 404 {
            return Err(NOT_FOUND.to_string());
        }
        if !(200..300).contains(&status) {
            return Err(format!("the server answered {status} for {current}"));
        }
        return Ok(resp);
    }
    Err("too many redirects".to_string())
}

const NOT_FOUND: &str = "not found on the server";

fn get_text(url: &str) -> Result<String, String> {
    let mut resp = get(url)?;
    resp.body_mut()
        .with_config()
        .limit(MAX_TEXT)
        .read_to_string()
        .map_err(|e| net_error(url, e))
}

/// Download to `dest`, at most MAX_BYTES; returns the size and the SHA-256 (lower-case hex).
fn download(url: &str, dest: &Path) -> Result<(u64, String), String> {
    let mut resp = get(url)?;
    if let Some(len) = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
    {
        if len > MAX_BYTES {
            return Err("the download is larger than Fetlar accepts (200 MB)".to_string());
        }
    }
    let mut out = std::fs::File::create(dest)
        .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    let mut reader = resp.body_mut().as_reader().take(MAX_BYTES + 1);
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("the download was interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_BYTES {
            return Err("the download is larger than Fetlar accepts (200 MB)".to_string());
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok((total, hex(&hasher.finalize())))
}

/// Check a minisign signature (legacy "Ed" format: Ed25519 over the file itself) of `msg` against a
/// minisign public key. Also checks the trusted-comment (global) signature. Nothing is parsed from `msg`.
fn verify_minisig(msg: &[u8], sig_text: &str, pubkey: &str, want_comment: &str) -> Result<(), ()> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64.decode(pubkey.trim()).map_err(|_| ())?;
    if key.len() != 42 || &key[..2] != b"Ed" {
        return Err(());
    }
    let mut lines = sig_text.lines();
    let (c1, sig_line, c2, global_line) = (lines.next(), lines.next(), lines.next(), lines.next());
    let (c1, sig_line, c2, global_line) = (
        c1.ok_or(())?,
        sig_line.ok_or(())?,
        c2.ok_or(())?,
        global_line.ok_or(())?,
    );
    if !c1.starts_with("untrusted comment:") {
        return Err(());
    }
    let comment = c2.strip_prefix("trusted comment:").ok_or(())?;
    let comment = comment.strip_prefix(' ').unwrap_or(comment);
    if comment != want_comment {
        return Err(());
    }
    let sig = b64.decode(sig_line.trim()).map_err(|_| ())?;
    if sig.len() != 74 || &sig[..2] != b"Ed" || sig[2..10] != key[2..10] {
        return Err(());
    }
    let global = b64.decode(global_line.trim()).map_err(|_| ())?;
    let pk = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key[10..]);
    pk.verify(msg, &sig[10..]).map_err(|_| ())?;
    let mut signed = sig[10..].to_vec();
    signed.extend_from_slice(comment.as_bytes());
    pk.verify(&signed, &global).map_err(|_| ())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(not(windows))]
fn octal(field: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(field).ok()?;
    let s = s.trim_matches(|c: char| c == '\0' || c == ' ');
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

#[cfg(not(windows))]
fn cstr(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

#[cfg(not(windows))]
/// Find `wanted` in a gzip-compressed tar stream and write it to `dest` (at most MAX_BYTES).
fn untar_one<R: Read>(gz: R, wanted: &[&str], dest: &Path) -> Result<(), String> {
    let mut tar = flate2::read::GzDecoder::new(gz);
    let bad = |e: std::io::Error| format!("the archive is damaged: {e}");
    let mut header = [0u8; 512];
    let mut long_name: Option<String> = None;
    loop {
        match tar.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(bad(e)),
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size = octal(&header[124..136]).ok_or("the archive is damaged (bad entry size)")?;
        let kind = header[156];
        let mut name = cstr(&header[0..100]);
        if &header[257..262] == b"ustar" {
            let prefix = cstr(&header[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        let padded = size.div_ceil(512) * 512;
        match kind {
            // GNU long name: the data is the name of the next entry.
            b'L' if size <= 4096 => {
                let mut data = vec![0u8; padded as usize];
                tar.read_exact(&mut data).map_err(bad)?;
                long_name = Some(cstr(&data[..size as usize]));
                continue;
            }
            b'0' | 0 => {
                let name = long_name.take().unwrap_or(name);
                let name = name.trim_start_matches("./");
                if wanted.contains(&name) {
                    if size > MAX_BYTES {
                        return Err(
                            "the program inside the archive is larger than Fetlar accepts"
                                .to_string(),
                        );
                    }
                    let mut out = std::fs::File::create(dest)
                        .map_err(|e| format!("could not write {}: {e}", dest.display()))?;
                    std::io::copy(&mut (&mut tar).take(size), &mut out).map_err(bad)?;
                    out.flush().map_err(|e| e.to_string())?;
                    return Ok(());
                }
            }
            _ => {
                long_name = None;
            }
        }
        std::io::copy(&mut (&mut tar).take(padded), &mut std::io::sink()).map_err(bad)?;
    }
    Err("the archive does not contain the fetlar program".to_string())
}

#[cfg(windows)]
fn unzip_one(archive: &Path, wanted: &[&str], dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("the archive is damaged: {e}"))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("the archive is damaged: {e}"))?;
        let name = entry
            .name()
            .map_err(|e| format!("the archive is damaged: {e}"))?
            .trim_start_matches("./")
            .to_string();
        if wanted.contains(&name.as_str()) {
            if entry.size() > MAX_BYTES {
                return Err(
                    "the program inside the archive is larger than Fetlar accepts".to_string(),
                );
            }
            let mut out = std::fs::File::create(dest).map_err(|e| e.to_string())?;
            std::io::copy(&mut (&mut entry).take(MAX_BYTES), &mut out)
                .map_err(|e| format!("the archive is damaged: {e}"))?;
            return Ok(());
        }
    }
    Err("the archive does not contain the fetlar program".to_string())
}

/// Run `<exe> --version` (30 seconds at most, a first launch can be slow) and check that its first line
/// names `expected`.
fn verify_runs(exe: &Path, expected: Version) -> Result<(), String> {
    let mut child = std::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("the new program does not run on this system ({e})"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("no output from the new program")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = (&mut stdout).take(4096).read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the new program did not answer in 30 seconds".to_string());
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // The program has ended; do not wait for the pipe to close (a stray child could hold it open).
    let out = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    let first = out.lines().next().unwrap_or("");
    let found = first
        .split_whitespace()
        .any(|t| parse_version(t) == Some(expected));
    if !status.success() || !found {
        return Err(format!(
            "the new program does not report version {expected} (it printed \"{}\")",
            first.chars().take(60).collect::<String>()
        ));
    }
    Ok(())
}

/// Put `new` in place of `target`. Unix: one atomic rename. Windows: the running program cannot be
/// deleted, so it is renamed to `.old` first (removed by the next run), then the new one is moved in.
fn replace_exe(new: &Path, target: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(target)
            .map(|m| m.permissions().mode() & 0o7777)
            .unwrap_or(0o755);
        std::fs::set_permissions(new, std::fs::Permissions::from_mode((mode & 0o777) | 0o111))
            .map_err(|e| e.to_string())?;
        std::fs::rename(new, target)
            .map_err(|e| format!("could not replace {}: {e}", target.display()))
    }
    #[cfg(not(unix))]
    {
        let old = old_name(target);
        let _ = std::fs::remove_file(&old);
        if target.exists() {
            std::fs::rename(target, &old)
                .map_err(|e| format!("could not move {} aside: {e}", target.display()))?;
        }
        if let Err(e) = std::fs::rename(new, target) {
            let _ = std::fs::rename(&old, target);
            return Err(format!("could not replace {}: {e}", target.display()));
        }
        Ok(())
    }
}

#[cfg(not(unix))]
fn old_name(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// Windows: remove the `.old` file a previous update left behind. Called at start; does nothing else.
pub(crate) fn cleanup_stale() {
    #[cfg(not(unix))]
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_name(&exe));
    }
}

fn make_dir(p: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

const SCRATCH_PREFIX: &str = ".fetlar-update-";

/// Remove scratch folders (our own name pattern only, older than ten minutes) that an interrupted update left.
fn remove_stale_scratch(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(meta) = e.metadata() else { continue };
        if !name.starts_with(SCRATCH_PREFIX) || !meta.is_dir() {
            continue;
        }
        let old = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age > Duration::from_secs(600));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A scratch folder next to the program (so the final rename stays on one disk), removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(dir: &Path) -> std::io::Result<Scratch> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for i in 0..20u32 {
            let p = dir.join(format!(
                "{SCRATCH_PREFIX}{}-{nanos:x}{i}",
                std::process::id()
            ));
            match make_dir(&p) {
                Ok(()) => return Ok(Scratch(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free name",
        ))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn platform() -> (&'static str, &'static str) {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    (os, std::env::consts::ARCH)
}

pub(crate) fn run(args: Vec<OsString>) -> ExitCode {
    let a = Args::parse_from(std::iter::once(OsString::from("fetlar update")).chain(args));
    match go(&a) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("fetlar update: {}", crate::safe(&e));
            ExitCode::from(1)
        }
    }
}

fn fetch_latest(base: &str) -> Result<Latest, String> {
    let text = get_text(&format!("{base}/latest.json")).map_err(|e| {
        if e == NOT_FOUND {
            "the server has no latest.json".to_string()
        } else {
            e
        }
    })?;
    serde_json::from_str(&text).map_err(|_| "latest.json is not in the expected form".to_string())
}

fn go(a: &Args) -> Result<u8, String> {
    let base = dl_base()?;
    let current =
        parse_version(env!("CARGO_PKG_VERSION")).ok_or("this build has no valid version")?;

    if a.check {
        let latest = fetch_latest(&base)?;
        let v = parse_version(&latest.version).ok_or("latest.json has an unexpected version")?;
        if v > current {
            println!("Fetlar {v} is available (you have {current}). Run `fetlar update`.");
            return Ok(10);
        }
        println!("Fetlar {current} is up to date.");
        return Ok(0);
    }

    let (os, arch) = platform();
    let cands = candidates(os, arch, translated());
    if cands.is_empty() {
        return Err(format!("there is no Fetlar build for {os} on {arch}."));
    }

    // Which version.
    let latest = if a.version.is_some() {
        None
    } else {
        Some(fetch_latest(&base)?)
    };
    let wanted = match (&a.version, &latest) {
        (Some(s), _) => parse_version(s)
            .ok_or_else(|| format!("\"{s}\" is not a version; write it like 0.5.3"))?,
        (None, Some(l)) => {
            parse_version(&l.version).ok_or("latest.json has an unexpected version")?
        }
        _ => unreachable!(),
    };
    match plan(current, wanted, a.version.is_some(), a.force) {
        Plan::Install => {}
        Plan::UpToDate => {
            println!("Fetlar {current} is up to date.");
            return Ok(0);
        }
        Plan::Refuse(msg) => return Err(msg),
    }

    // Which file to replace, and can we write there.
    let target = match a.target_override() {
        Some(p) => p,
        None => std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|e| format!("could not find this program's own location: {e}"))?,
    };
    let dir = target.parent().ok_or("this program has no folder")?;
    remove_stale_scratch(dir);
    let scratch = match Scratch::new(dir) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
            ) =>
        {
            return Err(format!(
                "{} is not writable by this account (a system folder or a package manager's?), so Fetlar did not change anything. \
                 To get a copy you own, run: {INSTALL_HINT}  (on Windows: irm https://fetlar.dev/install.ps1 | iex)",
                dir.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "could not prepare a folder in {}: {e}",
                dir.display()
            ))
        }
    };

    // Find the archive and its checksums.
    let sums_text = get_text(&format!("{base}/{wanted}/SHA256SUMS")).map_err(|e| {
        if e == NOT_FOUND {
            format!("Fetlar {wanted} is not published.")
        } else {
            e
        }
    })?;
    // The checksum list must be signed by Fetlar before anything in it is read.
    let sig_text = get_text(&format!("{base}/{wanted}/SHA256SUMS.sig")).map_err(|e| {
        if e == NOT_FOUND {
            NOT_SIGNED.to_string()
        } else {
            e
        }
    })?;
    let key = a.key_override().unwrap_or(RELEASE_PUBKEY);
    verify_minisig(
        sums_text.as_bytes(),
        &sig_text,
        key,
        &format!("fetlar {wanted}"),
    )
    .map_err(|()| NOT_SIGNED.to_string())?;
    let sums = parse_sums(&sums_text);
    let (triple, file, from_sums) = cands
        .iter()
        .find_map(|(t, _)| {
            let f = archive_name(wanted, t, os);
            sums.iter().find(|(_, n)| *n == f).map(|(h, _)| (*t, f, h.clone()))
        })
        .ok_or_else(|| {
            format!("Fetlar {wanted} has no download for this system ({os} {arch}) yet. See https://fetlar.dev/download/.")
        })?;

    let mut want_size = None;
    if let Some(l) = &latest {
        let entry = l.files.iter().find(|f| f.file == file).or_else(|| {
            l.files
                .iter()
                .find(|f| cands.iter().any(|(_, p)| f.platform == *p))
        });
        let entry = entry.ok_or_else(|| {
            format!("Fetlar {wanted} has no download for this system ({os} {arch}) yet. See https://fetlar.dev/download/.")
        })?;
        if entry.file != file {
            return Err(
                "latest.json and SHA256SUMS name different files. Nothing was changed.".to_string(),
            );
        }
        if let Some(h) = &entry.sha256 {
            if !h.eq_ignore_ascii_case(&from_sums) {
                return Err(
                    "latest.json and SHA256SUMS disagree about the checksum. Nothing was changed."
                        .to_string(),
                );
            }
        }
        want_size = entry.size;
    }

    println!("Downloading Fetlar {wanted} ({triple})");
    let archive = scratch.0.join(&file);
    let (size, sha) = download(&format!("{base}/{wanted}/{file}"), &archive)?;
    if want_size.is_some_and(|s| s != size) {
        return Err("the download has the wrong size. Nothing was changed.".to_string());
    }
    if sha != from_sums {
        return Err(format!(
            "checksum mismatch for {file} (expected {from_sums}, got {sha}). Nothing was changed."
        ));
    }

    let dir_name = file
        .strip_suffix(".tar.gz")
        .or_else(|| file.strip_suffix(".zip"))
        .unwrap_or(&file);
    let exe_name = if os == "windows" {
        "fetlar.exe"
    } else {
        "fetlar"
    };
    let inner = format!("{dir_name}/{exe_name}");
    let fresh = scratch.0.join(format!("new-{exe_name}"));
    #[cfg(not(windows))]
    untar_one(
        std::fs::File::open(&archive).map_err(|e| e.to_string())?,
        &[&inner, exe_name],
        &fresh,
    )?;
    #[cfg(windows)]
    unzip_one(&archive, &[&inner, exe_name], &fresh)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    verify_runs(&fresh, wanted)?;
    replace_exe(&fresh, &target)?;
    println!(
        "Updated Fetlar from {current} to {wanted} ({})",
        target.display()
    );
    println!("If an AI tool is using Fetlar, restart it to use the new version.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        let v = |s| parse_version(s).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v(" 0.5.2\n"), Version(0, 5, 2));
        assert_eq!(v("0.5.2").to_string(), "0.5.2");
    }

    #[test]
    fn versions_must_be_plain() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "1.2.3-rc1",
            "1..3",
            "+1.2.3",
            "-1.2.3",
            "1.2.3 4",
        ] {
            assert!(parse_version(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn old_versions_are_below_the_minimum() {
        assert!(parse_version("0.5.2").unwrap() < MIN_VERSION);
        assert!(parse_version("0.4.9").unwrap() < MIN_VERSION);
        assert!(parse_version("0.5.3").unwrap() >= MIN_VERSION);
    }

    #[test]
    fn the_plan_follows_the_rules() {
        let v = |s| parse_version(s).unwrap();
        let cur = v("0.6.0");
        assert_eq!(plan(cur, v("0.7.0"), false, false), Plan::Install);
        assert_eq!(plan(cur, v("0.6.0"), false, false), Plan::UpToDate);
        assert_eq!(plan(cur, v("0.6.0"), false, true), Plan::Install);
        assert_eq!(plan(cur, v("0.5.9"), false, false), Plan::UpToDate);
        assert!(
            matches!(plan(cur, v("0.5.9"), true, false), Plan::Refuse(m) if m.contains("--force"))
        );
        assert_eq!(plan(cur, v("0.5.9"), true, true), Plan::Install);
        // Below the floor: refused even with --force.
        for force in [true, false] {
            assert!(
                matches!(plan(cur, v("0.5.2"), true, force), Plan::Refuse(m) if m.contains("start at 0.5.3"))
            );
        }
        assert!(matches!(
            plan(v("0.5.2"), v("0.5.2"), false, true),
            Plan::Refuse(_)
        ));
    }

    #[test]
    fn targets_match_the_installer() {
        assert_eq!(
            candidates("macos", "aarch64", false)[0].0,
            "aarch64-apple-darwin"
        );
        assert_eq!(
            candidates("macos", "x86_64", false)[0].0,
            "x86_64-apple-darwin"
        );
        // Rosetta: an Intel process on an Apple Silicon Mac takes the native build.
        assert_eq!(
            candidates("macos", "x86_64", true)[0].0,
            "aarch64-apple-darwin"
        );
        assert_eq!(candidates("macos", "aarch64", false)[0].1, "macos-arm64");
        assert_eq!(
            candidates("linux", "x86_64", false)[0].0,
            "x86_64-unknown-linux-musl"
        );
        assert_eq!(
            candidates("linux", "aarch64", false)[0].0,
            "aarch64-unknown-linux-musl"
        );
        assert_eq!(
            candidates("windows", "x86_64", false)[0].0,
            "x86_64-pc-windows-msvc"
        );
        assert_eq!(
            candidates("windows", "aarch64", false)[0].0,
            "aarch64-pc-windows-msvc"
        );
        assert!(candidates("freebsd", "x86_64", false).is_empty());
        assert_eq!(
            archive_name(Version(0, 5, 2), "aarch64-apple-darwin", "macos"),
            "fetlar-v0.5.2-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            archive_name(Version(0, 5, 2), "x86_64-pc-windows-msvc", "windows"),
            "fetlar-v0.5.2-x86_64-pc-windows-msvc.zip"
        );
    }

    #[test]
    fn sums_are_parsed() {
        let h1 = "a".repeat(64);
        let h2 = "B".repeat(64);
        let text = format!(
            "{h1}  fetlar-v1.0.0-a.tar.gz\n{h2} *fetlar-v1.0.0-b.zip\nnot a line\n{} short\n\n",
            "c".repeat(10)
        );
        let s = parse_sums(&text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0], (h1, "fetlar-v1.0.0-a.tar.gz".to_string()));
        assert_eq!(s[1], ("b".repeat(64), "fetlar-v1.0.0-b.zip".to_string()));
    }

    #[test]
    fn only_https_or_loopback() {
        assert!(split_url("https://fetlar.dev/dl").is_ok());
        assert!(split_url("http://127.0.0.1:8080/dl").is_ok());
        assert!(split_url("http://localhost/dl").is_ok());
        assert!(split_url("http://fetlar.dev/dl").is_err());
        assert!(split_url("ftp://fetlar.dev/dl").is_err());
        assert!(split_url("https://user@fetlar.dev/dl").is_err());
        assert!(split_url("https://").is_err());
        assert!(split_url("fetlar.dev/dl").is_err());
        assert!(split_url("http://127.0.0.1.evil.com/").is_err());
    }

    // A signature made by the real `minisign -S -l` with the release key over "fetlar test vector\n".
    const VECTOR_SIG: &str = "untrusted comment: signature from minisign secret key\nRWRxNSKFydwfQv4FWLEsbdqgmSyP1c1cQyFRD3mbeqzgMtxRE0I0Ur0IOljfp44sfdJpS9f0uL60Ar8m2y1A05iw106ySlR43AE=\ntrusted comment: fetlar test vector\nvLGcrIEkRJgdW4JfQulxqli0+YEeni7UezsYfyfo7+gnuvIDsHfMfWX6exuwC8e1AL6AUcusHCwjwFmW1Rs8Ag==\n";

    #[test]
    fn the_release_key_verifies_a_real_minisign_signature() {
        let msg = b"fetlar test vector\n";
        assert!(verify_minisig(msg, VECTOR_SIG, RELEASE_PUBKEY, "fetlar test vector").is_ok());
        assert!(verify_minisig(
            b"fetlar test vector\r\n",
            VECTOR_SIG,
            RELEASE_PUBKEY,
            "fetlar test vector"
        )
        .is_err());
        // A changed trusted comment breaks the global signature.
        let edited = VECTOR_SIG.replace("trusted comment: fetlar", "trusted comment: Fetlar");
        // The trusted comment must name the version being installed.
        assert!(verify_minisig(msg, VECTOR_SIG, RELEASE_PUBKEY, "fetlar 0.5.3").is_err());
        assert!(verify_minisig(msg, &edited, RELEASE_PUBKEY, "Fetlar test vector").is_err());
        assert!(verify_minisig(msg, "", RELEASE_PUBKEY, "").is_err());
        assert!(verify_minisig(msg, VECTOR_SIG, "not a key", "fetlar test vector").is_err());
    }
}
