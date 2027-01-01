//! The update button of the settings: it runs the project's own installer (scripts/install.sh, install.ps1), the one the website
//! gives, which finds the latest release, checks the download against its checksums and installs it.
//!
//! The script is built into the app, so what runs is what was released and not whatever a web address answers that day. The app has
//! no network code of its own: only the script goes online, and only when the person presses the button.

#[cfg(any(target_os = "linux", test))]
use std::ffi::OsString;

/// How an update ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Updated {
    /// This is the latest version.
    Current,
    /// A newer one is installed; it runs after a restart.
    Installed,
}

#[cfg(any(target_os = "linux", test))]
/// The step a line of the installer starts: `[3/4] Downloading and checking` is 3.
fn step_of(line: &str) -> Option<u8> {
    line.trim_start().strip_prefix('[')?.split_once('/')?.0.parse().ok()
}

#[cfg(any(target_os = "linux", test))]
/// The version in the installer's last line, whether it installed it or found it there: `Done. meowNY 1.2.0 is installed.`
fn version_of(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("Done. meowNY ")?.split(' ').next()
}

#[cfg(any(target_os = "linux", test))]
/// The environment without what an AppImage adds to it (its own folders in PATH, LD_LIBRARY_PATH and the like): the installer runs the
/// system's programs, which must not load the AppImage's libraries.
fn without_appdir(vars: impl Iterator<Item = (OsString, OsString)>, appdir: Option<&str>) -> Vec<(OsString, OsString)> {
    let Some(appdir) = appdir.filter(|dir| !dir.is_empty()) else { return vars.collect() };
    vars.filter_map(|(name, value)| {
        let Some(text) = value.to_str().filter(|text| text.contains(appdir)) else { return Some((name, value)) };
        let kept: Vec<&str> = text.split(':').filter(|part| !part.is_empty() && !part.contains(appdir)).collect();
        (!kept.is_empty()).then(|| (name, kept.join(":").into()))
    })
    .collect()
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    const INSTALLER: &str = include_str!("../../scripts/install.sh");

    fn clean(program: &str) -> Command {
        let appdir = std::env::var("APPDIR").ok();
        let mut command = Command::new(program);
        command.env_clear().envs(without_appdir(std::env::vars_os(), appdir.as_deref()));
        command
    }

    fn is_appimage() -> bool {
        std::env::var_os("APPIMAGE").is_some()
    }

    /// Runs the installer to its end. `on_step` is told each of its four steps. None when it failed.
    pub fn update(on_step: impl Fn(u8)) -> Option<Updated> {
        let mut command = clean("sh");
        // -s: the script comes on stdin. The password for apt is asked in a window of the system's, not here.
        command.arg("-s").env("MEOWNY_GUI", "1").env_remove("MEOWNY_VERSION");
        if is_appimage() {
            command.env("MEOWNY_APPIMAGE", "1");
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut stdin = child.stdin.take()?;
        // on a thread: sh reads the script as it goes, and may fill its output meanwhile
        let feeding = std::thread::spawn(move || stdin.write_all(INSTALLER.as_bytes()));
        let mut version = None;
        for line in BufReader::new(child.stdout.take()?).lines().map_while(Result::ok) {
            if let Some(step) = step_of(&line) {
                on_step(step);
            }
            version = version_of(&line).map(str::to_string).or(version);
        }
        let done = child.wait().ok()?.success();
        let _ = feeding.join();
        let version = version.filter(|_| done)?;
        Some(if version == env!("CARGO_PKG_VERSION") { Updated::Current } else { Updated::Installed })
    }

    /// Opens the installed app once this one has ended, so that two never have the data open.
    pub fn open_after_exit(this: PathBuf) -> std::io::Result<()> {
        // The installer keeps the AppImage in a place of its own, which need not be where this one was started from.
        let app = if is_appimage() {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map_or(home.join(".local/share"), PathBuf::from).join("meowny/meowNY.AppImage")
        } else {
            this
        };
        clean("sh")
            .args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$0\""])
            .arg(app)
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
    }
}

#[cfg(target_os = "linux")]
pub use system::{open_after_exit, update};

/// Windows cannot replace a program that runs: the installer gets a window of its own, waits until this app has ended, and opens the
/// new one. The caller ends the app when this succeeds.
#[cfg(windows)]
pub fn update_after_exit(this: &std::path::Path, folder: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let file = folder.join("update.ps1");
    std::fs::write(&file, windows_script(std::process::id(), &this.to_string_lossy()))?;
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .env_remove("MEOWNY_VERSION")
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(drop)
}

/// The byte order mark at the start tells Windows PowerShell that the file is UTF-8 (a user's folder can have any name). PowerShell ends
/// a single-quoted text at a curly single quote as well as at a straight one, so each of them is doubled.
#[cfg(any(windows, test))]
fn windows_script(pid: u32, app: &str) -> String {
    let mut quoted = String::with_capacity(app.len());
    for c in app.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    format!(
        "\u{feff}Wait-Process -Id {pid} -ErrorAction SilentlyContinue\ntry {{\n{}\n}} catch {{\n  Write-Host $_ -ForegroundColor Red\n  Read-Host 'meowNY was not updated. Press Enter to open it again'\n}}\nStart-Process -FilePath '{quoted}'\nRemove-Item -LiteralPath $PSCommandPath\n",
        include_str!("../../scripts/install.ps1")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installers_lines_are_understood() {
        assert_eq!(step_of("  [3/4] Downloading and checking"), Some(3));
        assert_eq!(step_of("        ok  checksum matches"), None);
        assert_eq!(version_of("  Done. meowNY 1.2.0 is installed."), Some("1.2.0"));
        assert_eq!(version_of("  Done. meowNY 1.1.0 is already installed and up to date."), Some("1.1.0"));
        assert_eq!(version_of("        meowNY 1.2.0"), None);
        // the lines above are the script's own
        let script = include_str!("../../scripts/install.sh");
        for text in ["[%s/%s]", "STEPS=4", "Done.%s meowNY %s is installed.", "Done.%s meowNY %s is already installed", "MEOWNY_GUI"] {
            assert!(script.contains(text), "install.sh no longer has {text}");
        }
    }

    #[test]
    fn what_an_appimage_adds_is_taken_out() {
        let vars = [("PATH", "/tmp/.mount_x/usr/bin:/usr/bin:/bin"), ("LD_LIBRARY_PATH", "/tmp/.mount_x/usr/lib"), ("HOME", "/home/a")];
        let vars = || vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v)));
        assert_eq!(without_appdir(vars(), Some("/tmp/.mount_x")), [("PATH".into(), "/usr/bin:/bin".into()), ("HOME".into(), "/home/a".into())]);
        assert_eq!(without_appdir(vars(), None).len(), 3);
        assert_eq!(without_appdir(vars(), Some("")).len(), 3);
    }

    #[test]
    fn a_windows_path_stays_inside_its_quotes() {
        let script = windows_script(42, "C:\\Users\\O'Brien\\meowNY.exe");
        assert!(script.starts_with("\u{feff}Wait-Process -Id 42 "));
        assert!(script.contains("Start-Process -FilePath 'C:\\Users\\O''Brien\\meowNY.exe'"));
        for curly in ['\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'] {
            let script = windows_script(42, &format!("C:\\Users\\O{curly}; calc #\\meowNY.exe"));
            assert!(script.contains(&format!("-FilePath 'C:\\Users\\O{curly}{curly}; calc #\\meowNY.exe'")), "{curly}");
        }
    }
}
