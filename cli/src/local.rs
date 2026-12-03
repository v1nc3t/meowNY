//! The commands that do not call a route: `login`, `logout`, `open` (which starts the desktop app), and `schema`
//! (which answers from the catalog built into this program, so an agent can discover the commands without the app).

use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

use serde_json::{json, Value};

use crate::args::Globals;
use crate::catalog::{Catalog, Command, API_VERSION};
use crate::client::{self, has_token_shape, saved_token_path, Env};
use crate::error::{CliError, ERROR_CODES, EXIT_CODES, exit_for};
use crate::help::{hint, usage_line, ENVIRONMENT, GLOBAL_FLAGS};

fn command_json(c: &Command) -> Value {
    let mut flags = Vec::new();
    for p in &c.params {
        flags.push(json!({
            "flag": format!("--{}", p.flag),
            "param": p.name,
            "type": p.kind,
            "required": p.required,
            "nullable": p.nullable,
            "values": p.values,
            "value": hint(p),
            "summary": p.summary,
        }));
        if p.nullable {
            flags.push(json!({ "flag": format!("--clear-{}", p.flag), "clears": p.name, "summary": format!("Clears {}.", p.name) }));
        }
    }
    json!({
        "command": c.name(),
        "usage": usage_line(c),
        "route": c.route,
        "scope": c.scope,
        "summary": c.summary,
        "destructive": c.destructive(),
        "confirm": c.confirm,
        "positional": c.positional().map(|p| p.name.clone()),
        "flags": flags,
    })
}

/// Every command with its flags, the global flags, the exit codes and the error codes, as JSON.
pub fn schema(catalog: &Catalog) -> Value {
    let exit_codes: serde_json::Map<String, Value> = EXIT_CODES.iter().map(|(c, t)| (c.to_string(), json!(t))).collect();
    let error_codes: serde_json::Map<String, Value> = ERROR_CODES.iter().map(|c| (c.to_string(), json!(exit_for(c)))).collect();
    json!({
        "cli": { "name": "meowny", "version": env!("CARGO_PKG_VERSION"), "api": API_VERSION },
        "commands": catalog.commands.iter().map(command_json).collect::<Vec<_>>(),
        "globalFlags": GLOBAL_FLAGS.iter().map(|(f, s)| json!({ "flag": f, "summary": s })).collect::<Vec<_>>(),
        "environment": ENVIRONMENT.iter().map(|(n, s)| json!({ "name": n, "summary": s })).collect::<Vec<_>>(),
        "exitCodes": exit_codes,
        "errorCodes": error_codes,
    })
}

/// Where `login` and `logout` keep the token: `--token-file`, `MEOWNY_TOKEN_FILE`, else the saved file.
fn token_path(env: Env, g: &Globals) -> Result<PathBuf, CliError> {
    if let Some(file) = &g.token_file {
        return Ok(PathBuf::from(file));
    }
    match env("MEOWNY_TOKEN_FILE").filter(|v| !v.is_empty()) {
        Some(file) => Ok(PathBuf::from(file)),
        None => saved_token_path(env),
    }
}

fn write_private(path: &PathBuf, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all()));
    if let Err(e) = written.and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Saves the token on the first line of standard input. It is checked for its shape (not with the app)
/// and written readable only by its owner. The token is never shown.
pub fn login(env: Env, g: &Globals, stdin: &mut dyn BufRead) -> Result<PathBuf, CliError> {
    let mut line = String::new();
    // At most 4 KiB, so a wrong file piped in cannot fill memory.
    std::io::Read::take(&mut *stdin, 4096).read_line(&mut line).map_err(|_| CliError::new("bad_token", "the token is not text"))?;
    let token = line.trim();
    if !has_token_shape(token) {
        return Err(CliError::new("bad_token", "that is not a token (mny_ and 64 letters and digits); copy it again from the app"));
    }
    let path = token_path(env, g)?;
    write_private(&path, &format!("{token}\n")).map_err(|_| CliError::new("internal", format!("cannot save the token to {}", path.display())))?;
    Ok(path)
}

/// Removes the saved token. Returns where it was and whether there was one.
pub fn logout(env: Env, g: &Globals) -> Result<(PathBuf, bool), CliError> {
    let path = token_path(env, g)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok((path, true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((path, false)),
        Err(_) => Err(CliError::new("internal", format!("cannot remove the token file {}", path.display()))),
    }
}

/// The desktop app's program: `meowny-desktop`, `meowny-desktop.exe` on Windows.
const DESKTOP: &str = if cfg!(windows) { "meowny-desktop.exe" } else { "meowny-desktop" };

/// Where the desktop app is: `MEOWNY_DESKTOP`, else beside this program (the .deb puts both in /usr/bin, the AppImage
/// install both in ~/.local/bin) or one folder up (Windows: the app in %LOCALAPPDATA%\meowNY, this in its bin), else
/// the first on PATH. `beside` is the folder this program is in.
pub fn find_desktop(env: Env, beside: Option<&Path>) -> Result<PathBuf, CliError> {
    if let Some(program) = env("MEOWNY_DESKTOP").filter(|v| !v.is_empty()) {
        let program = PathBuf::from(program);
        return if program.is_file() { Ok(program) } else { Err(CliError::new("not_found", format!("MEOWNY_DESKTOP names {}, which is not a file", program.display()))) };
    }
    let near = beside.into_iter().flat_map(|dir| [Some(dir), dir.parent()]).flatten().map(Path::to_path_buf);
    let path = env("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    near.chain(path)
        .map(|dir| dir.join(DESKTOP))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| CliError::new("not_found", "cannot find the meowNY desktop app (meowny-desktop); install it, or set MEOWNY_DESKTOP to its program"))
}

/// What `open` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    /// The app answered on its port, so nothing was started.
    AlreadyOpen,
    /// This program was started.
    Started(PathBuf),
}

/// Starts the desktop app on its own, without waiting for it, unless it already answers on its port. The app takes
/// one copy at a time on its data: this asks first so it does not start a second while CLI access is on.
pub fn open(env: Env, g: &Globals) -> Result<Opened, CliError> {
    if client::port(env, g.port, g.data_dir.as_deref()).is_ok_and(client::answers) {
        return Ok(Opened::AlreadyOpen);
    }
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let program = find_desktop(env, beside.as_deref())?;
    let mut start = Process::new(&program);
    start.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Its own process group (Unix) or no console (Windows), so closing the terminal does not close the app.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        start.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        start.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    start.spawn().map_err(|_| CliError::new("internal", format!("cannot start {}", program.display())))?;
    Ok(Opened::Started(program))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const TOKEN: &str = "mny_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn the_schema_lists_every_command_flag_exit_code_and_error_code() {
        let catalog = Catalog::embedded();
        let s = schema(&catalog);
        assert_eq!(s["cli"], json!({ "name": "meowny", "version": env!("CARGO_PKG_VERSION"), "api": 1 }));
        assert_eq!(s["commands"].as_array().unwrap().len(), catalog.commands.len());
        assert_eq!(s["exitCodes"].as_object().unwrap().len(), 5);
        assert_eq!(s["errorCodes"]["locked"], 3);
        assert_eq!(s["errorCodes"]["not_found"], 4);
        assert_eq!(s["errorCodes"]["invalid_input"], 2);
        assert!(s["globalFlags"].as_array().unwrap().iter().any(|f| f["flag"] == "--json"));
        assert!(s["environment"].as_array().unwrap().iter().any(|f| f["name"] == "MEOWNY_TOKEN"));
        assert!(!s.to_string().contains("--token <"), "no flag takes the token itself");
    }

    #[test]
    fn login_saves_the_token_privately_and_logout_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/cfg/token");
        let g = Globals { token_file: Some(path.to_str().unwrap().into()), ..Default::default() };
        let saved = login(&env(&[]), &g, &mut format!("  {TOKEN}  \n").as_bytes()).unwrap();
        assert_eq!(saved, path);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{TOKEN}\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700, "the folders made for it are private");
        }
        assert!(!dir.path().join("nested/cfg/token.tmp").exists());
        // Logging in again replaces it.
        let other = format!("mny_{}", "ab".repeat(32));
        login(&env(&[]), &g, &mut format!("{other}\n").as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{other}\n"));

        assert_eq!(logout(&env(&[]), &g).unwrap(), (path.clone(), true));
        assert!(!path.exists());
        assert_eq!(logout(&env(&[]), &g).unwrap(), (path, false), "logging out twice is fine");
    }

    #[test]
    fn login_refuses_what_is_not_a_token_and_never_repeats_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let g = Globals { token_file: Some(path.to_str().unwrap().into()), ..Default::default() };
        for bad in ["", "\n", "hello world\n", "mny_short\n", &format!("{TOKEN}0\n"), "Bearer abc\n"] {
            let e = login(&env(&[]), &g, &mut bad.as_bytes()).unwrap_err();
            assert_eq!(e.code, "bad_token", "{bad:?}");
            assert!(!e.message.contains(bad.trim()) || bad.trim().is_empty(), "{}", e.message);
        }
        assert!(!path.exists(), "nothing was written");
        // Only the first line counts, so a pasted token followed by more text still works.
        login(&env(&[]), &g, &mut format!("{TOKEN}\nsecond line\n").as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{TOKEN}\n"));
    }

    #[test]
    fn the_desktop_app_is_found_by_the_variable_then_beside_this_program_then_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, up, on_path) = (dir.path().join("app/bin"), dir.path().join("app"), dir.path().join("path"));
        for d in [&bin, &on_path] {
            fs::create_dir_all(d).unwrap();
        }
        let path_var = on_path.to_str().unwrap().to_string();
        let none = env(&[("PATH", &path_var)]);
        assert_eq!(find_desktop(&none, Some(&bin)).unwrap_err().code, "not_found", "nowhere yet");

        fs::write(on_path.join(DESKTOP), "").unwrap();
        assert_eq!(find_desktop(&none, Some(&bin)).unwrap(), on_path.join(DESKTOP), "on PATH");
        fs::write(up.join(DESKTOP), "").unwrap();
        assert_eq!(find_desktop(&none, Some(&bin)).unwrap(), up.join(DESKTOP), "one folder up (Windows) before PATH");
        fs::write(bin.join(DESKTOP), "").unwrap();
        assert_eq!(find_desktop(&none, Some(&bin)).unwrap(), bin.join(DESKTOP), "beside this program first");

        let named = on_path.join("custom");
        fs::write(&named, "").unwrap();
        let chosen = env(&[("PATH", &path_var), ("MEOWNY_DESKTOP", named.to_str().unwrap())]);
        assert_eq!(find_desktop(&chosen, Some(&bin)).unwrap(), named, "the variable wins");
        let missing = env(&[("MEOWNY_DESKTOP", "/no/such/program")]);
        assert_eq!(find_desktop(&missing, Some(&bin)).unwrap_err().code, "not_found", "a wrong variable is not quietly ignored");
    }
}
