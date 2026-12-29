//! The few operating system calls the standard library does not offer.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}

/// Ends the run as Ctrl+C does.
pub fn interrupt() {
    INTERRUPTED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;

    const SIGHUP: i32 = 1;
    const SIGINT: i32 = 2;
    const SIGKILL: i32 = 9;
    const SIGTERM: i32 = 15;
    const SIG_DFL: usize = 0;

    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
        fn kill(pid: i32, signum: i32) -> i32;
    }

    extern "C" fn on_signal(signum: i32) {
        INTERRUPTED.store(true, Ordering::Relaxed);
        // A second signal ends the process at once.
        unsafe { signal(signum, SIG_DFL) };
    }

    pub fn catch_interrupts() {
        let handler = on_signal as extern "C" fn(i32) as usize;
        for signum in [SIGHUP, SIGINT, SIGTERM] {
            unsafe { signal(signum, handler) };
        }
    }

    pub fn new_group(command: &mut Command) {
        command.process_group(0);
    }

    pub fn kill_group(pid: u32) {
        if let Ok(pid) = i32::try_from(pid) {
            unsafe { kill(-pid, SIGKILL) };
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;

    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    unsafe extern "system" fn on_event(_event: u32) -> i32 {
        // Not handled the second time: the default handler then ends the process.
        i32::from(!INTERRUPTED.swap(true, Ordering::Relaxed))
    }

    pub fn catch_interrupts() {
        unsafe { SetConsoleCtrlHandler(Some(on_event), 1) };
    }

    pub fn new_group(command: &mut Command) {
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }

    pub fn kill_group(pid: u32) {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub use imp::*;

/// Lets only the user read a file or open a folder.
pub fn make_private(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if path.is_dir() { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    // On Windows the folder inherits the rights of the user's folder.
    let _ = path;
    Ok(())
}

/// Whether `program` can be found through `PATH`.
pub fn on_path(program: &str) -> bool {
    let file = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(&file).is_file()))
}

/// Finds a program including script wrappers.
#[cfg(windows)]
pub fn resolve_script(program: &str) -> Option<std::path::PathBuf> {
    // `npx` and similar tools are .cmd files, which CreateProcess does not find by bare name.
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| ["exe", "cmd", "bat"].map(|ext| dir.join(format!("{program}.{ext}"))))
        .find(|file| file.is_file())
}

pub fn command(program: &str) -> Command {
    #[cfg(windows)]
    let mut command = resolve_script(program).map_or_else(|| Command::new(program), Command::new);
    #[cfg(not(windows))]
    let mut command = Command::new(program);
    // Nobody answers the questions of a program that an agent starts.
    command.stdin(Stdio::null());
    command.env_remove(crate::docker::ATTENDED).env_remove(crate::docker::WEB);
    command
}

/// Opens a page with `$BROWSER` or the system's default.
pub fn open_browser(url: &str) {
    // The address may come from a container or a server, and other schemes start programs.
    if !["http://", "https://"].iter().any(|scheme| url.starts_with(scheme)) {
        return;
    }
    let custom = std::env::var("BROWSER").unwrap_or_default();
    let (program, args): (&str, &[&str]) = if !custom.is_empty() {
        (&custom, &[])
    } else if cfg!(windows) {
        // Not `cmd /c start`, which would interpret the `&` in the address.
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_vendor = "apple") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut command = command(program);
    command.args(args).arg(url).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}
