//! Talking to the operating system about power and disks: keeping the
//! computer awake while downloads run, free space on the download drive, and
//! sleeping or shutting down when the queue is done.
//!
//! On Android the app cannot put the device to sleep or shut it down, and the
//! download service (see `android.rs`) holds the wake lock: here keeping
//! awake is only the wish, which the service follows.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

/// What to do once every download has finished.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WhenDone {
    #[default]
    Nothing,
    Quit,
    Sleep,
    Shutdown,
}

/// Free bytes for the user on the drive holding `path` (or its nearest
/// existing parent). None when it cannot be told.
pub fn free_space(path: &Path) -> Option<u64> {
    let mut dir = path;
    while !dir.exists() {
        dir = dir.parent()?;
    }
    imp::free_space(dir)
}

/// Whether the computer runs on its battery now. False when it cannot be told.
pub fn on_battery() -> bool {
    imp::on_battery()
}

/// Whether the power supplies of Linux, one folder each, say that a battery of
/// the computer is being emptied. (A mouse's battery says it is a device's.)
#[cfg(any(
    all(
        unix,
        not(any(target_os = "macos", target_os = "android", target_os = "ios"))
    ),
    test
))]
fn discharging(supplies: &Path) -> bool {
    let entries = std::fs::read_dir(supplies).into_iter().flatten().flatten();
    entries.map(|e| e.path()).any(|supply| {
        let says = |file: &str| std::fs::read_to_string(supply.join(file)).unwrap_or_default();
        says("type").trim() == "Battery"
            && says("scope").trim() != "Device"
            && says("status").trim() == "Discharging"
    })
}

/// Whether macOS says (`pmset -g batt`) that it draws from the battery.
#[cfg(any(target_os = "macos", test))]
fn drawing_from_battery(pmset: &str) -> bool {
    pmset.contains("'Battery Power'")
}

/// Keeps the computer from sleeping while held. Dropping or `set(false)`
/// lets it sleep again. The display may still turn off.
#[derive(Default)]
pub struct KeepAwake {
    inner: parking_lot::Mutex<imp::Awake>,
}

impl KeepAwake {
    pub fn set(&self, on: bool) {
        let mut inner = self.inner.lock();
        if on {
            inner.hold();
        } else {
            inner.release();
        }
    }

    pub fn is_held(&self) -> bool {
        self.inner.lock().held()
    }
}

/// Whether this system has what keeping awake, sleep and shut down need. A
/// Linux without systemd (some distributions, WSL) has not.
pub fn has_power_control() -> bool {
    #[cfg(target_os = "linux")]
    return runs_systemd(Path::new("/run/systemd/system"));
    #[cfg(not(target_os = "linux"))]
    true
}

/// systemd makes this folder while it runs.
#[cfg(any(target_os = "linux", test))]
fn runs_systemd(folder: &Path) -> bool {
    folder.is_dir()
}

/// Whether this system can sleep or shut down for the app.
pub const CAN_POWER_OFF: bool = !cfg!(any(target_os = "android", target_os = "ios"));

/// Starts sleep or shutdown. Quit is handled by the app itself.
pub fn perform(action: WhenDone) -> Result<(), String> {
    perform_with(command_for(action), start)
}

/// `perform` with what starts the program: a test never starts the real ones.
fn perform_with(
    command: Result<Option<SystemCommand>, String>,
    start: impl FnOnce(&str, &[&str]) -> Result<(), String>,
) -> Result<(), String> {
    match command? {
        Some((program, args)) => start(program, &args),
        None => Ok(()),
    }
}

/// The program an action runs, or None when it needs none.
fn command_for(action: WhenDone) -> Result<Option<SystemCommand>, String> {
    let command = match action {
        WhenDone::Nothing | WhenDone::Quit => return Ok(None),
        WhenDone::Sleep => imp::sleep_command(),
        WhenDone::Shutdown => imp::shutdown_command(),
    };
    supported(command)
}

/// Phones have no such program.
fn supported(command: Option<SystemCommand>) -> Result<Option<SystemCommand>, String> {
    command.map(Some).ok_or_else(|| "not-supported".into())
}

type SystemCommand = (&'static str, Vec<&'static str>);

/// A program of Windows by its whole path: by its name alone, one of that name
/// in the app's own folder would be started (a portable app beside downloads).
#[cfg(windows)]
pub fn system_program(name: &str) -> std::path::PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into());
    std::path::Path::new(&windows).join("System32").join(name)
}

#[cfg(not(windows))]
fn system_program(name: &str) -> &str {
    name
}

/// Starts a program of the system without waiting for it.
fn start(program: &str, args: &[&str]) -> Result<(), String> {
    Command::new(system_program(program))
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::mpsc;

    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }

    #[repr(C)]
    #[derive(Default)]
    struct PowerStatus {
        /// 0 while the computer is not plugged in.
        ac_line: u8,
        flags: u8,
        percent: u8,
        saver: u8,
        lifetime: u32,
        full_lifetime: u32,
    }

    pub fn on_battery() -> bool {
        let mut status = PowerStatus::default();
        // SAFETY: a pointer to a local of the size Windows writes.
        let told = unsafe { GetSystemPowerStatus(&mut status) };
        told != 0 && status.ac_line == 0
    }

    pub fn sleep_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some((
            "rundll32.exe",
            vec!["powrprof.dll,SetSuspendState", "0,1,0"],
        ))
    }
    pub fn shutdown_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some((
            "shutdown.exe",
            vec![
                "/s",
                "/t",
                "30",
                "/c",
                "Pawchive Downloader finished its downloads.",
            ],
        ))
    }

    pub fn free_space(dir: &Path) -> Option<u64> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: a valid, NUL-terminated wide string and out pointers to locals.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }

    /// The execution state belongs to a thread, so one thread holds it.
    #[derive(Default)]
    pub struct Awake {
        stop: Option<mpsc::Sender<()>>,
    }

    impl Awake {
        pub fn hold(&mut self) {
            if self.stop.is_some() {
                return;
            }
            let (tx, rx) = mpsc::channel::<()>();
            let spawned = std::thread::Builder::new()
                .name("keep-awake".into())
                .spawn(move || {
                    // SAFETY: plain flag values; no pointers involved.
                    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                    let _ = rx.recv();
                    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
                });
            if spawned.is_ok() {
                self.stop = Some(tx);
            }
        }
        pub fn release(&mut self) {
            if let Some(tx) = self.stop.take() {
                let _ = tx.send(());
            }
        }
        pub fn held(&self) -> bool {
            self.stop.is_some()
        }
    }

    impl Drop for Awake {
        fn drop(&mut self) {
            self.release();
        }
    }
}

/// Free bytes for the user on the file system holding `dir`.
#[cfg(unix)]
fn statvfs_free(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a pointer to a zeroed local struct.
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    (rc == 0).then(|| (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
mod imp {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    #[cfg(target_os = "macos")]
    pub fn sleep_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some(("pmset", vec!["sleepnow"]))
    }
    #[cfg(target_os = "macos")]
    pub fn shutdown_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some((
            "osascript",
            vec!["-e", "tell application \"System Events\" to shut down"],
        ))
    }
    #[cfg(not(target_os = "macos"))]
    pub fn sleep_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some(("systemctl", vec!["suspend"]))
    }
    #[cfg(not(target_os = "macos"))]
    pub fn shutdown_command() -> Option<(&'static str, Vec<&'static str>)> {
        Some(("systemctl", vec!["poweroff"]))
    }

    pub fn free_space(dir: &Path) -> Option<u64> {
        super::statvfs_free(dir)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn on_battery() -> bool {
        super::discharging(Path::new("/sys/class/power_supply"))
    }

    #[cfg(target_os = "macos")]
    pub fn on_battery() -> bool {
        let said = Command::new("pmset").args(["-g", "batt"]).output();
        said.is_ok_and(|o| super::drawing_from_battery(&String::from_utf8_lossy(&o.stdout)))
    }

    /// A helper process that blocks sleep while it runs.
    #[derive(Default)]
    pub struct Awake {
        child: Option<Child>,
    }

    impl Awake {
        pub fn hold(&mut self) {
            if self.child.is_some() {
                return;
            }
            let pid = std::process::id().to_string();
            #[cfg(target_os = "macos")]
            let command = Command::new("caffeinate")
                .args(["-i", "-w", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            #[cfg(not(target_os = "macos"))]
            let command = {
                let _ = &pid;
                Command::new("systemd-inhibit")
                    .args([
                        "--what=sleep:idle",
                        "--who=Pawchive Downloader",
                        "--why=Downloading",
                        "--mode=block",
                        "sleep",
                        "infinity",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            };
            self.child = command.ok();
        }
        pub fn release(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        pub fn held(&self) -> bool {
            self.child.is_some()
        }
    }

    impl Drop for Awake {
        fn drop(&mut self) {
            self.release();
        }
    }
}

/// Phones and tablets: no sleep or shutdown for apps, and the wake lock lives
/// in the download service, which reads `KeepAwake::is_held`.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod imp {
    use std::path::Path;

    pub fn sleep_command() -> Option<(&'static str, Vec<&'static str>)> {
        None
    }
    pub fn shutdown_command() -> Option<(&'static str, Vec<&'static str>)> {
        None
    }

    pub fn free_space(dir: &Path) -> Option<u64> {
        super::statvfs_free(dir)
    }

    /// (Nothing on phones asks.)
    pub fn on_battery() -> bool {
        false
    }

    #[derive(Default)]
    pub struct Awake {
        held: bool,
    }

    impl Awake {
        pub fn hold(&mut self) {
            self.held = true;
        }
        pub fn release(&mut self) {
            self.held = false;
        }
        pub fn held(&self) -> bool {
            self.held
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_free_space_of_existing_and_missing_folders() {
        let dir = std::env::temp_dir();
        let free = free_space(&dir).expect("free space of the temp folder");
        assert!(free > 0);
        let missing = dir.join("pawchive-no-such-folder").join("deeper");
        assert_eq!(free_space(&missing).map(|f| f > 0), Some(true));
    }

    #[test]
    fn holds_and_releases_the_awake_state() {
        let awake = KeepAwake::default();
        awake.set(true);
        awake.set(true);
        awake.set(false);
        assert!(!awake.is_held());
    }

    #[test]
    fn a_linux_without_systemd_has_no_power_control() {
        let dir = tempfile::tempdir().unwrap();
        assert!(runs_systemd(dir.path()));
        assert!(!runs_systemd(&dir.path().join("system")));
        #[cfg(not(target_os = "linux"))]
        assert!(has_power_control());
        #[cfg(target_os = "linux")]
        assert_eq!(
            has_power_control(),
            Path::new("/run/systemd/system").is_dir()
        );
    }

    #[test]
    fn nothing_and_quit_start_no_program() {
        for action in [WhenDone::Nothing, WhenDone::Quit] {
            assert_eq!(command_for(action), Ok(None));
            assert_eq!(perform(action), Ok(()));
        }
    }

    /// Only the command is looked at: it is never started here.
    #[cfg(windows)]
    #[test]
    fn sleep_and_shutdown_know_their_program() {
        let (program, args) = command_for(WhenDone::Sleep).unwrap().unwrap();
        assert_eq!(program, "rundll32.exe");
        assert_eq!(args[0], "powrprof.dll,SetSuspendState");
        let (program, args) = command_for(WhenDone::Shutdown).unwrap().unwrap();
        assert_eq!(program, "shutdown.exe");
        assert_eq!(&args[..3], ["/s", "/t", "30"], "time to save and cancel");
    }

    /// What would be started is noted instead: this computer stays on.
    #[test]
    fn the_program_of_an_action_is_started_with_its_words() {
        let mut started = Vec::new();
        let mut note = |program: &str, args: &[&str]| {
            started.push(format!("{program} {}", args.join(" ")));
            Ok(())
        };
        let command = Ok(Some(("halt", vec!["-n", "now"])));
        assert_eq!(perform_with(command, &mut note), Ok(()));
        assert_eq!(perform_with(Ok(None), &mut note), Ok(()));
        assert_eq!(
            perform_with(Err("not-supported".into()), &mut note),
            Err("not-supported".into())
        );
        assert_eq!(started, ["halt -n now"]);
        assert_eq!(supported(None), Err("not-supported".into()));
    }

    #[test]
    fn a_program_that_cannot_start_is_named() {
        let error = start("pawchive-no-such-program", &[]).unwrap_err();
        assert!(error.starts_with("pawchive-no-such-program: "), "{error}");
        #[cfg(windows)]
        assert_eq!(start("cmd.exe", &["/c", "exit"]), Ok(()));
        #[cfg(unix)]
        assert_eq!(start("true", &[]), Ok(()));
    }

    #[test]
    fn a_battery_that_is_being_emptied_is_told() {
        // Whatever this computer says.
        let _ = on_battery();
        let dir = tempfile::tempdir().unwrap();
        assert!(!discharging(&dir.path().join("none")));
        let supply = |name: &str, files: &[(&str, &str)]| {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            for (file, says) in files {
                std::fs::write(folder.join(file), format!("{says}\n")).unwrap();
            }
        };
        supply("AC", &[("type", "Mains")]);
        supply("BAT0", &[("type", "Battery"), ("status", "Charging")]);
        supply(
            "mouse",
            &[
                ("type", "Battery"),
                ("scope", "Device"),
                ("status", "Discharging"),
            ],
        );
        assert!(!discharging(dir.path()));
        supply("BAT1", &[("type", "Battery"), ("status", "Discharging")]);
        assert!(discharging(dir.path()));
        assert!(drawing_from_battery(
            "Now drawing from 'Battery Power'\n -InternalBattery-0"
        ));
        assert!(!drawing_from_battery("Now drawing from 'AC Power'\n"));
    }

    #[test]
    fn a_path_with_no_existing_parent_has_no_free_space_to_tell() {
        assert_eq!(
            free_space(Path::new("pawchive-no-such-folder/deeper")),
            None
        );
    }
}
