//! A nightly `fetlar index update`, installed for the current user only: a launchd LaunchAgent on macOS, a
//! Task Scheduler task on Windows, a systemd `--user` timer on Linux (a crontab line to paste when systemd
//! is not there). Off until it is installed; installing twice leaves one schedule; removing leaves nothing.
//!
//! The text of every file and command is built by plain functions ([`launchd_plist`], [`schtasks_create`],
//! [`systemd_service`], ...), so it is tested on every system. Running `launchctl`, `schtasks` and
//! `systemctl` goes through [`Runner`], so the install steps are tested with a fake one.

use crate::error::{io, Error, Result};
use crate::location::Platform;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The name of the launchd agent, the Task Scheduler task and the systemd unit.
pub const LABEL: &str = "com.fetlar.index-update";
const SYSTEMD_UNIT: &str = "fetlar-index-update";
/// The Task Scheduler task name, in its own folder.
const TASK_NAME: &str = "Fetlar\\IndexUpdate";
/// Task Scheduler refuses arguments longer than this (in an XML task definition).
const TASK_MAX_ARGUMENTS: usize = 32_000;
/// The file the task definition is written to (in the index folder) while the task is created.
const TASK_FILE: &str = "schedule-task.xml";
/// Waits (milliseconds) between tries to load a launchd agent that was just unloaded.
const BOOTSTRAP_RETRIES_MS: [u64; 5] = [200, 400, 800, 1600, 3200];

/// A time of day, 24-hour clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

impl TimeOfDay {
    /// `02:30`, `2:30` or `23:05`.
    pub fn parse(s: &str) -> Result<TimeOfDay> {
        let bad = || {
            Error::Usage(format!(
                "`{s}` is not a time; write it as HH:MM on a 24-hour clock, for example 02:30"
            ))
        };
        let (h, m) = s.trim().split_once(':').ok_or_else(bad)?;
        if h.is_empty()
            || h.len() > 2
            || m.len() != 2
            || ![h, m].iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(bad());
        }
        let hour: u8 = h.parse().map_err(|_| bad())?;
        let minute: u8 = m.parse().map_err(|_| bad())?;
        if hour > 23 || minute > 59 {
            return Err(bad());
        }
        Ok(TimeOfDay { hour, minute })
    }
}

impl std::fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// What to run and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// The `fetlar` program.
    pub exe: PathBuf,
    pub index_dir: PathBuf,
    pub at: TimeOfDay,
    /// Name of the agent, task and unit; [`LABEL`] unless a test uses its own.
    pub label: String,
}

impl Spec {
    pub fn new(exe: PathBuf, index_dir: PathBuf, at: TimeOfDay) -> Spec {
        Spec {
            exe,
            index_dir,
            at,
            label: LABEL.to_string(),
        }
    }

    /// The program and its arguments.
    fn argv(&self) -> Vec<String> {
        vec![
            self.exe.to_string_lossy().into_owned(),
            "index".into(),
            "update".into(),
            "--index-dir".into(),
            self.index_dir.to_string_lossy().into_owned(),
        ]
    }

    fn check(&self) -> Result<()> {
        for p in [&self.exe, &self.index_dir] {
            let s = p.to_string_lossy();
            if s.chars().any(char::is_control) || !p.is_absolute() {
                return Err(Error::Usage(format!(
                    "{s:?} cannot be scheduled: it must be a full path on one line"
                )));
            }
        }
        let label_ok = !self.label.is_empty()
            && self
                .label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_');
        if !label_ok {
            return Err(Error::Usage(format!(
                "`{}` is not a valid label",
                self.label
            )));
        }
        Ok(())
    }
}

// ------------------------------------------------------------------------------------------ the text

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unxml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The launchd agent file.
pub fn launchd_plist(spec: &Spec) -> String {
    let args: String = spec
        .argv()
        .iter()
        .map(|a| format!("        <string>{}</string>\n", xml(a)))
        .collect();
    let log = xml(&spec.index_dir.join("schedule.log").to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
    <key>Label</key>\n\
    <string>{label}</string>\n\
    <key>ProgramArguments</key>\n\
    <array>\n{args}    </array>\n\
    <key>StartCalendarInterval</key>\n\
    <dict>\n\
        <key>Hour</key>\n\
        <integer>{hour}</integer>\n\
        <key>Minute</key>\n\
        <integer>{minute}</integer>\n\
    </dict>\n\
    <key>ProcessType</key>\n\
    <string>Background</string>\n\
    <key>LowPriorityIO</key>\n\
    <true/>\n\
    <key>StandardOutPath</key>\n\
    <string>{log}</string>\n\
    <key>StandardErrorPath</key>\n\
    <string>{log}</string>\n\
</dict>\n\
</plist>\n",
        label = xml(&spec.label),
        hour = spec.at.hour,
        minute = spec.at.minute,
    )
}

/// One argument of a Windows command line.
fn win_quote(a: &str) -> String {
    if a.is_empty() || a.contains([' ', '\t', '"']) {
        format!("\"{}\"", a.replace('"', "\\\""))
    } else {
        a.to_string()
    }
}

/// The command the Windows task runs.
pub fn windows_command(spec: &Spec) -> String {
    spec.argv()
        .iter()
        .map(|a| win_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Task Scheduler definition of the nightly task: daily at the time, for the current user only (no
/// password, runs while they are logged on), and `StartWhenAvailable` so a run missed because the computer
/// was off or asleep happens when it is next on.
pub fn task_xml(spec: &Spec) -> Result<String> {
    let argv = spec.argv();
    let args = argv
        .iter()
        .skip(1)
        .map(|a| win_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    if args.chars().count() > TASK_MAX_ARGUMENTS {
        return Err(Error::Usage(format!(
            "the update command is longer than Windows Task Scheduler allows ({TASK_MAX_ARGUMENTS} characters); use a shorter --index-dir"
        )));
    }
    let exe = argv.first().map_or("", String::as_str);
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
  <RegistrationInfo>\n    <Description>Update the Fetlar search index every night</Description>\n  </RegistrationInfo>\n\
  <Triggers>\n    <CalendarTrigger>\n      <StartBoundary>2026-01-01T{at}:00</StartBoundary>\n      <Enabled>true</Enabled>\n      <ScheduleByDay>\n        <DaysInterval>1</DaysInterval>\n      </ScheduleByDay>\n    </CalendarTrigger>\n  </Triggers>\n\
  <Principals>\n    <Principal id=\"Author\">\n      <LogonType>InteractiveToken</LogonType>\n      <RunLevel>LeastPrivilege</RunLevel>\n    </Principal>\n  </Principals>\n\
  <Settings>\n    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n    <StartWhenAvailable>true</StartWhenAvailable>\n    <ExecutionTimeLimit>PT4H</ExecutionTimeLimit>\n    <Enabled>true</Enabled>\n  </Settings>\n\
  <Actions Context=\"Author\">\n    <Exec>\n      <Command>{exe}</Command>\n      <Arguments>{args}</Arguments>\n    </Exec>\n  </Actions>\n\
</Task>\n",
        at = spec.at,
        exe = xml(exe),
        args = xml(&args),
    ))
}

/// A task definition as the bytes `schtasks /XML` reads: UTF-16, little endian, with a byte order mark.
pub fn task_xml_bytes(xml: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// `schtasks` arguments that create (or replace) the daily task from the definition in `xml_file`.
pub fn schtasks_create(spec: &Spec, xml_file: &Path) -> Vec<String> {
    vec![
        "/Create".into(),
        "/TN".into(),
        task_name(spec),
        "/XML".into(),
        xml_file.to_string_lossy().into_owned(),
        "/F".into(),
    ]
}

fn task_name(spec: &Spec) -> String {
    if spec.label == LABEL {
        TASK_NAME.to_string()
    } else {
        format!("Fetlar\\{}", spec.label)
    }
}

/// One argument of a systemd `ExecStart` line.
fn systemd_quote(a: &str) -> String {
    let escaped = a
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

pub fn systemd_service(spec: &Spec) -> String {
    let exec = spec
        .argv()
        .iter()
        .map(|a| systemd_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "[Unit]\nDescription=Update the Fetlar search index\n\n[Service]\nType=oneshot\nExecStart={exec}\nNice=10\nIOSchedulingClass=idle\n"
    )
}

pub fn systemd_timer(spec: &Spec) -> String {
    format!(
        "[Unit]\nDescription=Update the Fetlar search index every night\n\n[Timer]\nOnCalendar=*-*-* {}:00\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n",
        spec.at
    )
}

fn shell_quote(a: &str) -> String {
    format!("'{}'", a.replace('\'', "'\\''"))
}

/// A crontab line for a system without systemd.
pub fn cron_line(spec: &Spec) -> String {
    let cmd = spec
        .argv()
        .iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{} {} * * * {cmd}", spec.at.minute, spec.at.hour)
}

// ---------------------------------------------------------------------------------------- the system

/// What a program the scheduler runs printed.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `launchctl`, `schtasks`, `systemctl` and `id`. Never through a shell.
pub trait Runner {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<Output>;

    /// Wait between tries (a fake runner in a test does not wait).
    fn pause(&self, d: std::time::Duration) {
        std::thread::sleep(d);
    }
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<Output> {
        let o = std::process::Command::new(program).args(args).output()?;
        Ok(Output {
            ok: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        })
    }
}

/// The system the schedule is installed on.
pub struct Host<'a> {
    pub platform: Platform,
    /// The person's home folder.
    pub home: PathBuf,
    /// The numeric user id (launchd's `gui/<uid>` domain); unused elsewhere.
    pub uid: String,
    pub runner: &'a dyn Runner,
}

impl<'a> Host<'a> {
    /// This computer and this user.
    pub fn detect(runner: &'a dyn Runner) -> Result<Host<'a>> {
        let platform = Platform::current();
        let var = if platform == Platform::Windows {
            "USERPROFILE"
        } else {
            "HOME"
        };
        let home = std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| Error::Usage("cannot tell where your home folder is".into()))?;
        let uid = if platform == Platform::Windows {
            String::new()
        } else {
            runner
                .run("id", &["-u".into()])
                .ok()
                .filter(|o| o.ok)
                .map(|o| o.stdout.trim().to_string())
                .filter(|u| !u.is_empty() && u.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| {
                    Error::Usage("cannot tell which user you are (`id -u` failed)".into())
                })?
        };
        Ok(Host {
            platform,
            home,
            uid,
            runner,
        })
    }

    fn agents_dir(&self) -> PathBuf {
        self.home.join("Library").join("LaunchAgents")
    }

    fn systemd_dir(&self) -> PathBuf {
        self.home.join(".config").join("systemd").join("user")
    }

    fn plist_path(&self, label: &str) -> PathBuf {
        self.agents_dir().join(format!("{label}.plist"))
    }

    fn unit_path(&self, label: &str, ext: &str) -> PathBuf {
        self.systemd_dir()
            .join(format!("{}.{ext}", unit_name(label)))
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<Output> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
        self.runner
            .run(program, &args)
            .map_err(|e| Error::Io(format!("cannot run {program}: {e}")))
    }

    fn systemd_available(&self) -> bool {
        self.run("systemctl", &["--user", "--version"])
            .is_ok_and(|o| o.ok)
    }
}

fn unit_name(label: &str) -> String {
    if label == LABEL {
        SYSTEMD_UNIT.to_string()
    } else {
        format!("fetlar-{label}")
    }
}

/// How the schedule is kept on this system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mechanism {
    Launchd,
    TaskScheduler,
    Systemd,
    /// No scheduler Fetlar can drive: the person adds the crontab line themselves.
    Cron,
}

impl Mechanism {
    pub fn name(self) -> &'static str {
        match self {
            Mechanism::Launchd => "launchd agent",
            Mechanism::TaskScheduler => "Task Scheduler task",
            Mechanism::Systemd => "systemd user timer",
            Mechanism::Cron => "crontab line",
        }
    }
}

/// What is installed now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub installed: bool,
    pub mechanism: Mechanism,
    /// `HH:MM` the update runs at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The agent file or unit file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// The index folder the schedule updates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index_dir: Option<PathBuf>,
    /// Whether the system has the schedule switched on (a file can be there without it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// For a system without a scheduler Fetlar can drive: the line to add.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crontab_line: Option<String>,
}

fn mechanism_of(host: &Host<'_>) -> Mechanism {
    match host.platform {
        Platform::MacOs => Mechanism::Launchd,
        Platform::Windows => Mechanism::TaskScheduler,
        Platform::Other if host.systemd_available() => Mechanism::Systemd,
        Platform::Other => Mechanism::Cron,
    }
}

fn failed(what: &str, o: &Output) -> Error {
    let why = if o.stderr.trim().is_empty() {
        o.stdout.trim()
    } else {
        o.stderr.trim()
    };
    Error::Io(format!("{what} failed: {why}"))
}

/// Install the nightly update (or change its time). Safe to run again: the old one is replaced.
pub fn install(host: &Host<'_>, spec: &Spec) -> Result<Status> {
    spec.check()?;
    if !crate::is_ours(&spec.index_dir) {
        return Err(Error::NoIndex(format!(
            "there is no search index at {} to update; add a folder with `fetlar index add <folder>` first",
            spec.index_dir.display()
        )));
    }
    match mechanism_of(host) {
        Mechanism::Launchd => {
            let path = host.plist_path(&spec.label);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| io(dir.display(), &e))?;
            }
            // What was there, to put back if the new agent cannot be loaded.
            let previous = std::fs::read(&path).ok();
            crate::fsutil::write_atomic_private(&path, launchd_plist(spec).as_bytes())?;
            let domain = format!("gui/{}", host.uid);
            // Load it fresh, so a changed time takes effect; "not loaded" on the way out is fine.
            let _ = host.run(
                "launchctl",
                &["bootout", &format!("{domain}/{}", spec.label)],
            );
            let path_str = path.to_string_lossy();
            // launchd may still be tearing the old agent down (error 5): wait a little and try again.
            let mut o = host.run("launchctl", &["bootstrap", &domain, &path_str])?;
            for pause_ms in BOOTSTRAP_RETRIES_MS {
                if o.ok {
                    break;
                }
                host.runner
                    .pause(std::time::Duration::from_millis(pause_ms));
                o = host.run("launchctl", &["bootstrap", &domain, &path_str])?;
            }
            if !o.ok {
                // Never leave the person with no schedule: the agent that was there goes back (and is
                // loaded again); with none before, nothing is left that is not running.
                match previous {
                    Some(old) => {
                        let _ = crate::fsutil::write_atomic_private(&path, &old);
                        let _ = host.run("launchctl", &["bootstrap", &domain, &path_str]);
                    }
                    None => {
                        let _ = std::fs::remove_file(&path);
                    }
                }
                return Err(failed("launchctl bootstrap", &o));
            }
        }
        Mechanism::TaskScheduler => {
            let def = task_xml(spec)?;
            let file = spec.index_dir.join(TASK_FILE);
            crate::fsutil::write_atomic_private(&file, &task_xml_bytes(&def))?;
            let o = host.run_owned("schtasks", schtasks_create(spec, &file));
            let _ = std::fs::remove_file(&file);
            let o = o?;
            if !o.ok {
                return Err(failed("schtasks", &o));
            }
        }
        Mechanism::Systemd => {
            let dir = host.systemd_dir();
            std::fs::create_dir_all(&dir).map_err(|e| io(dir.display(), &e))?;
            crate::fsutil::write_atomic_private(
                &host.unit_path(&spec.label, "service"),
                systemd_service(spec).as_bytes(),
            )?;
            crate::fsutil::write_atomic_private(
                &host.unit_path(&spec.label, "timer"),
                systemd_timer(spec).as_bytes(),
            )?;
            let timer = format!("{}.timer", unit_name(&spec.label));
            for args in [
                vec!["--user", "daemon-reload"],
                vec!["--user", "enable", "--now", &timer],
                // Enabling a timer that already runs does not move it; restart to take the new time.
                vec!["--user", "restart", &timer],
            ] {
                let o = host.run("systemctl", &args)?;
                if !o.ok {
                    return Err(failed("systemctl", &o));
                }
            }
        }
        Mechanism::Cron => {}
    }
    let mut st = status(host, spec.label.as_str())?;
    if st.mechanism == Mechanism::Cron {
        st.crontab_line = Some(cron_line(spec));
    }
    Ok(st)
}

impl Host<'_> {
    fn run_owned(&self, program: &str, args: Vec<String>) -> Result<Output> {
        self.runner
            .run(program, &args)
            .map_err(|e| Error::Io(format!("cannot run {program}: {e}")))
    }
}

/// Remove the schedule. `true` when there was one to remove; running it again does nothing.
pub fn remove(host: &Host<'_>, label: &str) -> Result<bool> {
    let mut was = false;
    match mechanism_of(host) {
        Mechanism::Launchd => {
            let path = host.plist_path(label);
            let domain = format!("gui/{}/{label}", host.uid);
            let loaded = host
                .run("launchctl", &["print", &domain])
                .is_ok_and(|o| o.ok);
            if loaded {
                let o = host.run("launchctl", &["bootout", &domain])?;
                if !o.ok {
                    return Err(failed("launchctl bootout", &o));
                }
                was = true;
            }
            if path.exists() {
                std::fs::remove_file(&path).map_err(|e| io(path.display(), &e))?;
                was = true;
            }
        }
        Mechanism::TaskScheduler => {
            let name = task_name(
                &Spec::new(
                    PathBuf::new(),
                    PathBuf::new(),
                    TimeOfDay { hour: 0, minute: 0 },
                )
                .with_label(label),
            );
            if host
                .run("schtasks", &["/Query", "/TN", &name])
                .is_ok_and(|o| o.ok)
            {
                let o = host.run("schtasks", &["/Delete", "/TN", &name, "/F"])?;
                if !o.ok {
                    return Err(failed("schtasks", &o));
                }
                was = true;
            }
        }
        Mechanism::Systemd => {
            let timer = format!("{}.timer", unit_name(label));
            let files = [
                host.unit_path(label, "timer"),
                host.unit_path(label, "service"),
            ];
            if files.iter().any(|f| f.exists()) {
                // Already stopped or never enabled is fine.
                let _ = host.run("systemctl", &["--user", "disable", "--now", &timer]);
                for f in &files {
                    if f.exists() {
                        std::fs::remove_file(f).map_err(|e| io(f.display(), &e))?;
                    }
                }
                let _ = host.run("systemctl", &["--user", "daemon-reload"]);
                was = true;
            }
        }
        Mechanism::Cron => {}
    }
    Ok(was)
}

impl Spec {
    fn with_label(mut self, label: &str) -> Spec {
        self.label = label.to_string();
        self
    }
}

/// What is installed for `label`, read from the system.
pub fn status(host: &Host<'_>, label: &str) -> Result<Status> {
    let mechanism = mechanism_of(host);
    let mut st = Status {
        installed: false,
        mechanism,
        at: None,
        file: None,
        index_dir: None,
        active: None,
        crontab_line: None,
    };
    match mechanism {
        Mechanism::Launchd => {
            let path = host.plist_path(label);
            if let Ok(text) = std::fs::read_to_string(&path) {
                st.installed = true;
                st.at = plist_time(&text).map(|t| t.to_string());
                st.index_dir = plist_arguments(&text)
                    .iter()
                    .position(|a| a == "--index-dir")
                    .and_then(|i| plist_arguments(&text).get(i + 1).map(PathBuf::from));
                st.file = Some(path);
                st.active = Some(
                    host.run(
                        "launchctl",
                        &["print", &format!("gui/{}/{label}", host.uid)],
                    )
                    .is_ok_and(|o| o.ok),
                );
            }
        }
        Mechanism::TaskScheduler => {
            let name = task_name(
                &Spec::new(
                    PathBuf::new(),
                    PathBuf::new(),
                    TimeOfDay { hour: 0, minute: 0 },
                )
                .with_label(label),
            );
            let o = host.run("schtasks", &["/Query", "/TN", &name, "/XML"])?;
            if o.ok {
                st.installed = true;
                st.active = Some(true);
                st.at = task_xml_time(&o.stdout).map(|t| t.to_string());
                st.index_dir = task_xml_index_dir(&o.stdout);
            }
        }
        Mechanism::Systemd => {
            let timer = host.unit_path(label, "timer");
            let service = host.unit_path(label, "service");
            if let Ok(text) = std::fs::read_to_string(&timer) {
                st.installed = true;
                st.at = systemd_time(&text).map(|t| t.to_string());
                st.index_dir = std::fs::read_to_string(&service)
                    .ok()
                    .and_then(|s| systemd_index_dir(&s));
                st.file = Some(timer);
                let name = format!("{}.timer", unit_name(label));
                st.active = Some(
                    host.run("systemctl", &["--user", "is-enabled", &name])
                        .is_ok_and(|o| o.ok),
                );
            }
        }
        Mechanism::Cron => {
            st.crontab_line = None;
        }
    }
    Ok(st)
}

/// For a system without systemd: the crontab line to add by hand.
pub fn crontab_line_for(spec: &Spec) -> String {
    cron_line(spec)
}

// ------------------------------------------------------------------------- reading what we wrote

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let rest = text.get(start..)?;
    rest.get(..rest.find(close)?)
}

/// The `<string>` items of the `ProgramArguments` array of an agent file this module wrote.
pub fn plist_arguments(text: &str) -> Vec<String> {
    let Some(array) = text
        .split_once("<key>ProgramArguments</key>")
        .and_then(|(_, rest)| between(rest, "<array>", "</array>"))
    else {
        return Vec::new();
    };
    array
        .split("<string>")
        .skip(1)
        .filter_map(|p| p.split_once("</string>").map(|(v, _)| unxml(v)))
        .collect()
}

fn plist_int(text: &str, key: &str) -> Option<u8> {
    let rest = text.split_once(&format!("<key>{key}</key>"))?.1;
    between(rest, "<integer>", "</integer>")?
        .trim()
        .parse()
        .ok()
}

fn plist_time(text: &str) -> Option<TimeOfDay> {
    Some(TimeOfDay {
        hour: plist_int(text, "Hour")?,
        minute: plist_int(text, "Minute")?,
    })
}

fn systemd_time(timer: &str) -> Option<TimeOfDay> {
    let line = timer.lines().find_map(|l| l.strip_prefix("OnCalendar="))?;
    let time = line.split_whitespace().nth(1)?;
    TimeOfDay::parse(time.get(..5)?).ok()
}

fn systemd_index_dir(service: &str) -> Option<PathBuf> {
    let exec = service.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    let args: Vec<&str> = exec.split("\" \"").collect();
    let dir = args.last()?.trim_end_matches('"');
    Some(PathBuf::from(
        dir.replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .replace("%%", "%")
            .replace("$$", "$"),
    ))
}

fn task_xml_time(xml: &str) -> Option<TimeOfDay> {
    let start = between(xml, "<StartBoundary>", "</StartBoundary>")?;
    let time = start.split_once('T')?.1;
    TimeOfDay::parse(time.get(..5)?).ok()
}

fn task_xml_index_dir(xml: &str) -> Option<PathBuf> {
    let args = unxml(between(xml, "<Arguments>", "</Arguments>")?);
    let after = args.split_once("--index-dir")?.1.trim();
    Some(PathBuf::from(after.trim_matches('"').replace("\\\"", "\"")))
}

/// Where the log of the scheduled runs is written.
pub fn log_file(index_dir: &Path) -> PathBuf {
    index_dir.join("schedule.log")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use std::cell::RefCell;

    fn spec() -> Spec {
        Spec::new(
            PathBuf::from("/Applications/Fetlar & Co/fetlar"),
            PathBuf::from("/Users/ann/Library/Application Support/Fetlar/index"),
            TimeOfDay {
                hour: 2,
                minute: 30,
            },
        )
    }

    #[test]
    fn times_are_parsed_strictly() {
        assert_eq!(
            TimeOfDay::parse("02:30").unwrap(),
            TimeOfDay {
                hour: 2,
                minute: 30
            }
        );
        assert_eq!(TimeOfDay::parse("2:05").unwrap().to_string(), "02:05");
        assert_eq!(TimeOfDay::parse(" 23:59 ").unwrap().hour, 23);
        for bad in [
            "", "24:00", "12:60", "1230", "12:5", "ab:cd", "-1:00", "1:2:3", "123:00", "+1:00",
        ] {
            assert!(TimeOfDay::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn launchd_plist_runs_the_update_at_the_time() {
        let text = launchd_plist(&spec());
        assert!(text.contains("<string>com.fetlar.index-update</string>"));
        assert!(text.contains("<integer>2</integer>") && text.contains("<integer>30</integer>"));
        // Paths are escaped, and read back whole.
        assert!(text.contains("Fetlar &amp; Co/fetlar"));
        assert_eq!(
            plist_arguments(&text),
            [
                "/Applications/Fetlar & Co/fetlar",
                "index",
                "update",
                "--index-dir",
                "/Users/ann/Library/Application Support/Fetlar/index"
            ]
        );
        assert_eq!(
            plist_time(&text),
            Some(TimeOfDay {
                hour: 2,
                minute: 30
            })
        );
        assert!(text.contains("schedule.log"));
    }

    #[test]
    fn windows_task_is_a_daily_limited_user_task() {
        let mut s = spec();
        s.exe = PathBuf::from("C:\\Program Files\\Fetlar\\fetlar.exe");
        s.index_dir = PathBuf::from("C:\\Users\\ann\\AppData\\Local\\Fetlar\\index");
        let a = schtasks_create(&s, Path::new("C:\\Temp\\task.xml"));
        assert_eq!(
            a,
            [
                "/Create",
                "/TN",
                "Fetlar\\IndexUpdate",
                "/XML",
                "C:\\Temp\\task.xml",
                "/F"
            ]
        );
        // No /RU or /RP: the task belongs to the person who runs this, with no password asked.
        assert!(!a.iter().any(|x| x == "/RU" || x == "/RP"));
        let def = task_xml(&s).unwrap();
        // A run missed because the computer was off happens when it is next on.
        assert!(
            def.contains("<StartWhenAvailable>true</StartWhenAvailable>"),
            "{def}"
        );
        assert!(
            def.contains("<LogonType>InteractiveToken</LogonType>")
                && def.contains("<RunLevel>LeastPrivilege</RunLevel>"),
            "{def}"
        );
        assert!(def.contains("<ScheduleByDay>") && def.contains("2026-01-01T02:30:00"));
        assert!(
            def.contains("<Command>C:\\Program Files\\Fetlar\\fetlar.exe</Command>"),
            "{def}"
        );
        assert!(
            def.contains(
                "<Arguments>index update --index-dir C:\\Users\\ann\\AppData\\Local\\Fetlar\\index</Arguments>"
            ),
            "{def}"
        );
        assert_eq!(
            task_xml_time(&def),
            Some(TimeOfDay {
                hour: 2,
                minute: 30
            })
        );
        assert_eq!(task_xml_index_dir(&def), Some(s.index_dir.clone()));
        // A folder with a space and an ampersand is quoted and escaped, and reads back.
        let mut odd = s.clone();
        odd.index_dir = PathBuf::from("C:\\Users\\ann\\My & Index");
        let def = task_xml(&odd).unwrap();
        assert!(def.contains("&amp;") && def.contains("&quot;C:"), "{def}");
        assert_eq!(task_xml_index_dir(&def), Some(odd.index_dir.clone()));
        // UTF-16 little endian with a byte order mark, as schtasks reads it.
        let bytes = task_xml_bytes("<a>é</a>");
        assert_eq!(bytes[..4], [0xFF, 0xFE, b'<', 0]);
        assert_eq!(bytes.len(), 2 + 2 * "<a>é</a>".chars().count());
        s.index_dir = PathBuf::from(format!("C:\\{}", "x".repeat(33_000)));
        assert!(task_xml(&s).is_err());
        let xml = "<Task><Triggers><CalendarTrigger><StartBoundary>2026-11-28T02:30:00</StartBoundary></CalendarTrigger></Triggers><Actions><Exec><Arguments>index update --index-dir \"C:\\Users\\ann\\My Index\"</Arguments></Exec></Actions></Task>";
        assert_eq!(
            task_xml_time(xml),
            Some(TimeOfDay {
                hour: 2,
                minute: 30
            })
        );
        assert_eq!(
            task_xml_index_dir(xml),
            Some(PathBuf::from("C:\\Users\\ann\\My Index"))
        );
    }

    #[test]
    fn systemd_units_and_the_cron_fallback() {
        let s = spec();
        let service = systemd_service(&s);
        assert!(service.contains(
            "ExecStart=\"/Applications/Fetlar & Co/fetlar\" \"index\" \"update\" \"--index-dir\" \"/Users/ann/Library/Application Support/Fetlar/index\""
        ));
        assert!(service.contains("Type=oneshot"));
        let timer = systemd_timer(&s);
        assert!(timer.contains("OnCalendar=*-*-* 02:30:00") && timer.contains("Persistent=true"));
        assert_eq!(
            systemd_time(&timer),
            Some(TimeOfDay {
                hour: 2,
                minute: 30
            })
        );
        assert_eq!(
            systemd_index_dir(&service),
            Some(PathBuf::from(
                "/Users/ann/Library/Application Support/Fetlar/index"
            ))
        );
        assert_eq!(
            cron_line(&s),
            "30 2 * * * '/Applications/Fetlar & Co/fetlar' 'index' 'update' '--index-dir' '/Users/ann/Library/Application Support/Fetlar/index'"
        );
        let mut odd = s;
        odd.index_dir = PathBuf::from("/tmp/it's 100%");
        assert!(cron_line(&odd).ends_with("'/tmp/it'\\''s 100%'"));
        assert!(systemd_service(&odd).contains("it's 100%%"));
    }

    #[test]
    fn unsafe_specs_are_refused() {
        let mut s = spec();
        s.index_dir = PathBuf::from("relative/dir");
        assert!(s.check().is_err());
        s.index_dir = PathBuf::from("/a\nb");
        assert!(s.check().is_err());
        let mut s = spec();
        s.label = "a b".into();
        assert!(s.check().is_err());
        s.label = String::new();
        assert!(s.check().is_err());
    }

    // ---- install, status, remove with a fake system

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        /// Programs that fail, by `program arg` prefix.
        fail: Vec<&'static str>,
        loaded: RefCell<bool>,
        /// The first this many `launchctl bootstrap` calls fail (launchd still busy).
        bootstrap_busy: RefCell<u32>,
        pauses: RefCell<u32>,
    }

    impl Runner for Fake {
        fn pause(&self, _d: std::time::Duration) {
            *self.pauses.borrow_mut() += 1;
        }

        fn run(&self, program: &str, args: &[String]) -> std::io::Result<Output> {
            let line = format!("{program} {}", args.join(" "));
            self.calls.borrow_mut().push(line.clone());
            let mut ok = !self.fail.iter().any(|f| line.starts_with(f));
            if line.starts_with("launchctl bootstrap") {
                let mut busy = self.bootstrap_busy.borrow_mut();
                if *busy > 0 {
                    *busy -= 1;
                    ok = false;
                } else if ok {
                    *self.loaded.borrow_mut() = true;
                }
            }
            if line.starts_with("launchctl bootout") {
                ok = ok && *self.loaded.borrow();
                *self.loaded.borrow_mut() = false;
            }
            if line.starts_with("launchctl print") {
                ok = ok && *self.loaded.borrow();
            }
            Ok(Output {
                ok,
                stdout: String::new(),
                stderr: if ok { String::new() } else { "nope".into() },
            })
        }
    }

    struct Home(PathBuf);
    impl Home {
        fn new(tag: &str) -> Home {
            let p = std::env::temp_dir().join(format!("fetlar-sched-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Home(std::fs::canonicalize(&p).unwrap())
        }
        fn spec(&self) -> Spec {
            let idx = self.0.join("idx");
            crate::IndexStore::open(&idx, crate::OpenMode::Create).unwrap();
            Spec::new(
                self.0.join("bin").join("fetlar"),
                idx,
                TimeOfDay {
                    hour: 2,
                    minute: 30,
                },
            )
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn host<'a>(home: &Home, platform: Platform, r: &'a Fake) -> Host<'a> {
        Host {
            platform,
            home: home.0.clone(),
            uid: "501".into(),
            runner: r,
        }
    }

    #[test]
    fn launchd_install_is_private_idempotent_and_removable() {
        let home = Home::new("mac");
        let r = Fake::default();
        let h = host(&home, Platform::MacOs, &r);
        let s = home.spec();
        let st = install(&h, &s).unwrap();
        let plist = home
            .0
            .join("Library/LaunchAgents/com.fetlar.index-update.plist");
        assert!(st.installed && st.active == Some(true));
        assert_eq!(st.at.as_deref(), Some("02:30"));
        assert_eq!(st.index_dir.as_deref(), Some(s.index_dir.as_path()));
        assert_eq!(st.file.as_deref(), Some(plist.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&plist).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        // Again, with another time: one agent, the new time, loaded again.
        let mut later = s.clone();
        later.at = TimeOfDay { hour: 4, minute: 5 };
        let st = install(&h, &later).unwrap();
        assert_eq!(st.at.as_deref(), Some("04:05"));
        assert_eq!(
            std::fs::read_dir(home.0.join("Library/LaunchAgents"))
                .unwrap()
                .count(),
            1
        );
        let calls = r.calls.borrow().join("\n");
        assert_eq!(calls.matches("launchctl bootstrap gui/501").count(), 2);
        assert!(calls.contains("launchctl bootout gui/501/com.fetlar.index-update"));
        // Remove, then remove again.
        assert!(remove(&h, LABEL).unwrap());
        assert!(!plist.exists());
        assert!(!remove(&h, LABEL).unwrap());
        assert!(!status(&h, LABEL).unwrap().installed);
    }

    #[test]
    fn a_failing_system_command_is_reported_and_leaves_no_half_state_claimed() {
        let home = Home::new("macfail");
        let r = Fake {
            fail: vec!["launchctl bootstrap"],
            ..Fake::default()
        };
        let h = host(&home, Platform::MacOs, &r);
        let err = install(&h, &home.spec()).unwrap_err();
        assert!(
            err.to_string().contains("launchctl bootstrap failed"),
            "{err}"
        );
    }

    #[test]
    fn a_busy_launchd_is_waited_for_and_the_old_schedule_is_never_lost() {
        let home = Home::new("macbusy");
        let plist = home
            .0
            .join("Library/LaunchAgents/com.fetlar.index-update.plist");
        // Busy for two tries, then it loads: one install, two waits, the new time kept.
        let r = Fake {
            bootstrap_busy: RefCell::new(2),
            ..Fake::default()
        };
        let h = host(&home, Platform::MacOs, &r);
        let st = install(&h, &home.spec()).unwrap();
        assert!(st.installed && st.active == Some(true));
        assert_eq!(*r.pauses.borrow(), 2);
        // Later it stays busy for good: the error is reported, the agent that was there is put back.
        let before = std::fs::read(&plist).unwrap();
        let busy = Fake {
            bootstrap_busy: RefCell::new(100),
            ..Fake::default()
        };
        let h = host(&home, Platform::MacOs, &busy);
        let mut later = home.spec();
        later.at = TimeOfDay { hour: 5, minute: 5 };
        let err = install(&h, &later).unwrap_err();
        assert!(
            err.to_string().contains("launchctl bootstrap failed"),
            "{err}"
        );
        assert_eq!(*busy.pauses.borrow(), BOOTSTRAP_RETRIES_MS.len() as u32);
        assert_eq!(std::fs::read(&plist).unwrap(), before);
    }

    #[test]
    fn nothing_is_installed_without_an_index() {
        let home = Home::new("noindex");
        let r = Fake::default();
        let h = host(&home, Platform::MacOs, &r);
        let mut s = home.spec();
        s.index_dir = home.0.join("no-such-index");
        assert!(matches!(install(&h, &s), Err(Error::NoIndex(_))));
        assert!(r.calls.borrow().is_empty());
        assert!(!home.0.join("Library").exists());
    }

    #[test]
    fn windows_install_and_remove_use_schtasks_only() {
        let home = Home::new("win");
        let r = Fake::default();
        let h = host(&home, Platform::Windows, &r);
        let mut s = home.spec();
        // The generated command line is checked without a real drive.
        s.exe = home.0.join("fetlar.exe");
        install(&h, &s).unwrap();
        let calls = r.calls.borrow().clone();
        assert!(
            calls[0].starts_with("schtasks /Create /TN Fetlar\\IndexUpdate /XML"),
            "{calls:?}"
        );
        drop(calls);
        assert!(remove(&h, LABEL).unwrap());
        let calls = r.calls.borrow().join("\n");
        assert!(calls.contains("schtasks /Delete /TN Fetlar\\IndexUpdate /F"));
        // Nothing is written to the home folder on Windows.
        assert!(!home.0.join("Library").exists() && !home.0.join(".config").exists());
    }

    #[test]
    fn linux_uses_a_systemd_user_timer_or_falls_back_to_cron() {
        let home = Home::new("linux");
        let r = Fake::default();
        let h = host(&home, Platform::Other, &r);
        let s = home.spec();
        let st = install(&h, &s).unwrap();
        assert!(st.installed && st.mechanism == Mechanism::Systemd);
        let dir = home.0.join(".config/systemd/user");
        assert!(
            dir.join("fetlar-index-update.service").exists()
                && dir.join("fetlar-index-update.timer").exists()
        );
        let calls = r.calls.borrow().join("\n");
        assert!(calls.contains("systemctl --user enable --now fetlar-index-update.timer"));
        assert!(remove(&h, LABEL).unwrap());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // No systemd --user: nothing is written; the caller shows the crontab line.
        let r = Fake {
            fail: vec!["systemctl --user --version"],
            ..Fake::default()
        };
        let h = host(&home, Platform::Other, &r);
        let st = install(&h, &s).unwrap();
        assert!(!st.installed && st.mechanism == Mechanism::Cron);
        assert!(st
            .crontab_line
            .as_deref()
            .is_some_and(|l| l.starts_with("30 2 * * * ")));
        assert!(crontab_line_for(&s).starts_with("30 2 * * * "));
        assert!(!dir.join("fetlar-index-update.timer").exists());
    }
}
