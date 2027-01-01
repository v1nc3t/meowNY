//! The app behind the server: the vault, the commands run through Tauri's mock runtime, and who is signed in.
//!
//! One person, one set of data. The data's passphrase is the login: opening the data (or checking the passphrase, when it is open
//! already) gives a browser a session. Any lock, by a person, by the idle timer or by deleting everything, ends every session, so
//! a browser that was left signed in cannot outlast the lock. Nor can it stay signed in while somebody uses the app in another
//! browser: a session in which nobody did anything for the time of the idle lock ends too.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use meowny_lib::api::{Approval, Host, Prompter, Show};
use meowny_lib::keys::FileStore;
use meowny_lib::served;
use meowny_lib::sync::service::SyncService;
use meowny_lib::vault::{Policy, Vault, VaultStatus};
use serde_json::Value;
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::files::Staged;

pub const COOKIE: &str = "meowny_session";
/// A wrong passphrase costs this much on top of stretching it, one try at a time.
const WRONG_PASSPHRASE_DELAY: Duration = Duration::from_secs(1);
const MAX_SESSIONS: usize = 32;
/// The commands that open the data. Each stretches a key, so one runs at a time, and one browser's tries cannot race another's.
const SIGNS_IN: &[&str] = &["unlock_vault", "create_vault", "recover_vault", "restore_backup_new_vault"];
/// How many of them may be running or waiting. The rest are told `busy` at once: were they all to wait, wrong guesses sent together
/// would hold every worker and the server would answer nobody.
const MAX_SIGNING_IN: usize = 4;

/// Commands a browser may call before it is signed in. The rest answer `locked` until it is.
const OPEN: &[&str] = &["vault_status", "app_profile", "unlock_attempts", "unlock_vault", "create_vault", "recover_vault", "restore_backup_new_vault"];

/// Commands that save or read a file through a dialog on the desktop (see `meowny_lib::served`). One runs at a time.
const FILE_COMMANDS: &[&str] = &[
    "save_recovery_key",
    "create_backup",
    "restore_backup",
    "restore_backup_new_vault",
    "set_backup_schedule",
    "export_json",
    "export_csv",
    "export_xlsx",
    "export_pdf",
    "export_debts",
    "save_document_copy",
];

/// What a server does not offer: the phone sync (it finds the phone on the home network), the command line API (it listens on
/// the machine's loopback only), the system's file viewer, desktop notifications, files dropped on a window, and the update button
/// (a server is updated where it runs).
const NOT_SERVED: &[&str] = &[
    "open_document",
    "show_due_notification",
    "document_add_dropped",
    "set_api_enabled",
    "create_api_token",
    "revoke_api_token",
    "sync_start_pairing",
    "sync_enter_code",
    "sync_decide",
    "sync_start",
    "sync_scan",
    "update_app",
    "restart_app",
];

/// One of the `MAX_SIGNING_IN` places, given back when dropped.
struct Place<'a>(&'a AtomicUsize);

impl<'a> Place<'a> {
    fn take(count: &'a AtomicUsize) -> Option<Place<'a>> {
        let place = Place(count);
        (count.fetch_add(1, Ordering::AcqRel) < MAX_SIGNING_IN).then_some(place)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The command API is never started here, so nothing is ever asked; if it were, the answer would be no.
struct NoOneToAsk;

impl Show for NoOneToAsk {
    fn show(&self, _: &Approval) -> bool {
        false
    }
}

pub struct Outcome {
    /// The command's answer, or its fixed error code.
    pub result: Result<Value, String>,
    /// A session to give the browser: it has just signed in.
    pub new_session: Option<String>,
    /// A file the command wrote for the browser to fetch: its id and its name.
    pub download: Option<(String, String)>,
}

impl Outcome {
    fn of(result: Result<Value, String>) -> Outcome {
        Outcome { result, new_session: None, download: None }
    }

    fn code(code: &str) -> Outcome {
        Outcome::of(Err(code.to_string()))
    }
}

pub struct App {
    webview: WebviewWindow<MockRuntime>,
    vault: Arc<Vault>,
    /// Session token to when the person last did something in that browser. What the page asks on its own does not count.
    sessions: Mutex<HashMap<String, Instant>>,
    /// One passphrase is checked at a time.
    login: Mutex<()>,
    /// How many are checking a passphrase or waiting to.
    signing_in: AtomicUsize,
    /// One file command runs at a time, since the exchange of `served` is one.
    file_command: Mutex<()>,
    pub staged: Staged,
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the sessions in which nobody did anything for `limit_secs` (0: the idle lock is off, and they stay).
fn end_idle(sessions: &mut HashMap<String, Instant>, limit_secs: u32, now: Instant) {
    if limit_secs > 0 {
        sessions.retain(|_, active| now.saturating_duration_since(*active) < Duration::from_secs(limit_secs.into()));
    }
}

fn is_command_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 64 && chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// What the page gets for a failure: a fixed code, never a message (one from Tauri can quote the arguments).
fn error_code(error: Value) -> String {
    match error {
        Value::String(code) if is_command_name(&code) => code,
        _ => "invalid_input".to_string(),
    }
}

impl App {
    /// The mock app must stay alive as long as the server runs, on this thread, so it is handed back on its own.
    pub fn start(data: PathBuf, staged: Staged) -> Result<(tauri::App<MockRuntime>, App), String> {
        let store = FileStore::new(data.join("server.secret"));
        let vault = Arc::new(Vault::with_policy(data, Box::new(store), Policy::SERVER));
        vault.clear_open_copies();
        let mock = mock_builder()
            .manage(vault.clone())
            .manage(Arc::new(SyncService::new(vault.clone())))
            // never started: the commands that show its state need it
            .manage(Arc::new(Host::with_prompter(vault.clone(), Prompter::new(NoOneToAsk))))
            .invoke_handler(meowny_lib::invoke_handler())
            .build(mock_context(noop_assets()))
            .map_err(|e| format!("cannot start the app: {e}"))?;
        let webview = WebviewWindowBuilder::new(&mock, "main", WebviewUrl::default())
            .build()
            .map_err(|e| format!("cannot start the app: {e}"))?;
        let app = App {
            webview,
            vault,
            sessions: Mutex::new(HashMap::new()),
            login: Mutex::new(()),
            signing_in: AtomicUsize::new(0),
            file_command: Mutex::new(()),
            staged,
        };
        Ok((mock, app))
    }

    /// One command, as the page of the desktop app would send it.
    fn call(&self, command: &str, args: Value) -> Result<Value, String> {
        let request = InvokeRequest {
            cmd: command.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: "tauri://localhost".parse().expect("a valid url"),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        };
        match get_ipc_response(&self.webview, request) {
            Ok(InvokeResponseBody::Json(text)) => serde_json::from_str(&text).map_err(|_| "internal".to_string()),
            Ok(InvokeResponseBody::Raw(_)) => Err("internal".to_string()),
            Err(error) => Err(error_code(error)),
        }
    }

    /// Ends every session when the data is not open. Returns whether it is.
    fn forget_if_closed(&self) -> bool {
        let open = self.vault.status() == VaultStatus::Unlocked;
        if !open {
            guard(&self.sessions).clear();
        }
        open
    }

    /// Whether this browser is signed in, and the data open.
    pub fn signed_in(&self, session: Option<&str>) -> bool {
        if !self.forget_if_closed() {
            return false;
        }
        session.is_some_and(|session| guard(&self.sessions).contains_key(session))
    }

    /// Before the data is set up anyone may send in a backup, to start from it.
    pub fn not_set_up(&self) -> bool {
        self.vault.status() == VaultStatus::NotSetUp
    }

    fn new_session(&self) -> Option<String> {
        let token = served::random_name().ok()?;
        let mut sessions = guard(&self.sessions);
        if sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = sessions.iter().min_by_key(|(_, active)| **active).map(|(token, _)| token.clone()) {
                sessions.remove(&oldest);
            }
        }
        sessions.insert(token.clone(), Instant::now());
        Some(token)
    }

    /// Locks the data when nobody did anything for the time of the idle lock, and signs out the browsers in which nobody did.
    pub fn lock_if_idle(&self) {
        let now = Instant::now();
        if self.vault.lock_if_idle(now) {
            guard(&self.sessions).clear();
        } else if let Ok(prefs) = self.vault.lock_prefs() {
            end_idle(&mut guard(&self.sessions), prefs.lock_after_secs, now);
        }
    }

    pub fn run_scheduled_backup(&self) {
        meowny_lib::schedule::run_if_due(&self.vault, chrono::Utc::now());
    }

    pub fn invoke(&self, command: &str, args: Value, session: Option<&str>, upload: Option<&str>) -> Outcome {
        if !is_command_name(command) || NOT_SERVED.contains(&command) {
            return Outcome::code("invalid_input");
        }
        let signed_in = self.signed_in(session);
        // the page sends this when a key is pressed or the pointer moves, never on its own
        if command == "touch_activity" {
            if let Some(active) = guard(&self.sessions).get_mut(session.unwrap_or_default()) {
                *active = Instant::now();
            }
        }
        let outcome = match command {
            // Open data is locked as far as a browser without a session can tell.
            "vault_status" if !signed_in && self.vault.status() == VaultStatus::Unlocked => Outcome::of(Ok(Value::from("locked"))),
            _ if SIGNS_IN.contains(&command) => self.sign_in(command, args, upload),
            _ if !signed_in && !OPEN.contains(&command) => Outcome::code("locked"),
            _ => self.run(command, args, upload),
        };
        // a lock (or deleting everything) ends every session at once
        self.forget_if_closed();
        outcome
    }

    /// A command, with its file exchange when it has one.
    fn run(&self, command: &str, args: Value, upload: Option<&str>) -> Outcome {
        if !FILE_COMMANDS.contains(&command) {
            return Outcome::of(self.call(command, args));
        }
        let _one_at_a_time = guard(&self.file_command);
        let sent = upload.and_then(|id| self.staged.take_upload(id));
        served::begin(sent.clone());
        let result = self.call(command, args);
        let written = served::finish();
        if let Some(path) = sent {
            let _ = std::fs::remove_file(path);
        }
        let download = match (&result, written) {
            (Ok(_), Some(written)) => self.staged.offer(written),
            (_, Some(written)) => {
                let _ = std::fs::remove_file(written.path);
                None
            }
            _ => None,
        };
        Outcome { result, new_session: None, download }
    }

    fn sign_in(&self, command: &str, args: Value, upload: Option<&str>) -> Outcome {
        // The lock screen asks with an empty one first. There is nothing to check, and so nothing to wait for.
        if command == "unlock_vault" && args.get("passphrase").and_then(Value::as_str).unwrap_or("").is_empty() {
            return Outcome::code("wrong_credentials");
        }
        let Some(_place) = Place::take(&self.signing_in) else { return Outcome::code("busy") };
        let _one_at_a_time = guard(&self.login);
        let mut outcome = if command == "unlock_vault" { self.unlock(args) } else { self.run(command, args, upload) };
        match &outcome.result {
            // No answer from a restore means no file was sent: nothing was opened.
            Ok(value) if !value.is_null() || matches!(command, "unlock_vault" | "recover_vault") => {
                if command == "recover_vault" {
                    // The passphrase is a new one, so whoever came in with the old one is out.
                    guard(&self.sessions).clear();
                }
                outcome.new_session = self.new_session();
            }
            Err(code) if code == "wrong_credentials" || code == "wrong_recovery_key" => std::thread::sleep(WRONG_PASSPHRASE_DELAY),
            _ => {}
        }
        outcome
    }

    /// The passphrase opens the data, or is checked against it when it is open already.
    fn unlock(&self, args: Value) -> Outcome {
        let passphrase = args.get("passphrase").and_then(Value::as_str).unwrap_or("");
        Outcome::of(if self.vault.status() == VaultStatus::Unlocked {
            self.vault.verify_passphrase(passphrase).map(|()| Value::Null).map_err(|e| error_code(serde_json::to_value(e).unwrap_or_default()))
        } else {
            self.call("unlock_vault", args)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_names_are_plain() {
        assert!(is_command_name("list_transactions"));
        assert!(!is_command_name("plugin:notification|notify"));
        assert!(!is_command_name("List"));
        assert!(!is_command_name(""));
        assert!(!is_command_name(&"a".repeat(65)));
    }

    #[test]
    fn only_so_many_wait_to_sign_in() {
        let count = AtomicUsize::new(0);
        let mut places: Vec<_> = (0..MAX_SIGNING_IN).map(|_| Place::take(&count).unwrap()).collect();
        assert!(Place::take(&count).is_none());
        places.pop();
        assert!(Place::take(&count).is_some(), "a refused try holds no place");
    }

    #[test]
    fn a_browser_left_signed_in_is_signed_out_while_another_is_used() {
        let start = Instant::now();
        let later = start + Duration::from_secs(300);
        let both = || HashMap::from([("left".to_string(), start), ("used".to_string(), start + Duration::from_secs(1))]);
        let mut sessions = both();
        end_idle(&mut sessions, 300, later);
        assert_eq!(sessions.keys().collect::<Vec<_>>(), ["used"]);
        let mut sessions = both();
        end_idle(&mut sessions, 0, later);
        assert_eq!(sessions.len(), 2, "no idle lock, no idle sign-out");
    }

    #[test]
    fn only_a_code_reaches_the_page() {
        assert_eq!(error_code(Value::from("wrong_credentials")), "wrong_credentials");
        assert_eq!(error_code(Value::from("invalid args `id` for command `x`: 12.50 lunch")), "invalid_input");
        assert_eq!(error_code(Value::Null), "invalid_input");
    }
}
