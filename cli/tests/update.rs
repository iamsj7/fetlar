//! `fetlar update` against a tiny local HTTP server: nothing here touches the network or the real binary.
// Test code: panicking on a failed expectation is the right outcome here.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
#![cfg(unix)]

mod common;

use base64::Engine;
use common::TempDir;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, OnceLock};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const NEW: &str = "9.0.0";

fn scratch(name: &str) -> TempDir {
    TempDir::at(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name))
}

fn triple() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "aarch64-apple-darwin",
        // An Intel test binary on Apple Silicon (Rosetta) would pick the native build; not a case here.
        ("macos", _) => "x86_64-apple-darwin",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        _ => "x86_64-unknown-linux-musl",
    }
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A one-file ustar archive, gzip-compressed, with the entry named like the release archives.
fn archive(version: &str, script: &str) -> (String, Vec<u8>) {
    let name = format!("fetlar-v{version}-{}", triple());
    let path = format!("{name}/fetlar");
    let mut h = [0u8; 512];
    h[..path.len()].copy_from_slice(path.as_bytes());
    h[100..107].copy_from_slice(b"0000755");
    h[124..135].copy_from_slice(format!("{:011o}", script.len()).as_bytes());
    h[156] = b'0';
    h[257..262].copy_from_slice(b"ustar");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut tar = h.to_vec();
    tar.extend_from_slice(script.as_bytes());
    tar.resize(tar.len().div_ceil(512) * 512 + 1024, 0);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar).unwrap();
    (format!("{name}.tar.gz"), gz.finish().unwrap())
}

fn serve(files: Vec<(String, Vec<u8>)>) -> String {
    let files: Arc<HashMap<String, Vec<u8>>> = Arc::new(files.into_iter().collect());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let files = Arc::clone(&files);
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut b) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&b[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&req).into_owned();
                let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (code, body) = match files.get(&path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 Not Found", b"no".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

struct TestKey {
    pair: Ed25519KeyPair,
    id: [u8; 8],
}

impl TestKey {
    fn new(id: u8) -> TestKey {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        TestKey {
            pair: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(),
            id: [id; 8],
        }
    }

    fn public(&self) -> String {
        let mut b = b"Ed".to_vec();
        b.extend_from_slice(&self.id);
        b.extend_from_slice(self.pair.public_key().as_ref());
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    /// A minisign (legacy "Ed") signature file for `msg`.
    fn sign(&self, msg: &[u8], comment: &str) -> String {
        let e = base64::engine::general_purpose::STANDARD;
        let sig = self.pair.sign(msg);
        let mut line = b"Ed".to_vec();
        line.extend_from_slice(&self.id);
        line.extend_from_slice(sig.as_ref());
        let mut signed = sig.as_ref().to_vec();
        signed.extend_from_slice(comment.as_bytes());
        let global = self.pair.sign(&signed);
        format!(
            "untrusted comment: test\n{}\ntrusted comment: {comment}\n{}\n",
            e.encode(line),
            e.encode(global.as_ref())
        )
    }
}

/// The key the tests trust (fresh for every test run; the release key is never used here).
fn trusted() -> &'static TestKey {
    static K: OnceLock<TestKey> = OnceLock::new();
    K.get_or_init(|| TestKey::new(1))
}

fn fake_script(version: &str) -> String {
    format!("#!/bin/sh\necho \"{version}\"\n")
}

/// A server publishing `version` with the given script, optionally lying about the checksum.
fn release(version: &str, script: &str, lie: bool) -> String {
    release_signed(version, script, lie, Some(trusted()), None, None)
}

/// `signer` None: no .sig is published. `sign_text` is what gets signed instead of the real SHA256SUMS.
fn release_signed(
    version: &str,
    script: &str,
    lie: bool,
    signer: Option<&TestKey>,
    sign_text: Option<&str>,
    comment: Option<&str>,
) -> String {
    let (file, bytes) = archive(version, script);
    let real = sha(&bytes);
    let claimed = if lie { "0".repeat(64) } else { real };
    let json = format!(
        r#"{{"version":"{version}","files":[{{"platform":"x","file":"{file}","size":{},"sha256":"{claimed}","url":"u"}}]}}"#,
        bytes.len()
    );
    let sums = format!("{claimed}  {file}\n");
    let mut files = vec![
        ("/latest.json".to_string(), json.into_bytes()),
        (format!("/{version}/SHA256SUMS"), sums.clone().into_bytes()),
        (format!("/{version}/{file}"), bytes),
    ];
    if let Some(k) = signer {
        let comment = comment.map_or_else(|| format!("fetlar {version}"), str::to_string);
        let sig = k.sign(sign_text.unwrap_or(&sums).as_bytes(), &comment);
        files.push((format!("/{version}/SHA256SUMS.sig"), sig.into_bytes()));
    }
    serve(files)
}

fn target_copy(dir: &Path) -> PathBuf {
    let p = dir.join("fetlar");
    std::fs::write(&p, "OLD PROGRAM").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn update(base: &str, target: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .arg("update")
        .args(args)
        .arg("--target-path")
        .arg(target)
        .arg("--test-pubkey")
        .arg(trusted().public())
        .env("FETLAR_DL_BASE", base)
        .output()
        .expect("run fetlar")
}

fn leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "fetlar")
        .collect()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn updates_a_copy_to_the_latest() {
    let dir = scratch("update-ok");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), fake_script(NEW));
    assert_ne!(
        std::fs::metadata(&t).unwrap().permissions().mode() & 0o111,
        0
    );
    let run = Command::new(&t).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), NEW);
    assert!(leftovers(&dir).is_empty(), "{:?}", leftovers(&dir));
}

#[test]
fn checksum_mismatch_changes_nothing() {
    let dir = scratch("update-bad-sum");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script(NEW), true);
    let o = update(&base, &t, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("checksum mismatch"), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn json_and_sums_must_agree() {
    let dir = scratch("update-disagree");
    let t = target_copy(&dir);
    let (file, bytes) = archive(NEW, &fake_script(NEW));
    let json = format!(
        r#"{{"version":"{NEW}","files":[{{"file":"{file}","size":{},"sha256":"{}"}}]}}"#,
        bytes.len(),
        sha(&bytes)
    );
    let sums = format!("{}  {file}\n", "1".repeat(64));
    let base = serve(vec![
        ("/latest.json".into(), json.into_bytes()),
        (
            format!("/{NEW}/SHA256SUMS.sig"),
            trusted()
                .sign(sums.as_bytes(), &format!("fetlar {NEW}"))
                .into_bytes(),
        ),
        (format!("/{NEW}/SHA256SUMS"), sums.into_bytes()),
        (format!("/{NEW}/{file}"), bytes),
    ]);
    let o = update(&base, &t, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("disagree"), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
}

#[test]
fn a_new_program_with_the_wrong_version_is_not_installed() {
    let dir = scratch("update-wrong-version");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script("1.2.3"), false);
    let o = update(&base, &t, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("does not report version"), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn check_reports_through_the_exit_code() {
    let dir = scratch("update-check");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &["--check"]);
    assert_eq!(o.status.code(), Some(10));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("Fetlar {NEW} is available (you have {CURRENT}). Run `fetlar update`.")
    );
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");

    let base = release(CURRENT, &fake_script(CURRENT), false);
    let o = update(&base, &t, &["--check"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("Fetlar {CURRENT} is up to date.")
    );
    // Nothing to do: update says so and changes nothing.
    let o = update(&base, &t, &[]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
}

#[test]
fn a_chosen_version_is_installed() {
    let dir = scratch("update-pinned");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &["--version", NEW]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), fake_script(NEW));
    assert!(String::from_utf8_lossy(&o.stdout).contains("restart it"));
}

#[test]
fn the_equals_form_reaches_update_even_with_a_file_named_update() {
    let dir = scratch("update-equals");
    let t = target_copy(&dir);
    std::fs::write(dir.join("update"), "not a document").unwrap();
    let base = release(NEW, &fake_script(NEW), false);
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .current_dir(&*dir)
        .args(["update", &format!("--version={NEW}"), "--target-path"])
        .arg(&t)
        .arg("--test-pubkey")
        .arg(trusted().public())
        .env("FETLAR_DL_BASE", &base)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), fake_script(NEW));
}

#[test]
fn versions_before_0_5_3_are_never_installed() {
    let dir = scratch("update-too-old");
    let t = target_copy(&dir);
    for v in ["0.5.2", "0.5.0"] {
        let base = release(v, &fake_script(v), false);
        let o = update(&base, &t, &["--version", v, "--force"]);
        assert_eq!(o.status.code(), Some(1));
        assert!(
            err(&o).contains("Fetlar updates start at 0.5.3"),
            "{}",
            err(&o)
        );
        assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
    }
}

#[test]
fn setuid_and_sticky_bits_are_not_carried_over() {
    let dir = scratch("update-setuid");
    let t = target_copy(&dir);
    std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o4755)).unwrap();
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &[]);
    assert!(o.status.success(), "{}", err(&o));
    let mode = std::fs::metadata(&t).unwrap().permissions().mode();
    assert_eq!(mode & 0o7000, 0, "{mode:o}");
    assert_eq!(mode & 0o111, 0o111);
}

#[test]
fn a_signature_for_another_version_cannot_be_replayed() {
    // A genuine signature over this very list, but made for release 1.0.0.
    let base = release_signed(
        NEW,
        &fake_script(NEW),
        false,
        Some(trusted()),
        None,
        Some("fetlar 1.0.0"),
    );
    refused_unsigned(&base, "update-replay");
}

#[test]
fn old_scratch_folders_are_removed_and_other_folders_kept() {
    let dir = scratch("update-stale");
    let t = target_copy(&dir);
    let stale = dir.join(".fetlar-update-1-abc");
    let fresh = dir.join(".fetlar-update-2-def");
    let other = dir.join(".something-else");
    for p in [&stale, &fresh, &other] {
        std::fs::create_dir(p).unwrap();
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();
    std::fs::File::open(&other)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(!stale.exists());
    assert!(
        fresh.exists(),
        "a recent folder may belong to a running update"
    );
    assert!(other.exists());
}

#[test]
fn a_folder_that_cannot_be_written_gets_the_install_command() {
    let dir = scratch("update-readonly");
    let t = target_copy(&dir);
    std::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = std::fs::File::create(dir.join("probe")).is_ok();
    let base = release(NEW, &fake_script(NEW), false);
    let o = update(&base, &t, &[]);
    std::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        return; // running as root: permissions do not apply
    }
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("curl -fsSL https://fetlar.dev/install.sh | sh"),
        "{}",
        err(&o)
    );
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
}

#[test]
fn offline_and_unsafe_bases_are_explained() {
    let dir = scratch("update-offline");
    let t = target_copy(&dir);
    let o = update("http://127.0.0.1:1", &t, &["--check"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("could not reach"), "{}", err(&o));
    let o = update("http://fetlar.example.com/dl", &t, &["--check"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("only https"), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
}

fn refused_unsigned(base: &str, name: &str) {
    let dir = scratch(name);
    let t = target_copy(&dir);
    let o = update(base, &t, &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("not signed by Fetlar; nothing was changed"),
        "{}",
        err(&o)
    );
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
    assert!(leftovers(&dir).is_empty());
}

#[test]
fn a_tampered_checksum_list_is_refused() {
    // The server signed one list and now serves another (with a matching archive hash).
    let base = release_signed(
        NEW,
        &fake_script(NEW),
        false,
        Some(trusted()),
        Some("something else\n"),
        None,
    );
    refused_unsigned(&base, "update-tampered");
}

#[test]
fn a_missing_signature_is_refused() {
    let base = release_signed(NEW, &fake_script(NEW), false, None, None, None);
    refused_unsigned(&base, "update-unsigned");
}

#[test]
fn a_signature_by_another_key_is_refused() {
    let other = TestKey::new(2);
    let base = release_signed(NEW, &fake_script(NEW), false, Some(&other), None, None);
    refused_unsigned(&base, "update-other-key");
    // Same key id, different key.
    let imposter = TestKey::new(1);
    let base = release_signed(NEW, &fake_script(NEW), false, Some(&imposter), None, None);
    refused_unsigned(&base, "update-imposter");
}

#[test]
fn the_real_release_key_does_not_accept_test_signatures() {
    // Without --test-pubkey the embedded Fetlar key is used, and a test signature is not valid under it.
    let dir = scratch("update-real-key");
    let t = target_copy(&dir);
    let base = release(NEW, &fake_script(NEW), false);
    let o = Command::new(env!("CARGO_BIN_EXE_fetlar"))
        .args(["update", "--target-path"])
        .arg(&t)
        .env("FETLAR_DL_BASE", &base)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("not signed by Fetlar"), "{}", err(&o));
    assert_eq!(std::fs::read_to_string(&t).unwrap(), "OLD PROGRAM");
}

#[test]
fn a_running_mcp_server_asks_for_a_restart_after_its_program_was_replaced() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let dir = scratch("update-mcp");
    let copy = dir.join("fetlar");
    std::fs::copy(env!("CARGO_BIN_EXE_fetlar"), &copy).unwrap();
    // On Linux a test thread that forks while the copy is being written can hold its write handle for a
    // moment, so starting the copy fails with "Text file busy": try again briefly.
    let mut tries = 0;
    let mut child = loop {
        match Command::new(&copy)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => break r.unwrap(),
        }
    };
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"describe_office_file","arguments":{"path":"/nonexistent/x.docx"}}}"#;
    let mut ask = |line: &str| {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut reply = String::new();
        out.read_line(&mut reply).unwrap();
        reply
    };
    assert!(!ask(call).contains("was updated"));
    // Replace the program the way an update does: a new file renamed over the old one.
    let new = dir.join("new-fetlar");
    std::fs::write(&new, "#!/bin/sh\necho 9.9.9\n").unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&new, &copy).unwrap();
    let reply = ask(call);
    assert!(reply.contains("Fetlar was updated"), "{reply}");
    drop(stdin);
    let _ = child.wait();
}
