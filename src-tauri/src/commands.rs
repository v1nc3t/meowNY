//! The only functions the webview can call. Each is a thin wrapper over the vault;
//! failures cross the boundary as fixed codes (see `AppError`).

use std::sync::Arc;

use tauri::State;

use crate::accounts::transfers::{self, NewTransfer, Transfer, TransferPatch};
use crate::accounts::{self, Account, AccountPatch, HistoryPoint, NewAccount};
use crate::api::{Host, HostStatus};
use crate::backup;
use crate::categories::{self, Category, CategoryInMonth, CategoryType};
use crate::budgets::{self, Budget, Overview, SetBudget};
use crate::clock;
use crate::currency::{self, Conversion};
use crate::debts::codes::{self, Accept, Preview as CodePreview};
use crate::debts::ledger::{self, Entry, EntryPatch, Expense, NewEntry, Settled, Statement};
use crate::debts::people::{self, Person, PersonPatch};
use crate::debts::reminders::{self, Reminders};
use crate::debts::splits::{self, Preview, SplitInput};
use crate::debts::summary::{self, Labels, Summary};
use crate::display::DisplayFormat;
use crate::documents::library as docs;
use crate::documents::names as doc_names;
use crate::export::{self, Selection};
use crate::report::{self, ReportOptions};
use crate::recurring::{self, Dues, NewRecurring, Recurring, RecurringPatch};
use crate::schedule::{self, Schedule};
use crate::tokens::{self, CreatedToken, NewToken, TokenInfo};
use crate::stashes::{self, deposits as stash_deposits, entries as stash_entries};
use crate::stats::{self, BudgetVsActual, CategoryTrend, Commitments, PlannedVsPaid, TopCategory, YearPoint};
use crate::transactions::{self, Filter, NewTransaction, Page, Transaction, TransactionPatch};
use crate::sync::engine::SyncError;
use crate::sync::peers::Peer;
use crate::sync::service::{Status as SyncStatus, SyncService};
use crate::vault::{AppError, Attempts, LockPrefs, Policy, Settings, Vault, VaultStatus};

type Shared<'a> = State<'a, Arc<Vault>>;
type Syncing<'a> = State<'a, Arc<SyncService<Vault>>>;

/// The time the app goes by for every date it works out itself (today, the current month, what is due): the wall clock, moved on a phone
/// by its distance from the computer's clock, which is the reference (`docs/sync-design.md`, section 10). The computer's is the wall clock.
/// Not for durations, timeouts or expiry times: those stay on the system's clock.
fn clock_now(vault: &Vault) -> Result<chrono::DateTime<chrono::Utc>, AppError> {
    vault.with_conn(|c| crate::sync::stamp::clock_now(c))
}

/// Asking the person for a file or a folder. Only the desktop does it: the phone has no backup, export or recovery key file
/// to save or load, so its build has neither these dialogs nor the dialog plugin (see `Cargo.toml`), and asking is refused.
#[cfg(desktop)]
mod ask {
    use std::path::PathBuf;

    use tauri::Runtime;
    use tauri_plugin_dialog::DialogExt;

    use crate::served;
    use crate::vault::AppError;

    // Served to a browser (`meowny-server`), there is no window for a dialog: the browser's download and upload stand in for it.

    pub fn save<R: Runtime>(app: &tauri::AppHandle<R>, name: &str, kind: &str, extension: &str) -> Result<Option<PathBuf>, AppError> {
        if served::is_served() {
            return served::save(name);
        }
        let picked = app.dialog().file().set_file_name(name).add_filter(kind, &[extension]).blocking_save_file();
        picked.map(|path| path.into_path().map_err(|_| AppError::Internal)).transpose()
    }

    /// A place to save a file of any kind, as a copy of a document: no filter, since its type is whatever the person's file was.
    pub fn save_any<R: Runtime>(app: &tauri::AppHandle<R>, name: &str) -> Result<Option<PathBuf>, AppError> {
        if served::is_served() {
            return served::save(name);
        }
        let picked = app.dialog().file().set_file_name(name).blocking_save_file();
        picked.map(|path| path.into_path().map_err(|_| AppError::Internal)).transpose()
    }

    pub fn pick<R: Runtime>(app: &tauri::AppHandle<R>, kind: &str, extension: &str) -> Result<Option<PathBuf>, AppError> {
        if served::is_served() {
            return served::pick();
        }
        let picked = app.dialog().file().add_filter(kind, &[extension]).blocking_pick_file();
        picked.map(|path| path.into_path().map_err(|_| AppError::Internal)).transpose()
    }

    pub fn folder<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<Option<PathBuf>, AppError> {
        if served::is_served() {
            return served::folder();
        }
        let picked = app.dialog().file().blocking_pick_folder();
        picked.map(|path| path.into_path().map_err(|_| AppError::Internal)).transpose()
    }
}

#[cfg(mobile)]
mod ask {
    use std::path::PathBuf;

    use tauri::Runtime;

    use crate::vault::AppError;

    pub fn save<R: Runtime>(_: &tauri::AppHandle<R>, _: &str, _: &str, _: &str) -> Result<Option<PathBuf>, AppError> {
        Err(AppError::InvalidInput)
    }

    pub fn save_any<R: Runtime>(_: &tauri::AppHandle<R>, _: &str) -> Result<Option<PathBuf>, AppError> {
        Err(AppError::InvalidInput)
    }

    pub fn pick<R: Runtime>(_: &tauri::AppHandle<R>, _: &str, _: &str) -> Result<Option<PathBuf>, AppError> {
        Err(AppError::InvalidInput)
    }

    pub fn folder<R: Runtime>(_: &tauri::AppHandle<R>) -> Result<Option<PathBuf>, AppError> {
        Err(AppError::InvalidInput)
    }
}

/// Names of every command, used by the build script to generate one permission each.
pub const COMMANDS: &[&str] = &[
    "vault_status",
    "create_vault",
    "unlock_vault",
    "lock_vault",
    "touch_activity",
    "get_settings",
    "save_settings",
    "get_lock_prefs",
    "save_lock_prefs",
    "data_location",
    "wipe_all_data",
    "list_categories",
    "create_category",
    "rename_category",
    "delete_category",
    "list_categories_in_month",
    "reorder_categories",
    "list_transactions",
    "create_transaction",
    "update_transaction",
    "delete_transaction",
    "today",
    "set_budget",
    "budget_overview",
    "recover_vault",
    "new_recovery_key",
    "save_recovery_key",
    "budget_history",
    "change_currency",
    "list_recurring",
    "create_recurring",
    "update_recurring",
    "delete_recurring",
    "pay_recurring",
    "skip_recurring",
    "set_recurring_active",
    "end_recurring",
    "recurring_dues",
    "get_notify_due",
    "set_notify_due",
    "show_due_notification",
    "budget_vs_actual",
    "category_trend",
    "year_trend",
    "top_categories",
    "recurring_commitments",
    "recurring_planned_vs_paid",
    "create_backup",
    "restore_backup",
    "restore_backup_new_vault",
    "get_backup_schedule",
    "set_backup_schedule",
    "clear_backup_schedule",
    "export_json",
    "export_csv",
    "export_xlsx",
    "export_pdf",
    "export_preview",
    "export_preview_text",
    "export_preview_workbook",
    "export_preview_pdf",
    "get_api_status",
    "set_api_enabled",
    "list_api_tokens",
    "create_api_token",
    "revoke_api_token",
    "app_profile",
    "unlock_attempts",
    "sync_status",
    "sync_start_pairing",
    "sync_enter_code",
    "sync_decide",
    "sync_start",
    "sync_scan",
    "sync_cancel",
    "sync_acknowledge",
    "sync_devices",
    "sync_remove_device",
    "list_documents",
    "get_document",
    "update_document",
    "delete_document",
    "link_document",
    "unlink_document",
    "document_links",
    "document_library_size",
    "document_counts",
    "check_documents",
    "read_document_image",
    "read_document_preview",
    "open_document",
    "save_document_copy",
    "document_upload_begin",
    "document_upload_chunk",
    "document_upload_finish",
    "document_upload_cancel",
    "document_add_dropped",
    "list_people",
    "create_person",
    "update_person",
    "archive_person",
    "unarchive_person",
    "person_statement",
    "debts_summary",
    "debts_due_payments",
    "debts_history",
    "add_ledger_entry",
    "update_ledger_entry",
    "delete_ledger_entry",
    "settle_person",
    "split_preview",
    "set_transaction_split",
    "clear_transaction_split",
    "set_recurring_split",
    "clear_recurring_split",
    "export_debts",
    "export_debts_preview",
    "bill_code",
    "recurring_code",
    "bill_preview",
    "bill_accept",
    "debts_reminders",
    "list_accounts",
    "create_account",
    "update_account",
    "archive_account",
    "unarchive_account",
    "delete_account",
    "reorder_accounts",
    "account_statement",
    "account_history",
    "account_breakdown",
    "accounts_summary",
    "accounts_pay",
    "create_transfer",
    "get_transfer",
    "update_transfer",
    "delete_transfer",
    "list_transfers",
    "list_stashes",
    "get_stash",
    "create_stash",
    "update_stash",
    "archive_stash",
    "unarchive_stash",
    "delete_stash",
    "reorder_stashes",
    "stash_history",
    "stashes_summary",
    "add_to_stash",
    "take_from_stash",
    "update_stash_entry",
    "delete_stash_entry",
    "stashes_book_return",
    "update_app",
    "restart_app",
];

#[tauri::command]
pub fn vault_status(vault: Shared) -> VaultStatus {
    vault.status()
}

// Opening or making the data stretches the passphrase, which takes a second or more. These three are async so the work runs off
// the main thread: a plain command runs on it and the window could not draw the decrypting line until the work was done.
#[tauri::command]
pub async fn create_vault(vault: Shared<'_>, settings: Settings, passphrase: Option<String>) -> Result<String, AppError> {
    vault.create(&settings, passphrase.as_deref())
}

/// "Forgot my passphrase": unlock with the recovery key and choose a new passphrase (or none).
#[tauri::command]
pub async fn recover_vault(vault: Shared<'_>, recovery_key: String, new_passphrase: Option<String>) -> Result<(), AppError> {
    vault.recover(&recovery_key, new_passphrase.as_deref())
}

/// Saves the recovery key as a text file the person picks a place for. Returns false if they cancel.
/// Only a valid recovery key can be written, so this cannot be used to write other content to disk.
#[tauri::command]
pub async fn save_recovery_key<R: tauri::Runtime>(app: tauri::AppHandle<R>, code: String) -> Result<bool, AppError> {
    let text = crate::recovery_file::text(&code)?;
    let Some(path) = ask::save(&app, "meowny-recovery-key.txt", "Text file", "txt")? else { return Ok(false) };
    crate::recovery_file::write(&path, &text)?;
    Ok(true)
}

/// Makes a new recovery key and invalidates the old one. Asks for the passphrase again.
#[tauri::command]
pub fn new_recovery_key(vault: Shared, passphrase: Option<String>) -> Result<String, AppError> {
    vault.new_recovery_key(passphrase.as_deref())
}

#[tauri::command]
pub async fn unlock_vault(vault: Shared<'_>, passphrase: Option<String>) -> Result<(), AppError> {
    vault.unlock(passphrase.as_deref())
}

#[tauri::command]
pub fn lock_vault(vault: Shared, syncing: Syncing) {
    vault.lock();
    syncing.cancel();
}

#[tauri::command]
pub fn touch_activity(vault: Shared) {
    vault.touch();
}

#[tauri::command]
pub fn get_settings(vault: Shared) -> Result<Settings, AppError> {
    vault.settings()
}

#[tauri::command]
pub fn save_settings(vault: Shared, settings: Settings) -> Result<(), AppError> {
    vault.save_settings(&settings)
}

#[tauri::command]
pub fn get_lock_prefs(vault: Shared) -> Result<LockPrefs, AppError> {
    vault.lock_prefs()
}

#[tauri::command]
pub fn save_lock_prefs(vault: Shared, prefs: LockPrefs) -> Result<(), AppError> {
    vault.save_lock_prefs(&prefs)
}

#[tauri::command]
pub fn data_location(vault: Shared) -> String {
    vault.data_dir().display().to_string()
}

#[tauri::command]
pub fn wipe_all_data(vault: Shared, api: State<Arc<Host>>, confirmation: String) -> Result<(), AppError> {
    vault.wipe(&confirmation)?;
    // The data is gone, so the command API has nothing left to serve.
    api.stop();
    Ok(())
}

#[tauri::command]
pub fn list_categories(vault: Shared, kind: Option<CategoryType>) -> Result<Vec<Category>, AppError> {
    vault.with_conn(|c| categories::list(c, kind))
}

#[tauri::command]
pub fn create_category(vault: Shared, name: String, kind: CategoryType) -> Result<Category, AppError> {
    vault.with_conn(|c| categories::create(c, &name, kind))
}

#[tauri::command]
pub fn rename_category(vault: Shared, id: String, name: String) -> Result<Category, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| categories::rename(c, id, &name))
}

#[tauri::command]
pub fn list_categories_in_month(vault: Shared, kind: Option<CategoryType>, month: String) -> Result<Vec<CategoryInMonth>, AppError> {
    vault.with_conn(|c| categories::list_in_month(c, kind, &month))
}

/// `ids` are all the active categories of one type, in the new order.
#[tauri::command]
pub fn reorder_categories(vault: Shared, ids: Vec<String>) -> Result<(), AppError> {
    let ids = ids.iter().map(|id| categories::parse_id(id)).collect::<Result<Vec<_>, _>>()?;
    vault.with_conn(|c| categories::reorder(c, &ids))
}

/// With a month and a span the category is deleted for that period, otherwise from now on.
#[tauri::command]
pub fn delete_category(vault: Shared, id: String, month: Option<String>, span: Option<budgets::Span>) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    match (month, span) {
        (Some(month), Some(span)) => {
            let now = clock_now(&vault)?;
            vault.with_conn(|c| categories::delete_span(c, id, &month, span, now))
        }
        _ => {
            let now = clock_now(&vault)?;
            vault.with_conn(|c| categories::delete(c, id, now))
        }
    }
}

#[tauri::command]
pub fn list_transactions(vault: Shared, filter: Filter) -> Result<Page, AppError> {
    vault.with_conn(|c| transactions::list(c, &filter))
}

#[tauri::command]
pub fn create_transaction(vault: Shared, input: NewTransaction) -> Result<Transaction, AppError> {
    vault.with_conn(|c| transactions::create(c, &input))
}

#[tauri::command]
pub fn update_transaction(vault: Shared, id: String, patch: TransactionPatch) -> Result<Transaction, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| transactions::update(c, id, &patch))
}

#[tauri::command]
pub fn delete_transaction(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| transactions::delete(c, id))
}

#[tauri::command]
pub fn set_budget(vault: Shared, input: SetBudget, span: Option<budgets::Span>) -> Result<Budget, AppError> {
    let now = clock_now(&vault)?;
    vault.with_conn(|c| budgets::set_span(c, &input, now, span.unwrap_or_default()))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeCurrency {
    pub currency: String,
    /// How many units of the new currency one unit of the current one is worth. Null only relabels.
    pub rate: Option<String>,
}

/// Changes the currency, converting every amount at the rate the person typed, or only relabelling.
#[tauri::command]
pub fn change_currency(vault: Shared, input: ChangeCurrency) -> Result<Conversion, AppError> {
    // The currency is changed on the desktop and reaches the phone with a sync; a phone that changed it too would never agree.
    if is_phone(&vault) {
        return Err(AppError::InvalidInput);
    }
    let timezone = vault.settings()?.timezone;
    let today = clock::today(clock_now(&vault)?, &timezone)?.to_string();
    vault.with_conn(|c| currency::change(c, &input.currency, input.rate.as_deref(), &today))
}

#[tauri::command]
pub fn budget_history(vault: Shared) -> Result<Vec<budgets::MonthHistory>, AppError> {
    let now = clock_now(&vault)?;
    vault.with_conn(|c| budgets::history(c, now))
}

#[tauri::command]
pub fn budget_overview(vault: Shared, month: String) -> Result<Vec<Overview>, AppError> {
    vault.with_conn(|c| budgets::overview(c, &month))
}

/// Today and this month in the user's timezone setting, so the UI never guesses from the browser clock. `offset_ms` is how far the
/// device's clock is from the computer's (0 on the computer): the UI adds it to its own clock for the times of reminders.
#[tauri::command]
pub fn today(vault: Shared) -> Result<Today, AppError> {
    let timezone = vault.settings()?.timezone;
    let date = clock::today(clock_now(&vault)?, &timezone)?;
    let offset_ms = vault.with_conn(|c| crate::sync::stamp::offset_ms(c))?;
    Ok(Today { date: date.to_string(), month: date.format("%Y-%m").to_string(), offset_ms })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Today {
    pub date: String,
    pub month: String,
    pub offset_ms: i64,
}

/// Today in the user's timezone setting; due dates and "overdue" use it, never the system date.
fn today_text(vault: &Vault) -> Result<String, AppError> {
    let timezone = vault.settings()?.timezone;
    Ok(clock::today(clock_now(vault)?, &timezone)?.to_string())
}

#[tauri::command]
pub fn list_recurring(vault: Shared) -> Result<Vec<Recurring>, AppError> {
    vault.with_conn(|c| recurring::list(c))
}

#[tauri::command]
pub fn create_recurring(vault: Shared, input: NewRecurring) -> Result<Recurring, AppError> {
    vault.with_conn(|c| recurring::create(c, &input))
}

#[tauri::command]
pub fn update_recurring(vault: Shared, id: String, patch: RecurringPatch) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| recurring::update(c, id, &patch))
}

#[tauri::command]
pub fn delete_recurring(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| recurring::delete(c, id))
}

/// Turns an occurrence into a transaction: the next one, or the later one named by `due_date`. `amount` and `paid_on` default to the
/// planned amount and today. `description` replaces the item's on the transaction (empty means none).
#[tauri::command]
pub fn pay_recurring(
    vault: Shared,
    id: String,
    amount: Option<String>,
    paid_on: Option<String>,
    due_date: Option<String>,
    description: Option<String>,
) -> Result<Transaction, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| recurring::pay(c, id, amount.as_deref(), paid_on.as_deref(), &today, due_date.as_deref(), description.as_deref()))
}

#[tauri::command]
pub fn skip_recurring(vault: Shared, id: String, due_date: Option<String>) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| recurring::skip(c, id, due_date.as_deref()))
}

#[tauri::command]
pub fn set_recurring_active(vault: Shared, id: String, active: bool) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| recurring::set_active(c, id, active))
}

#[tauri::command]
pub fn end_recurring(vault: Shared, id: String) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| recurring::end(c, id, &today))
}

#[tauri::command]
pub fn recurring_dues(vault: Shared, within_days: Option<u32>) -> Result<Dues, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| recurring::dues(c, &today, within_days))
}

#[tauri::command]
pub fn get_notify_due(vault: Shared) -> Result<bool, AppError> {
    vault.notify_due()
}

#[tauri::command]
pub fn set_notify_due(vault: Shared, on: bool) -> Result<(), AppError> {
    vault.set_notify_due(on)
}

/// Shows a desktop notification, only if the person has them on. The text comes from the UI so
/// it is in the chosen language; it is a local notification and nothing leaves the machine.
#[tauri::command]
pub fn show_due_notification<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared, title: String, body: String) -> Result<(), AppError> {
    use tauri_plugin_notification::NotificationExt;
    if title.chars().count() > 100 || body.chars().count() > 300 {
        return Err(AppError::InvalidInput);
    }
    if vault.status() != VaultStatus::Unlocked || !vault.notify_due()? {
        return Ok(());
    }
    app.notification().builder().title(title).body(body).show().map_err(|_| AppError::Internal)
}

/// Every category's budget against what was spent or earned in one month ("YYYY-MM"), plus totals.
#[tauri::command]
pub fn budget_vs_actual(vault: Shared, month: String) -> Result<BudgetVsActual, AppError> {
    vault.with_conn(|c| stats::budget_vs_actual(c, &month))
}

/// One category month by month, `from` to `to` inclusive ("YYYY-MM").
#[tauri::command]
pub fn category_trend(vault: Shared, category_id: String, from: String, to: String) -> Result<CategoryTrend, AppError> {
    let id = categories::parse_id(&category_id)?;
    vault.with_conn(|c| stats::category_trend(c, id, &from, &to))
}

/// Income, expense and savings for each month of a year ("YYYY").
#[tauri::command]
pub fn year_trend(vault: Shared, year: String) -> Result<Vec<YearPoint>, AppError> {
    vault.with_conn(|c| stats::year_trend(c, &year))
}

/// The categories with the most spending or income in a month, biggest first.
#[tauri::command]
pub fn top_categories(vault: Shared, month: String, kind: CategoryType, limit: u32) -> Result<Vec<TopCategory>, AppError> {
    vault.with_conn(|c| stats::top_categories(c, &month, kind, limit))
}

/// What the active recurring items cost, or bring in, in an average month.
#[tauri::command]
pub fn recurring_commitments(vault: Shared) -> Result<Commitments, AppError> {
    vault.with_conn(|c| stats::commitments(c))
}

/// Planned against paid amounts of the recurring items paid in a month.
#[tauri::command]
pub fn recurring_planned_vs_paid(vault: Shared, month: String) -> Result<Vec<PlannedVsPaid>, AppError> {
    vault.with_conn(|c| stats::planned_vs_paid(c, &month))
}

/// Asks the person to pick a backup file. None if they cancel.
fn pick_backup_file<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<Option<std::path::PathBuf>, AppError> {
    ask::pick(app, "meowNY backup", backup::EXTENSION)
}

/// Writes all data to one encrypted file in a place the person picks, locked with the passphrase
/// they chose for this backup, and the files of the documents too if `include_documents`. What it held of the documents, or None
/// if they cancel the save dialog. The file is written as it is read, so a big library does not have to fit in memory.
#[tauri::command]
pub async fn create_backup<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, passphrase: String, include_documents: bool) -> Result<Option<backup::Written>, AppError> {
    backup::check_passphrase(&passphrase)?;
    let name = format!("meowny-backup-{}.{}", today_text(&vault)?, backup::EXTENSION);
    let Some(path) = ask::save(&app, &name, "meowNY backup", backup::EXTENSION)? else { return Ok(None) };
    // the rows are read after the person has chosen the place, so the backup is of this moment and not of the one before the dialog
    let snapshot = vault.with_conn(|c| backup::dump(c))?;
    let mut files = backup::VaultFiles(&vault);
    let written = backup::create_file(&path, &snapshot, &passphrase, include_documents.then_some(&mut files as &mut dyn backup::FileSource))?;
    Ok(Some(written))
}

/// Replaces all data with a backup the person picks. `confirmation` must be "RESTORE". Returns false
/// if they cancel the file dialog. Nothing changes unless the whole backup is valid.
#[tauri::command]
pub async fn restore_backup<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    vault: Shared<'_>,
    passphrase: String,
    confirmation: String,
) -> Result<bool, AppError> {
    if confirmation != "RESTORE" {
        return Err(AppError::InvalidInput);
    }
    if vault.status() != VaultStatus::Unlocked {
        return Err(AppError::Locked);
    }
    let Some(path) = pick_backup_file(&app)? else { return Ok(false) };
    vault.restore_backup(path.as_path(), &passphrase, &confirmation)?;
    Ok(true)
}

/// First run from a backup: new keys and a new data file, filled from the backup. `vault_passphrase`
/// is the optional app passphrase for this install. Returns the recovery key, or None if the person
/// cancels the file dialog.
#[tauri::command]
pub async fn restore_backup_new_vault<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    vault: Shared<'_>,
    passphrase: String,
    vault_passphrase: Option<String>,
) -> Result<Option<String>, AppError> {
    if vault.status() != VaultStatus::NotSetUp {
        return Err(AppError::AlreadySetUp);
    }
    let Some(path) = pick_backup_file(&app)? else { return Ok(None) };
    let key = vault.create_from_backup(path.as_path(), &passphrase, vault_passphrase.as_deref())?;
    Ok(Some(key))
}

/// The scheduled backup setup, without its passphrase. None when there is none.
#[tauri::command]
pub fn get_backup_schedule(vault: Shared) -> Result<Option<Schedule>, AppError> {
    vault.with_conn(|c| schedule::get(c))
}

/// Starts (or replaces) scheduled backups: asks for the folder, then makes the first backup there.
/// `every_days` is 1, 7 or 30; `include_documents` puts the files of the documents in every backup. Returns false if the person
/// cancels the folder dialog.
#[tauri::command]
pub async fn set_backup_schedule<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    vault: Shared<'_>,
    passphrase: String,
    every_days: u32,
    include_documents: bool,
) -> Result<bool, AppError> {
    backup::check_passphrase(&passphrase)?;
    // Scheduled backups are a desktop feature: a phone cannot pick a folder for the app to write into, and its data is on the
    // desktop too (`ask::folder` refuses there).
    let Some(folder) = ask::folder(&app)? else { return Ok(false) };
    schedule::start(&vault, &folder, &passphrase, every_days, include_documents, chrono::Utc::now())?;
    Ok(true)
}

#[tauri::command]
pub fn clear_backup_schedule(vault: Shared) -> Result<(), AppError> {
    vault.with_conn(|c| schedule::stop(c))
}

/// Asks where to save `text`, then writes it there readable by the owner only. False if the person cancels.
/// These files are not encrypted; the guides say so (the screen used to, until the maintainer asked for the warning to go).
fn save_export<R: tauri::Runtime>(app: &tauri::AppHandle<R>, name: String, kind: &str, extension: &str, bytes: &[u8]) -> Result<bool, AppError> {
    let Some(path) = ask::save(app, &name, kind, extension)? else { return Ok(false) };
    backup::write_file(&path, bytes)?;
    Ok(true)
}

/// What an export of this selection would contain: counts, the span of dates and the totals.
#[tauri::command]
pub fn export_preview(vault: Shared, selection: Selection) -> Result<export::Preview, AppError> {
    vault.with_conn(|c| export::preview(c, &selection))
}

/// The start of the file an export of this selection would write, as text, for the preview on the export screen. Writes nothing, and
/// sends at most 64 KiB (see `export::preview_text`).
#[tauri::command]
pub fn export_preview_text(vault: Shared, selection: Selection, format: export::TextFormat) -> Result<export::TextPreview, AppError> {
    vault.with_conn(|c| export::preview_text(c, &selection, format, chrono::Utc::now()))
}

/// The Excel file an export of this selection would write, for the preview on the export screen, which reads it itself. Written nowhere.
/// `InvalidInput` when it is more than 16 MiB.
#[tauri::command]
pub async fn export_preview_workbook(vault: Shared<'_>, selection: Selection, format: Option<DisplayFormat>) -> Result<export::PreviewFile, AppError> {
    let bytes = vault.with_conn(|c| export::workbook(c, &selection, &format.unwrap_or_default()))?;
    export::preview_file(&bytes)
}

/// The PDF report these options would write, for the preview on the export screen. Written nowhere. `InvalidInput` when it is more than
/// 16 MiB.
#[tauri::command]
pub async fn export_preview_pdf(vault: Shared<'_>, options: ReportOptions) -> Result<export::PreviewFile, AppError> {
    let report = vault.with_conn(|c| report::read(c, &options))?;
    let bytes = report.pdf(&options)?;
    export::preview_file(&bytes)
}

/// The data as a JSON file, or part of it: see `Selection`. Not encrypted.
#[tauri::command]
pub async fn export_json<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, selection: Selection) -> Result<bool, AppError> {
    let text = vault.with_conn(|c| export::json(c, &selection, chrono::Utc::now()))?;
    save_export(&app, format!("meowny-export-{}.json", today_text(&vault)?), "JSON", "json", text.as_bytes())
}

/// Transactions as a CSV file. Cells that start like a formula are written as text. Not encrypted.
#[tauri::command]
pub async fn export_csv<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, selection: Selection) -> Result<bool, AppError> {
    let text = vault.with_conn(|c| export::csv(c, &selection))?;
    save_export(&app, format!("meowny-transactions-{}.csv", today_text(&vault)?), "CSV", "csv", text.as_bytes())
}

/// An Excel workbook with sheets for transactions, categories, budgets, recurring items and a monthly
/// summary. `format` sets how dates and money look; leave it out for ISO dates and a plain number.
/// Text cells that start like a formula are written as text. Not encrypted.
#[tauri::command]
pub async fn export_xlsx<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    vault: Shared<'_>,
    selection: Selection,
    format: Option<DisplayFormat>,
) -> Result<bool, AppError> {
    let bytes = vault.with_conn(|c| export::workbook(c, &selection, &format.unwrap_or_default()))?;
    save_export(&app, format!("meowny-{}.xlsx", today_text(&vault)?), "Excel workbook", "xlsx", &bytes)
}

/// A PDF report for a month or a range of months: totals, charts, budget against actual and, if asked,
/// the transactions. Made on this computer. Not encrypted, so `showDescriptions` off is the way to share
/// one without private details.
#[tauri::command]
pub async fn export_pdf<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, options: ReportOptions) -> Result<bool, AppError> {
    let report = vault.with_conn(|c| report::read(c, &options))?;
    // Laying out and writing the file can take a moment for a long list; the database is free meanwhile.
    let bytes = report.pdf(&options)?;
    let name = format!("meowny-report-{}-{}.pdf", options.from_month, options.to_month);
    save_export(&app, name, "PDF report", "pdf", &bytes)
}

/// Whether the command API is on and listening, and on which port.
#[tauri::command]
pub fn get_api_status(api: State<Arc<Host>>) -> HostStatus {
    api.status()
}

/// Turns the command API on or off. Needs the unlocked app. Returns the state after the change.
#[tauri::command]
pub fn set_api_enabled(api: State<Arc<Host>>, on: bool) -> Result<HostStatus, AppError> {
    api.set_enabled(on)?;
    Ok(api.status())
}

/// Every access token, newest first, without its secret.
#[tauri::command]
pub fn list_api_tokens(vault: Shared) -> Result<Vec<TokenInfo>, AppError> {
    vault.with_conn(|c| tokens::list(c, chrono::Utc::now()))
}

/// Makes a token. The answer holds the secret, the only time it can be read. Tokens are made here,
/// in the app's window, and never through the command API, so a token cannot make another token.
#[tauri::command]
pub fn create_api_token(vault: Shared, input: NewToken) -> Result<CreatedToken, AppError> {
    vault.with_conn(|c| tokens::create(c, &input, chrono::Utc::now()))
}

#[tauri::command]
pub fn revoke_api_token(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| tokens::revoke(c, id))
}

// --- the phone and the sync (phase 8) ---------------------------------------------------------------------------------

/// Which app this is: the desktop's, or the phone's. The screens differ, and so does the vault (the phone's needs a passphrase
/// and erases itself after 5 wrong ones).
#[tauri::command]
pub fn app_profile(vault: Shared) -> &'static str {
    if vault.policy() == Policy::PHONE {
        "phone"
    } else {
        "desktop"
    }
}

/// How many wrong passphrases have been typed and how many are left before the erase; none on a device that never erases.
#[tauri::command]
pub fn unlock_attempts(vault: Shared) -> Result<Option<Attempts>, AppError> {
    vault.attempts()
}

fn sync_error(e: SyncError) -> AppError {
    match e {
        SyncError::Locked => AppError::Locked,
        SyncError::Invalid(_) => AppError::InvalidInput,
        _ => AppError::Internal,
    }
}

fn is_phone(vault: &Vault) -> bool {
    vault.policy() == Policy::PHONE
}

#[tauri::command]
pub fn sync_status(syncing: Syncing) -> SyncStatus {
    syncing.status()
}

/// The address a person typed to use instead of the one the system picks, for a computer on several networks. Empty means the
/// system's choice. Only an address of a home network is taken, and not the computer's own loopback address: a phone cannot
/// reach that.
fn typed_address(text: Option<&str>) -> Result<Option<std::net::IpAddr>, AppError> {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else { return Ok(None) };
    let ip: std::net::IpAddr = text.parse().map_err(|_| AppError::InvalidInput)?;
    if ip.is_loopback() || !crate::sync::qr::is_local(&ip) {
        return Err(AppError::InvalidInput);
    }
    Ok(Some(ip))
}

/// Desktop: opens a window for a new phone and shows its code (read it with `sync_status`). `address` is optional.
#[tauri::command]
pub fn sync_start_pairing(vault: Shared, syncing: Syncing, name: String, address: Option<String>) -> Result<(), AppError> {
    if is_phone(&vault) {
        return Err(AppError::InvalidInput);
    }
    let address = typed_address(address.as_deref())?;
    syncing.start_pairing(&name, address).map_err(sync_error)
}

/// Desktop: the person typed the six digits that the phone shows. Checked here; three wrong tries end the pairing.
#[tauri::command]
pub fn sync_enter_code(vault: Shared, syncing: Syncing, code: String) -> Result<(), AppError> {
    if is_phone(&vault) {
        return Err(AppError::InvalidInput);
    }
    syncing.enter_code(&code);
    Ok(())
}

/// The person chose, for each conflict in the order it was shown, which version is true (`mine` or `theirs`).
#[tauri::command]
pub fn sync_decide(syncing: Syncing, choices: Vec<crate::sync::engine::Choice>) -> Result<(), AppError> {
    syncing.decide(choices).map_err(sync_error)
}

/// Desktop: opens a window for a paired phone and shows its code. `address` is optional. `mode` says which way the sync goes:
/// both ways, the phone's changes to the desktop only, or the desktop's changes to the phone only.
#[tauri::command]
pub fn sync_start(vault: Shared, syncing: Syncing, name: String, address: Option<String>, mode: Option<crate::sync::wire::Mode>) -> Result<(), AppError> {
    if is_phone(&vault) {
        return Err(AppError::InvalidInput);
    }
    let address = typed_address(address.as_deref())?;
    syncing.start_sync(&name, address, mode.unwrap_or_default()).map_err(sync_error)
}

/// Phone: the text of a scanned code. A pairing code pairs, a sync code syncs.
#[tauri::command]
pub fn sync_scan(vault: Shared, syncing: Syncing, text: String, name: String) -> Result<(), AppError> {
    if !is_phone(&vault) {
        return Err(AppError::InvalidInput);
    }
    syncing.scan(&text, &name).map_err(sync_error)
}

#[tauri::command]
pub fn sync_cancel(syncing: Syncing) {
    syncing.cancel();
}

#[tauri::command]
pub fn sync_acknowledge(syncing: Syncing) {
    syncing.acknowledge();
}

#[tauri::command]
pub fn sync_devices(syncing: Syncing) -> Result<Vec<Peer>, AppError> {
    syncing.devices().map_err(sync_error)
}

/// Forgets a paired device: its secret is deleted and it can never sync again.
#[tauri::command]
pub fn sync_remove_device(syncing: Syncing, device_id: String) -> Result<bool, AppError> {
    syncing.remove_device(&device_id).map_err(sync_error)
}

// -- documents ------------------------------------------------------------------------------------------------------------

#[tauri::command]
pub fn list_documents(vault: Shared, filter: docs::Filter) -> Result<docs::Page, AppError> {
    vault.with_files(|conn, files| docs::list(conn, files, &filter))
}

#[tauri::command]
pub fn get_document(vault: Shared, id: String) -> Result<docs::Document, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, files| docs::get(conn, files, id))
}

#[tauri::command]
pub fn update_document(vault: Shared, id: String, patch: docs::DocumentPatch) -> Result<docs::Document, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, files| docs::update(conn, files, id, &patch))
}

/// Deletes the document, its links and its file. The transactions it was linked to stay.
#[tauri::command]
pub fn delete_document(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, files| docs::delete(conn, files, id))
}

#[tauri::command]
pub fn link_document(vault: Shared, id: String, target: docs::LinkTarget) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, _| docs::link(conn, id, &target))
}

#[tauri::command]
pub fn unlink_document(vault: Shared, id: String, target: docs::LinkTarget) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, _| docs::unlink(conn, id, &target))
}

/// What a document is linked to.
#[tauri::command]
pub fn document_links(vault: Shared, id: String) -> Result<Vec<docs::LinkView>, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, _| docs::links_of(conn, id))
}

/// How many documents there are and how much they hold, and how much of it is on this device.
#[tauri::command]
pub fn document_library_size(vault: Shared) -> Result<docs::Size, AppError> {
    vault.with_files(docs::library_size)
}

/// How many documents are linked to each of these transactions (or recurring items), for the mark on a list.
#[tauri::command]
pub fn document_counts(vault: Shared, kind: docs::TargetKind, ids: Vec<String>) -> Result<std::collections::BTreeMap<String, u32>, AppError> {
    vault.with_files(|conn, _| docs::link_counts(conn, kind, &ids))
}

/// Compares the folder of the files with the documents (removing what no document names) and says how many have no file here.
#[tauri::command]
pub fn check_documents(vault: Shared) -> Result<docs::Report, AppError> {
    vault.check_documents()
}

/// An image for the page to draw, if the app may draw it (see `documents::library::read_image`). Anything else is invalid input,
/// and the page offers the system's viewer.
#[tauri::command]
pub fn read_document_image(vault: Shared, id: String) -> Result<docs::ImageData, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, files| docs::read_image(conn, files, id))
}

/// A document for the page to show in its preview: an image, a PDF, text, a CSV, or a Word or Excel file the page reads itself (see
/// `documents::library::read_preview`). Anything else, or a file that is too big, is invalid input, and the page offers the system's
/// viewer or a saved copy.
#[tauri::command]
pub fn read_document_preview(vault: Shared, id: String) -> Result<docs::PreviewData, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_files(|conn, files| docs::read_preview(conn, files, id))
}

/// Opens a document in the system's own viewer, from a plain copy that is removed when the app locks or closes. Not for a kind of
/// file the app could not identify. The copy is made inside the call that holds the vault, so a lock that comes next removes it.
#[tauri::command]
pub fn open_document<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared, id: String) -> Result<(), AppError> {
    use tauri_plugin_opener::OpenerExt;
    let id = categories::parse_id(&id)?;
    let opened = vault.opened();
    let path = vault.with_files(|conn, files| docs::open_copy(conn, files, &opened, id))?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(|_| AppError::Internal)
}

/// Saves a copy of the file where the person chooses. Returns false if they cancel. The copy is not encrypted. The phone has no
/// file dialogs, so there it is refused.
#[tauri::command]
pub async fn save_document_copy<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, id: String) -> Result<bool, AppError> {
    let id = categories::parse_id(&id)?;
    let (name, bytes) = vault.with_files(|conn, files| {
        let document = docs::get(conn, files, id)?;
        Ok((document.name, docs::read(conn, files, id)?))
    })?;
    let Some(path) = ask::save_any(&app, &doc_names::disk_name(&name))? else { return Ok(false) };
    backup::write_file(&path, &bytes)?;
    Ok(true)
}

/// Starts sending a file in: what to call it, which date, which links, and how many bytes it has. The file follows in pieces
/// (`document_upload_chunk`), because a request with raw bytes does not work on Android, and ends with `document_upload_finish`.
#[tauri::command]
pub fn document_upload_begin(vault: Shared, input: docs::NewDocument, size: u64) -> Result<(), AppError> {
    if vault.status() != VaultStatus::Unlocked {
        return Err(AppError::Locked);
    }
    vault.uploads().begin(input, size)
}

/// The next piece of the file as base64url text, which must start where the last one ended (`offset`). Returns how many bytes there
/// are now.
#[tauri::command]
pub fn document_upload_chunk(vault: Shared, offset: u64, data: String) -> Result<u64, AppError> {
    vault.uploads().push(offset, &data)
}

/// The file is all here: stores it. If the same bytes are in the library already, the answer says so and nothing is stored twice.
#[tauri::command]
pub fn document_upload_finish(vault: Shared) -> Result<docs::AddOutcome, AppError> {
    let today = today_text(&vault)?;
    let (input, bytes) = vault.uploads().finish()?;
    vault.with_files(|conn, files| docs::add(conn, files, &input, &bytes, &today))
}

#[tauri::command]
pub fn document_upload_cancel(vault: Shared) {
    vault.uploads().clear();
}

/// Adds the files that were just dropped on the window, each as a document of its own named after the file. The page does not name a
/// path: the window took the drop (the web view cannot be relied on to give a page the files) and Rust remembers which files they were.
/// What each came to is in the answer, and one that cannot be added does not stop the others.
#[tauri::command]
pub async fn document_add_dropped(vault: Shared<'_>) -> Result<crate::documents::dropped::DroppedResult, AppError> {
    if vault.status() != VaultStatus::Unlocked {
        return Err(AppError::Locked);
    }
    let today = today_text(&vault)?;
    let pending = vault.dropped().take();
    Ok(crate::documents::dropped::add_all(pending, |input, bytes| vault.with_files(|conn, files| docs::add(conn, files, input, bytes, &today))))
}

// ---- friends, the ledger and shared bills (phase 10) ----------------------------------------------------------------------

/// The friends with what each owes you (negative: you owe them), the largest first. Archived friends only on request.
#[tauri::command]
pub fn list_people(vault: Shared, archived: bool) -> Result<Vec<Person>, AppError> {
    vault.with_conn(|c| people::list(c, archived))
}

#[tauri::command]
pub fn create_person(vault: Shared, name: String) -> Result<Person, AppError> {
    vault.with_conn(|c| people::create(c, &name))
}

/// Renames a friend and/or sets or clears their reminder.
#[tauri::command]
pub fn update_person(vault: Shared, id: String, patch: PersonPatch) -> Result<Person, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| people::update(c, id, &patch))
}

#[tauri::command]
pub fn archive_person(vault: Shared, id: String) -> Result<Person, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| people::archive(c, id))
}

#[tauri::command]
pub fn unarchive_person(vault: Shared, id: String) -> Result<Person, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| people::restore(c, id))
}

/// A friend's ledger: their parts of shared bills and the entries by date, with the balance after each line.
#[tauri::command]
pub fn person_statement(vault: Shared, id: String) -> Result<Statement, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| ledger::statement(c, id))
}

/// What friends owe you and what you owe them, in all and for each friend whose balance is not 0.
#[tauri::command]
pub fn debts_summary(vault: Shared) -> Result<Summary, AppError> {
    vault.with_conn(|c| summary::summary(c))
}

/// The recurring payments that have come due and are not paid or skipped (every occurrence, the oldest first), and what they come to.
#[tauri::command]
pub fn debts_due_payments(vault: Shared) -> Result<crate::debts::dues::Due, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| crate::debts::dues::due(c, &today))
}

/// The history of debts, newest first: the lines of every friend (or of one), the recurring payments that were paid and those that are
/// due, in a range of dates if asked, or only the lines of friends or only the payments paid late, a page at a time.
#[tauri::command]
pub fn debts_history(vault: Shared, filter: crate::debts::history::Filter) -> Result<crate::debts::history::History, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| crate::debts::history::history(c, &today, &filter))
}

/// Records money lent, borrowed or paid back. With `expense`, a borrowing also adds the person's share to their expenses, in one step.
#[tauri::command]
pub fn add_ledger_entry(vault: Shared, input: NewEntry, expense: Option<Expense>) -> Result<Entry, AppError> {
    vault.with_conn(|c| match &expense {
        Some(expense) => ledger::borrow_with_expense(c, &input, expense),
        None => ledger::add(c, &input),
    })
}

#[tauri::command]
pub fn update_ledger_entry(vault: Shared, id: String, patch: EntryPatch) -> Result<Entry, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| ledger::update(c, id, &patch))
}

#[tauri::command]
pub fn delete_ledger_entry(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| ledger::delete(c, id))
}

/// "Mark as paid": a payment between the person and a friend. No amount means the whole balance; one larger than the debt is accepted and
/// turns the balance around (the answer says how much was over). `transaction_id` links the payment to the transaction it was for, and
/// `account_id` is the account the money reached or left (none: the main account).
#[tauri::command]
pub fn settle_person(
    vault: Shared,
    id: String,
    amount: Option<String>,
    date: Option<String>,
    note: Option<String>,
    transaction_id: Option<String>,
    account_id: Option<String>,
) -> Result<Settled, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| ledger::settle(c, id, amount.as_deref(), date.as_deref(), note.as_deref(), transaction_id.as_deref(), account_id.as_deref(), &today))
}

/// What a split would give each person for a bill of `amount`, for the dialog, on every change. Writes nothing. The rule is here and
/// nowhere else, so what the dialog shows is what is stored.
#[tauri::command]
pub fn split_preview(vault: Shared, amount: String, input: SplitInput) -> Result<Preview, AppError> {
    let total = crate::money::parse_positive_amount(&amount)?;
    vault.with_conn(|c| splits::preview(c, total, &input))
}

/// Shares a transaction with friends and guests. The transaction keeps what was paid; budgets and statistics count the person's part.
#[tauri::command]
pub fn set_transaction_split(vault: Shared, id: String, input: SplitInput) -> Result<Transaction, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| {
        splits::set_split(c, id, &input)?;
        transactions::get(c, id)
    })
}

#[tauri::command]
pub fn clear_transaction_split(vault: Shared, id: String) -> Result<Transaction, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| {
        splits::clear_split(c, id)?;
        transactions::get(c, id)
    })
}

/// Splits every payment of a recurring item the same way from now on (kept as proportions). Payments already made are not changed.
#[tauri::command]
pub fn set_recurring_split(vault: Shared, id: String, input: SplitInput) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| {
        splits::set_template(c, id, &input)?;
        recurring::get(c, id)
    })
}

#[tauri::command]
pub fn clear_recurring_split(vault: Shared, id: String) -> Result<Recurring, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| {
        splits::clear_template(c, id)?;
        recurring::get(c, id)
    })
}

/// The text of the code for one friend's part of one bill, in the name the person gives for the sender. The page shows it as a QR code and
/// offers to copy it. Nothing is stored: the same text comes every time.
#[tauri::command]
pub fn bill_code(vault: Shared, transaction_id: String, person_id: String, from: String) -> Result<String, AppError> {
    let (transaction, person) = (categories::parse_id(&transaction_id)?, categories::parse_id(&person_id)?);
    vault.with_conn(|c| codes::make(c, transaction, person, &from))
}

/// The text of the code for one friend's part of the next payment of a recurring item that is split (see `codes::make_recurring`).
#[tauri::command]
pub fn recurring_code(vault: Shared, recurring_id: String, person_id: String, from: String) -> Result<String, AppError> {
    let (recurring, person) = (categories::parse_id(&recurring_id)?, categories::parse_id(&person_id)?);
    vault.with_conn(|c| codes::make_recurring(c, recurring, person, &from))
}

/// What a code holds, for the dialog before the person accepts or denies it. Writes nothing.
#[tauri::command]
pub fn bill_preview(vault: Shared, text: String) -> Result<CodePreview, AppError> {
    vault.with_conn(|c| codes::preview(c, &text))
}

/// Takes a code in: the friend, the expense when ticked and the entry, together or not at all.
#[tauri::command]
pub fn bill_accept(vault: Shared, input: Accept) -> Result<Entry, AppError> {
    vault.with_conn(|c| codes::accept(c, &input))
}

/// The friends whose reminder has come, and the next days with a reminder, for the debts page and for the notifications. `every_days` is
/// this device's setting: every friend with a debt is reminded that many days after the debt last changed, and again after as many (0 is
/// none, at most 365).
#[tauri::command]
pub fn debts_reminders(vault: Shared, every_days: u32) -> Result<Reminders, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| reminders::reminders(c, &today, every_days))
}

// ---- accounts and transfers (docs/accounts-design.md, section 6) ----------------------------------------------------------

/// The accounts with what each holds today, in the person's order, the archived ones last.
#[tauri::command]
pub fn list_accounts(vault: Shared) -> Result<Vec<Account>, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::list(c, &today))
}

#[tauri::command]
pub fn create_account(vault: Shared, input: NewAccount) -> Result<Account, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::create(c, &input, &today))
}

#[tauri::command]
pub fn update_account(vault: Shared, id: String, patch: AccountPatch) -> Result<Account, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::update(c, id, &patch, &today))
}

#[tauri::command]
pub fn archive_account(vault: Shared, id: String) -> Result<Account, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::archive(c, id, &today))
}

#[tauri::command]
pub fn unarchive_account(vault: Shared, id: String) -> Result<Account, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::restore(c, id, &today))
}

/// Only an account that nothing points at, and never the main account.
#[tauri::command]
pub fn delete_account(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| accounts::delete(c, id))
}

/// `ids` are all the accounts that are not archived, in the new order.
#[tauri::command]
pub fn reorder_accounts(vault: Shared, ids: Vec<String>) -> Result<(), AppError> {
    let ids = ids.iter().map(|id| categories::parse_id(id)).collect::<Result<Vec<_>, _>>()?;
    vault.with_conn(|c| accounts::reorder(c, &ids))
}

/// What moved an account from `from` to `to` (both days included), oldest first, with the balance after each line.
#[tauri::command]
pub fn account_statement(vault: Shared, id: String, from: String, to: String) -> Result<accounts::Statement, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::statement(c, id, &from, &to, &today))
}

/// The balance of an account at the end of each month of a year ("YYYY"), up to today.
#[tauri::command]
pub fn account_history(vault: Shared, id: String, year: String) -> Result<Vec<HistoryPoint>, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::history(c, id, &year, &today))
}

/// What an account paid and took in from `from` to `to` (both days included), by category.
#[tauri::command]
pub fn account_breakdown(vault: Shared, id: String, from: String, to: String) -> Result<accounts::Breakdown, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| accounts::breakdown(c, id, &from, &to))
}

/// Net worth: what the assets that count hold today, what the liabilities owe, plus what friends owe.
#[tauri::command]
pub fn accounts_summary(vault: Shared) -> Result<accounts::Summary, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::summary(c, &today))
}

/// Pays a liability in one step: the interest part is an expense from the paying account, the rest a transfer that lowers the debt.
#[tauri::command]
pub fn accounts_pay(vault: Shared, input: accounts::pay::Payment) -> Result<accounts::pay::Paid, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| accounts::pay::pay(c, &input, &today))
}

#[tauri::command]
pub fn create_transfer(vault: Shared, input: NewTransfer) -> Result<Transfer, AppError> {
    vault.with_conn(|c| transfers::create(c, &input))
}

/// Newest first, with the filters of the transfers tab.
#[tauri::command]
pub fn list_transfers(vault: Shared, filter: transfers::Filter) -> Result<transfers::Page, AppError> {
    vault.with_conn(|c| transfers::list(c, &filter))
}

#[tauri::command]
pub fn get_transfer(vault: Shared, id: String) -> Result<Transfer, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| transfers::get(c, id))
}

#[tauri::command]
pub fn update_transfer(vault: Shared, id: String, patch: TransferPatch) -> Result<Transfer, AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| transfers::update(c, id, &patch))
}

#[tauri::command]
pub fn delete_transfer(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| transfers::delete(c, id))
}

// ---- stashes (docs/stash-design.md, section 6) ------------------------------------------------------------------------------

/// The stashes in the person's order, the archived ones last; with `account_id`, only those of that account.
#[tauri::command]
pub fn list_stashes(vault: Shared, account_id: Option<String>) -> Result<Vec<stashes::Stash>, AppError> {
    let account_id = account_id.as_deref().map(categories::parse_id).transpose()?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::list(c, account_id, &today))
}

/// One stash with its entries, newest first.
#[tauri::command]
pub fn get_stash(vault: Shared, id: String) -> Result<stashes::Detail, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::get(c, id, &today))
}

#[tauri::command]
pub fn create_stash(vault: Shared, input: stashes::NewStash) -> Result<stashes::Stash, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::create(c, &input, &today))
}

/// Changes a stash, or moves it to another account of the same currency.
#[tauri::command]
pub fn update_stash(vault: Shared, id: String, patch: stashes::StashPatch) -> Result<stashes::Stash, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::update(c, id, &patch, &today))
}

#[tauri::command]
pub fn archive_stash(vault: Shared, id: String) -> Result<stashes::Stash, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::archive(c, id, &today))
}

#[tauri::command]
pub fn unarchive_stash(vault: Shared, id: String) -> Result<stashes::Stash, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::restore(c, id, &today))
}

/// The stash and its entries go; the transfers that came with entries stay.
#[tauri::command]
pub fn delete_stash(vault: Shared, id: String) -> Result<(), AppError> {
    let id = categories::parse_id(&id)?;
    vault.with_conn(|c| stashes::delete(c, id))
}

/// `ids` are all the stashes that are not archived, in the new order.
#[tauri::command]
pub fn reorder_stashes(vault: Shared, ids: Vec<String>) -> Result<(), AppError> {
    let ids = ids.iter().map(|id| categories::parse_id(id)).collect::<Result<Vec<_>, _>>()?;
    vault.with_conn(|c| stashes::reorder(c, &ids))
}

/// What a stash held at the end of each month of a year ("YYYY"), up to today.
#[tauri::command]
pub fn stash_history(vault: Shared, id: String, year: String) -> Result<Vec<stashes::HistoryPoint>, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::history(c, id, &year, &today))
}

/// How many stashes there are, what they hold and what they aim at, in the app's currency.
#[tauri::command]
pub fn stashes_summary(vault: Shared) -> Result<stashes::Summary, AppError> {
    let today = today_text(&vault)?;
    vault.with_conn(|c| stashes::summary(c, &today))
}

/// Adds money to a stash; with `from_account_id`, a transfer into its account is made with it.
#[tauri::command]
pub fn add_to_stash(vault: Shared, id: String, input: stash_entries::NewEntry) -> Result<stashes::Detail, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stash_entries::add(c, id, &input, &today))
}

/// Takes money out of a stash; with `to_account_id`, a transfer out of its account is made with it.
#[tauri::command]
pub fn take_from_stash(vault: Shared, id: String, input: stash_entries::NewTake) -> Result<stashes::Detail, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stash_entries::take(c, id, &input, &today))
}

/// `id` is the entry's. The answer is the whole stash.
#[tauri::command]
pub fn update_stash_entry(vault: Shared, id: String, patch: stash_entries::EntryPatch) -> Result<stashes::Detail, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stash_entries::update(c, id, &patch, &today))
}

/// `id` is the entry's. With `delete_transfer` the transfer that came with it is deleted too; left out means it stays.
#[tauri::command]
pub fn delete_stash_entry(vault: Shared, id: String, delete_transfer: Option<bool>) -> Result<stashes::Detail, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stash_entries::delete(c, id, delete_transfer.unwrap_or(false), &today))
}

/// Books the return of a matured deposit in one step: an income in its account, an add of the same amount, and the day it was booked. `id` is
/// the stash's; the answer is the stash.
#[tauri::command]
pub fn stashes_book_return(vault: Shared, id: String, input: stash_deposits::ReturnInput) -> Result<stashes::Stash, AppError> {
    let id = categories::parse_id(&id)?;
    let today = today_text(&vault)?;
    vault.with_conn(|c| stash_deposits::book_return(c, id, &input, &today))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DebtsWhat {
    /// Who owes what, all friends.
    Summary,
    /// One friend's ledger.
    Statement,
    /// Every entry of the ledger (CSV only).
    Ledger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DebtsFormat {
    Text,
    Csv,
    Pdf,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebtsExport {
    pub what: DebtsWhat,
    pub format: DebtsFormat,
    /// The friend, for a statement.
    #[serde(default)]
    pub person_id: Option<String>,
    /// The fixed words, in the person's language.
    pub labels: Labels,
    /// How numbers and money look in a PDF.
    #[serde(default)]
    pub display: Option<DisplayFormat>,
    #[serde(default)]
    pub page: Option<report::PageSize>,
}

/// A name that is safe in a file name: letters and digits kept, the rest becomes a dash.
fn file_stem(text: &str) -> String {
    let stem: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let stem = stem.trim_matches('-');
    stem.chars().take(40).collect::<String>().trim_matches('-').to_string()
}

/// The file that `request` makes: its name without the date and ending, and its bytes.
fn debts_file(vault: &Shared<'_>, request: &DebtsExport, today: &str) -> Result<(String, Vec<u8>), AppError> {
    request.labels.validate()?;
    let person = request.person_id.as_deref().map(categories::parse_id).transpose()?;
    let display = request.display.clone().unwrap_or_default();
    let page = request.page.unwrap_or_default();
    let labels = &request.labels;
    vault.with_conn(|c| -> Result<(String, Vec<u8>), AppError> {
        Ok(match (request.what, request.format, person) {
            (DebtsWhat::Summary, DebtsFormat::Text, None) => ("who-owes-what".to_string(), summary::summary_text(c, today, labels)?.into_bytes()),
            (DebtsWhat::Summary, DebtsFormat::Csv, None) => ("who-owes-what".to_string(), summary::summary_csv(c)?.into_bytes()),
            (DebtsWhat::Summary, DebtsFormat::Pdf, None) => ("who-owes-what".to_string(), report::debts_summary_pdf(c, today, labels, &display, page)?),
            (DebtsWhat::Statement, format, Some(id)) => {
                let name = people::get(c, id)?.name;
                let stem = format!("statement-{}", file_stem(&name));
                let bytes = match format {
                    DebtsFormat::Text => summary::statement_text(c, id, today, labels)?.into_bytes(),
                    DebtsFormat::Csv => summary::statement_csv(c, id)?.into_bytes(),
                    DebtsFormat::Pdf => report::debts_statement_pdf(c, id, today, labels, &display, page)?,
                };
                (stem, bytes)
            }
            (DebtsWhat::Ledger, DebtsFormat::Csv, None) => ("ledger".to_string(), summary::ledger_csv(c)?.into_bytes()),
            _ => return Err(AppError::InvalidInput),
        })
    })
}

/// Saves who owes what (the summary, one friend's statement, or the whole ledger) as text, CSV or PDF, where the person says. The app sends
/// it to nobody. Not encrypted.
#[tauri::command]
pub async fn export_debts<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>, request: DebtsExport) -> Result<bool, AppError> {
    let today = today_text(&vault)?;
    let (stem, bytes) = debts_file(&vault, &request, &today)?;
    let (kind, extension) = match request.format {
        DebtsFormat::Text => ("Text", "txt"),
        DebtsFormat::Csv => ("CSV", "csv"),
        DebtsFormat::Pdf => ("PDF", "pdf"),
    };
    save_export(&app, format!("meowny-{stem}-{today}.{extension}"), kind, extension, &bytes)
}

/// The file `export_debts` would write, for the preview that comes before saving it: the bytes of the text, the CSV or the PDF as the
/// preview of an export is given them. Written nowhere. `InvalidInput` when it is more than 16 MiB.
#[tauri::command]
pub async fn export_debts_preview(vault: Shared<'_>, request: DebtsExport) -> Result<export::PreviewFile, AppError> {
    let today = today_text(&vault)?;
    let (_, bytes) = debts_file(&vault, &request, &today)?;
    export::preview_file(&bytes)
}

/// Updates the app with its own installer (`update.rs`) and says how it ended; the page hears each step as `update-step`. On Windows
/// the app ends here instead, and the installer opens the new one.
#[tauri::command]
pub async fn update_app<R: tauri::Runtime>(app: tauri::AppHandle<R>, vault: Shared<'_>) -> Result<crate::update::Updated, AppError> {
    #[cfg(target_os = "linux")]
    {
        use tauri::Emitter;
        let _ = vault;
        // one at a time: a second press waits for the first, and then finds its result
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::update::update(|step| {
            let _ = app.emit("update-step", step);
        })
        .ok_or(AppError::Internal)
    }
    #[cfg(windows)]
    {
        let this = std::env::current_exe().map_err(|_| AppError::Internal)?;
        crate::update::update_after_exit(&this, vault.data_dir()).map_err(|_| AppError::Internal)?;
        app.exit(0);
        Ok(crate::update::Updated::Installed)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (app, vault);
        Err(AppError::InvalidInput)
    }
}

/// Ends the app and opens the one that `update_app` installed.
#[tauri::command]
pub fn restart_app<R: tauri::Runtime>(app: tauri::AppHandle<R>) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    {
        // where the app was started from: the file there is the new one now
        let this = tauri::process::current_binary(&tauri::Manager::env(&app)).map_err(|_| AppError::Internal)?;
        crate::update::open_after_exit(this).map_err(|_| AppError::Internal)?;
        app.exit(0);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        Err(AppError::InvalidInput)
    }
}

#[cfg(test)]
mod tests {
    use super::{typed_address, COMMANDS};

    #[test]
    fn an_address_typed_in_the_app_must_be_one_of_a_home_network() {
        assert_eq!(typed_address(None).unwrap(), None);
        assert_eq!(typed_address(Some("  ")).unwrap(), None, "empty means the system's choice");
        assert_eq!(typed_address(Some(" 192.168.1.20 ")).unwrap(), Some("192.168.1.20".parse().unwrap()));
        assert_eq!(typed_address(Some("10.0.0.7")).unwrap(), Some("10.0.0.7".parse().unwrap()));
        assert_eq!(typed_address(Some("fd12:3456:789a::1")).unwrap(), Some("fd12:3456:789a::1".parse().unwrap()));
        for bad in ["8.8.8.8", "127.0.0.1", "::1", "0.0.0.0", "192.168.1.20:5000", "my-computer.local", "192.168.1", "2001:db8::1"] {
            assert!(typed_address(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn build_script_lists_every_command() {
        let build = include_str!("../build.rs");
        for name in COMMANDS {
            assert!(build.contains(&format!("\"{name}\"")), "build.rs is missing {name}");
        }
    }

    #[test]
    fn capability_grants_every_command() {
        let capability = include_str!("../capabilities/default.json");
        for name in COMMANDS {
            let permission = format!("allow-{}", name.replace('_', "-"));
            assert!(capability.contains(&permission), "capability is missing {permission}");
        }
    }

    #[test]
    fn every_command_is_handed_to_the_app() {
        // a command that is defined, listed and permitted but missing from the handler cannot be called, and nothing else notices
        let app = include_str!("lib.rs");
        for name in COMMANDS {
            assert!(app.contains(&format!("commands::{name},")), "lib.rs does not register {name}");
        }
    }

    #[test]
    fn every_command_function_is_registered() {
        let source = include_str!("commands.rs");
        let defined = source.lines().filter(|l| l.trim() == "#[tauri::command]").count();
        assert_eq!(defined, COMMANDS.len(), "a command is defined but not listed");
    }
}
