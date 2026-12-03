//! The file manager, notifications and power management of the desktop,
//! through the programs it comes with. They run beside the app and never hold
//! it up.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::managed_tools::tools_root;
use crate::services::desktop::Desktop;

#[derive(Debug, Default)]
pub struct SystemDesktop {
    awake: Arc<Mutex<Awake>>,
}

impl Desktop for SystemDesktop {
    fn show_in_folder(&self, path: &Path) {
        run_first(show_commands(path));
    }

    fn notify(&self, title: &str, text: &str) {
        run_first(notify_commands(title, text));
    }

    fn keep_awake(&self, why: Option<&str>) {
        if let Some(why) = why {
            tracing::info!("Keeping the computer awake: {why}");
        }
        hold(&self.awake, why.map(awake_commands).unwrap_or_default());
    }

    fn open_link(&self, link: &str) {
        run_first(link_commands(link));
    }
}

/// A program that keeps the computer awake for as long as it runs.
#[derive(Debug, Default)]
struct Awake {
    /// Counts what was asked for; a program that starts late for an earlier
    /// request is stopped again.
    request: u64,
    held: Option<Child>,
}

/// Lets go of what keeps the computer awake, and starts the first of
/// `commands` that keeps running instead.
fn hold(awake: &Arc<Mutex<Awake>>, commands: Vec<Command>) {
    let request = {
        let Ok(mut awake) = awake.lock() else {
            return;
        };
        awake.request += 1;
        stop(awake.held.take());
        awake.request
    };
    if commands.is_empty() {
        return;
    }
    let awake = awake.clone();
    std::thread::spawn(move || {
        let Some(child) = first_running(commands) else {
            tracing::debug!("The computer can't be kept awake on this desktop");
            return;
        };
        match awake.lock() {
            Ok(mut awake) if awake.request == request => awake.held = Some(child),
            _ => stop(Some(child)),
        }
    });
}

/// Starts each of `commands` until one doesn't end at once. They wait for
/// their input to end, which it does when Cliptera ends, however it ends.
fn first_running(commands: Vec<Command>) -> Option<Child> {
    for mut command in commands {
        let started = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = started else {
            continue;
        };
        std::thread::sleep(Duration::from_millis(300));
        if matches!(child.try_wait(), Ok(None)) {
            return Some(child);
        }
        let _ = child.wait();
    }
    None
}

fn stop(child: Option<Child>) {
    let Some(mut child) = child else {
        return;
    };
    drop(child.stdin.take());
    let _ = child.kill();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// Only sleep that comes by itself is asked to wait.
#[cfg(not(any(windows, target_os = "macos")))]
fn awake_commands(why: &str) -> Vec<Command> {
    let mut commands = Vec::new();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("GNOME"))
    {
        let mut session = command("gnome-session-inhibit");
        session
            .args(["--app-id=cliptera", "--inhibit=suspend"])
            .arg(format!("--reason={why}"))
            .arg("cat");
        commands.push(session);
    }
    // Weak blocks (systemd 257) don't stand in the way of the user.
    for mode in ["block-weak", "block"] {
        let mut logind = command("systemd-inhibit");
        logind
            .args(["--what=sleep:idle", "--who=Cliptera"])
            .arg(format!("--why={why}"))
            .arg(format!("--mode={mode}"))
            .arg("cat");
        commands.push(logind);
    }
    commands
}

#[cfg(target_os = "macos")]
fn awake_commands(_why: &str) -> Vec<Command> {
    let mut caffeinate = command("caffeinate");
    caffeinate
        .args(["-i", "-w"])
        .arg(std::process::id().to_string());
    vec![caffeinate]
}

/// Windows has no program for it: PowerShell asks the system itself, then
/// waits like `cat` for its input to end. The request ends with the process.
#[cfg(windows)]
fn awake_commands(_why: &str) -> Vec<Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut powershell = command("powershell");
    powershell
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
        ])
        .arg(encoded_command(AWAKE_SCRIPT))
        .creation_flags(CREATE_NO_WINDOW);
    vec![powershell]
}

/// ES_CONTINUOUS | ES_SYSTEM_REQUIRED: no sleep by itself; the screen may
/// still turn off.
#[cfg_attr(not(windows), allow(dead_code))]
const AWAKE_SCRIPT: &str = "\
Add-Type -Name Awake -Namespace Cliptera -MemberDefinition \
'[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint flags);'
[void][Cliptera.Awake]::SetThreadExecutionState([uint32]2147483649)
[void][Console]::In.ReadToEnd()
";

/// `script` as PowerShell's `-EncodedCommand` takes it: UTF-16LE in base64,
/// which no quoting rule of the command line can change.
#[cfg_attr(not(windows), allow(dead_code))]
fn encoded_command(script: &str) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0u32, |bits, (i, byte)| {
            bits | u32::from(*byte) << (16 - 8 * i)
        });
        for i in 0..4 {
            encoded.push(if i <= chunk.len() {
                char::from(DIGITS[(bits >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    encoded
}

/// Runs the first of `commands` that works, on a thread of its own.
fn run_first(commands: Vec<Command>) {
    std::thread::spawn(move || {
        for mut command in commands {
            let done = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if done.is_ok_and(|status| status.success()) {
                return;
            }
        }
        tracing::debug!("The desktop didn't respond");
    });
}

/// A program of the desktop. Cliptera's own media libraries are on the loader
/// path, where other programs must not find them.
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("DYLD_LIBRARY_PATH");
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", outside(&path, tools_root().ok()));
    }
    command
}

/// A search path without the folders inside `root`.
fn outside(path: &OsString, root: Option<PathBuf>) -> OsString {
    let Some(root) = root else {
        return path.clone();
    };
    let kept = std::env::split_paths(path).filter(|dir| !dir.starts_with(&root));
    std::env::join_paths(kept).unwrap_or_else(|_| path.clone())
}

/// `file://` address that is safe inside a quoted list.
#[cfg(not(any(windows, target_os = "macos")))]
fn address(path: &Path) -> Option<String> {
    let path = std::path::absolute(path).ok()?;
    let url = url::Url::from_file_path(path).ok()?;
    Some(url.as_str().replace('\'', "%27"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn show_commands(path: &Path) -> Vec<Command> {
    let mut commands = Vec::new();
    if let Some(address) = address(path).filter(|_| path.exists()) {
        let mut select = command("gdbus");
        select
            .args(["call", "--session", "--timeout", "5"])
            .args(["--dest", "org.freedesktop.FileManager1"])
            .args(["--object-path", "/org/freedesktop/FileManager1"])
            .args(["--method", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("['{address}']"))
            .arg("");
        commands.push(select);
    }
    if let Some(folder) = path.parent() {
        let mut open = command("xdg-open");
        open.arg(folder);
        commands.push(open);
    }
    commands
}

#[cfg(target_os = "macos")]
fn show_commands(path: &Path) -> Vec<Command> {
    let mut reveal = command("open");
    reveal.arg("-R").arg(path);
    let mut folder = command("open");
    folder.arg(path.parent().unwrap_or(path));
    vec![reveal, folder]
}

#[cfg(windows)]
fn show_commands(path: &Path) -> Vec<Command> {
    use std::os::windows::process::CommandExt;
    let mut select = command("explorer");
    select.raw_arg(format!("/select,\"{}\"", path.display()));
    vec![select]
}

#[cfg(not(any(windows, target_os = "macos")))]
fn notify_commands(title: &str, text: &str) -> Vec<Command> {
    let mut notify = command("notify-send");
    notify
        .args(["--app-name=Cliptera", "--icon=cliptera", "--"])
        .args([title, text]);
    vec![notify]
}

#[cfg(target_os = "macos")]
fn notify_commands(title: &str, text: &str) -> Vec<Command> {
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let mut notify = command("osascript");
    notify.arg("-e").arg(format!(
        "display notification \"{}\" with title \"{}\"",
        quoted(text),
        quoted(title)
    ));
    vec![notify]
}

#[cfg(windows)]
fn notify_commands(_title: &str, _text: &str) -> Vec<Command> {
    Vec::new()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn link_commands(link: &str) -> Vec<Command> {
    let mut open = command("xdg-open");
    open.arg(link);
    vec![open]
}

#[cfg(target_os = "macos")]
fn link_commands(link: &str) -> Vec<Command> {
    let mut open = command("open");
    open.arg(link);
    vec![open]
}

/// Hands the link to its program without a shell, which would take `&` as
/// the end of the command.
#[cfg(windows)]
fn link_commands(link: &str) -> Vec<Command> {
    let mut open = command("rundll32");
    open.arg("url.dll,FileProtocolHandler").arg(link);
    vec![open]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn other_programs_never_see_the_managed_tools() {
        let path = OsString::from("/data/tools/env/bin:/usr/bin:/data/toolsmith");
        assert_eq!(
            outside(&path, Some("/data/tools".into())),
            OsString::from("/usr/bin:/data/toolsmith")
        );
        assert_eq!(outside(&path, None), path);
        let command = command("true");
        assert!(command
            .get_envs()
            .any(|(name, value)| name == "LD_LIBRARY_PATH" && value.is_none()));
    }

    #[cfg(target_os = "linux")]
    fn running(awake: &Arc<Mutex<Awake>>) -> Option<u32> {
        // The program starts on a thread of its own.
        for _ in 0..50 {
            if let Some(child) = &awake.lock().unwrap().held {
                return Some(child.id());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn alive(pid: u32) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        !stat.is_empty() && !stat.contains(") Z ")
    }

    /// Waits a moment for it to end.
    #[cfg(target_os = "linux")]
    fn ends(pid: u32) -> bool {
        (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !alive(pid)
        })
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_first_program_that_keeps_running_is_held_until_let_go() {
        let awake = Arc::new(Mutex::new(Awake::default()));
        // One that ends at once is passed over.
        hold(&awake, vec![Command::new("true"), Command::new("cat")]);
        let held = running(&awake).expect("cat runs");
        assert!(alive(held));
        hold(&awake, Vec::new());
        assert!(awake.lock().unwrap().held.is_none());
        assert!(ends(held));
        // A request that is taken back before its program runs leaves nothing.
        hold(&awake, vec![Command::new("cat")]);
        hold(&awake, Vec::new());
        std::thread::sleep(Duration::from_millis(600));
        assert!(awake.lock().unwrap().held.is_none());
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn sleep_waits_only_where_the_desktop_lets_the_user_decide() {
        let commands = awake_commands("Recording");
        let last = commands.last().unwrap();
        assert_eq!(last.get_program(), "systemd-inhibit");
        let args: Vec<_> = last.get_args().collect();
        assert_eq!(args.last().unwrap(), &"cat");
        assert!(args.contains(&std::ffi::OsStr::new("--why=Recording")));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn file_names_can_not_break_out_of_their_quotes() {
        let odd = Path::new("/v/it's, ['a'] #1 بث.mp4");
        let address = address(odd).unwrap();
        assert!(address.starts_with("file:///v/it%27s"), "{address}");
        assert!(!address.contains(['\'', ' ', '#']), "{address}");
        // A file that is gone still opens its folder.
        let commands = show_commands(odd);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].get_program(), "xdg-open");
        // A title can't be read as an option.
        let notify = &notify_commands("--help", "x")[0];
        let args: Vec<_> = notify.get_args().collect();
        assert!(args[args.len() - 3] == "--" && args[args.len() - 2] == "--help");
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn links_open_in_the_program_the_desktop_has_for_them() {
        let link = "mailto:a@b.example?subject=a%20b&body=c";
        let commands = link_commands(link);
        assert_eq!(commands[0].get_program(), "xdg-open");
        assert_eq!(commands[0].get_args().collect::<Vec<_>>(), [link]);
    }

    #[test]
    fn powershell_gets_its_script_in_a_form_no_quoting_changes() {
        // What PowerShell's own documentation gives for `dir`.
        assert_eq!(encoded_command("dir"), "ZABpAHIA");
        assert_eq!(encoded_command(""), "");
        // Every length of the last group is padded right.
        assert_eq!(encoded_command("a"), "YQA=");
        assert_eq!(encoded_command("ab"), "YQBiAA==");
        assert!(AWAKE_SCRIPT.contains("SetThreadExecutionState([uint32]2147483649)"));
        assert!(encoded_command(AWAKE_SCRIPT)
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_is_kept_awake_by_a_hidden_powershell() {
        let commands = awake_commands("Recording");
        assert_eq!(commands[0].get_program(), "powershell");
        let args: Vec<_> = commands[0].get_args().collect();
        assert_eq!(args[args.len() - 2], "-EncodedCommand");
        let link = &link_commands("mailto:a@b.example?subject=x&body=y")[0];
        assert_eq!(link.get_program(), "rundll32");
    }
}
