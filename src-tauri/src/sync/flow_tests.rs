//! A pairing and a sync between two devices, each with its own database, thread and end of a real connection on this computer.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use zeroize::Zeroizing;

use super::crypto::{Ikm, Kind, SECRET_LEN, SESSION_ID_LEN};
use super::engine::{self, snapshot, Choice, ConflictView, SyncError};
use super::flow::test_support::LocalDb;
use super::flow::{self, Db, Exchange, FlowError, Prompts};
use super::net::{self, Limits, NetError, Window};
use super::peers;
use super::qr::Payload;
use super::wire::{Message, Mode, Table};
use crate::budgets::{self, Scope, SetBudget};
use crate::categories::{self, CategoryType};
use crate::recurring::{self, NewRecurring, Unit};
use crate::transactions::{self, NewTransaction};
use crate::{currency, migrate};

pub(super) const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

type Chooser = Box<dyn Fn(&[ConflictView]) -> Option<Vec<Choice>> + Send>;

/// The person at one device: what they type, what they choose, and what they were shown.
#[derive(Default)]
pub(super) struct Person {
    /// Types the digits the phone shows (on a desktop).
    types_right_digits: bool,
    /// Chooses for the conflicts; none means they never answer, which ends the sync.
    choose: Option<Chooser>,
    /// The digits the desktop asked for.
    asked_for: Option<String>,
    /// The digits the phone showed for a pairing.
    shown: Option<String>,
    /// The conflicts that were put in front of them, with how many more were settled by the newer change.
    reviewed: Vec<(Vec<ConflictView>, usize)>,
    /// Whether this device had to wait for the other one to review.
    waited: bool,
}

impl Prompts for Person {
    fn show_code(&mut self, code: &str) {
        self.shown = Some(code.to_string());
    }
    fn enter_code(&mut self, expected: &str) -> bool {
        self.asked_for = Some(expected.to_string());
        self.types_right_digits
    }
    fn review(&mut self, conflicts: &[ConflictView], more: usize) -> Option<Vec<Choice>> {
        self.reviewed.push((conflicts.to_vec(), more));
        self.choose.as_ref().and_then(|choose| choose(conflicts))
    }
    fn waiting_review(&mut self) {
        self.waited = true;
    }
}

/// A person who chooses the same for every conflict.
fn always(choice: Choice) -> Option<Chooser> {
    Some(Box::new(move |conflicts| Some(vec![choice; conflicts.len()])))
}

/// Times that are short enough for a refusal to show fast and long enough for a big database to be worked out.
pub(super) fn limits() -> Limits {
    Limits {
        connect: Duration::from_secs(2),
        handshake: Duration::from_millis(400),
        idle: Duration::from_secs(20),
        session: Duration::from_secs(120),
        sync_window: Duration::from_secs(10),
        pair_window: Duration::from_secs(10),
        max_bad_handshakes: 5,
        max_connections: 30,
    }
}

pub(super) fn db(currency: &str) -> Arc<LocalDb> {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    migrate::run(&mut conn).unwrap();
    conn.execute("INSERT INTO settings (id, currency, locale, timezone, language) VALUES (1, ?1, 'en-IE', 'Europe/Dublin', 'en')", [currency]).unwrap();
    Arc::new(LocalDb::new(conn))
}

fn spend(conn: &Connection, category: i64, name: &str, amount: &str) -> i64 {
    transactions::create(
        conn,
        &NewTransaction { name: name.into(), amount: amount.into(), payment_date: "2026-03-02".into(), category_id: category.to_string(), description: None, client_uuid: None, account_id: None, native_amount: None },
    )
    .unwrap()
    .id
}

/// A desktop with a bit of everything.
pub(super) fn desktop_with_data() -> Arc<LocalDb> {
    let desktop = db("EUR");
    {
        let conn = desktop.conn.lock().unwrap();
        let food = categories::create(&conn, "Food", CategoryType::Expense).unwrap().id;
        let housing = categories::create(&conn, "Housing", CategoryType::Expense).unwrap().id;
        spend(&conn, food, "Coffee", "3.50");
        spend(&conn, food, "Tea", "2.00");
        budgets::set(
            &conn,
            &SetBudget { kind: CategoryType::Expense, scope: Scope::Global, month: "2026-03".into(), amount_limit: Some("2000.00".into()), category_id: None },
            chrono::Utc::now(),
        )
        .unwrap();
        let item = recurring::create(
            &conn,
            &NewRecurring { name: "Rent".into(), amount: Some("900.00".into()), category_id: housing.to_string(), start_date: "2026-03-01".into(), interval_unit: Unit::Month, interval_count: 1, end_date: None, description: None, account_id: None },
        )
        .unwrap()
        .id;
        recurring::pay(&conn, item, None, Some("2026-03-02"), "2026-03-15", None, None).unwrap();
    }
    desktop
}

pub(super) fn count(db: &LocalDb, sql: &str) -> i64 {
    db.conn.lock().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
}

pub(super) fn same(a: &LocalDb, b: &LocalDb) {
    let (x, y) = (snapshot(&a.conn.lock().unwrap()).unwrap(), snapshot(&b.conn.lock().unwrap()).unwrap());
    if x != y {
        let short = |l: &String| l.chars().take(300).collect::<String>();
        let only_x: Vec<_> = x.iter().filter(|l| !y.contains(l)).map(short).collect();
        let only_y: Vec<_> = y.iter().filter(|l| !x.contains(l)).map(short).collect();
        panic!("the devices differ\nonly on the first: {only_x:#?}\nonly on the second: {only_y:#?}");
    }
}

pub(super) struct Paired {
    pub(super) desktop: Result<Exchange, FlowError>,
    pub(super) phone: Result<Exchange, FlowError>,
    /// The digits the desktop asked for, and those the phone showed.
    asked: Option<String>,
    shown: Option<String>,
}

pub(super) fn new_secret(byte: u8) -> Zeroizing<[u8; SECRET_LEN]> {
    Zeroizing::new([byte; SECRET_LEN])
}

/// Pairs `phone` with `desktop`. `yes` is whether the person types the right digits on the desktop.
pub(super) fn pair(desktop: &Arc<LocalDb>, phone: &Arc<LocalDb>, yes: bool) -> Paired {
    pair_with(desktop, phone, Person { types_right_digits: yes, ..Person::default() }, Person::default())
}

fn pair_with(desktop: &Arc<LocalDb>, phone: &Arc<LocalDb>, desktop_person: Person, mut phone_person: Person) -> Paired {
    let secret = new_secret(0x61);
    let sid = [0x71u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
    let payload = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x61), port: window.address().port(), addresses: vec![LOOPBACK] };
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || {
            let cancel = Arc::new(AtomicBool::new(false));
            let mut person = desktop_person;
            let result = flow::pair_as_desktop(window, &secret, &cancel, &*desktop, "Desktop", &mut person);
            (result, person)
        })
    };
    let phone_result = flow::pair_as_phone(&payload, &**phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut phone_person);
    let (desktop_result, desktop_person) = handle.join().unwrap();
    Paired { desktop: desktop_result, phone: phone_result, asked: desktop_person.asked_for.clone(), shown: phone_person.shown.clone() }
}

/// One sync with a fresh code. `one_time` is the secret the desktop shows; `phone_uses` is the one the phone scanned.
fn sync_with(desktop: &Arc<LocalDb>, phone: &Arc<LocalDb>, one_time: u8, phone_uses: u8) -> (Result<(Exchange, String), FlowError>, Result<Exchange, FlowError>) {
    let run = sync_run(desktop, phone, one_time, phone_uses, Mode::Both, Person::default(), Person::default());
    (run.desktop, run.phone)
}

pub(super) struct Run {
    pub(super) desktop: Result<(Exchange, String), FlowError>,
    pub(super) phone: Result<Exchange, FlowError>,
    desktop_person: Person,
    phone_person: Person,
}

/// A sync that goes the way `mode` says, with the two people answering as `desktop_person` and `phone_person` do.
pub(super) fn sync_run(desktop: &Arc<LocalDb>, phone: &Arc<LocalDb>, one_time: u8, phone_uses: u8, mode: Mode, desktop_person: Person, mut phone_person: Person) -> Run {
    let paired = desktop.with(|c| peers::secrets(c)).unwrap();
    let ids: Vec<String> = paired.iter().map(|(id, _)| id.clone()).collect();
    let ikms: Vec<Ikm> = paired.iter().map(|(_, ps)| Ikm::for_sync(ps, &[one_time; SECRET_LEN])).collect();
    let sid = [0x72u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Sync, LOOPBACK, sid, ikms, limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(phone_uses), port: window.address().port(), addresses: vec![LOOPBACK] };
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = {
        let (desktop, cancel) = (desktop.clone(), cancel.clone());
        thread::spawn(move || {
            let mut person = desktop_person;
            let result = flow::sync_as_desktop(window, &cancel, &*desktop, "Desktop", &ids, mode, &mut person);
            (result, person)
        })
    };
    let phone_result = flow::sync_as_phone(&payload, &**phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut phone_person);
    if phone_result.is_err() && !matches!(&phone_result, Err(FlowError::Peer { .. })) {
        // the desktop is still waiting for a phone that never got in
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let (desktop_result, desktop_person) = handle.join().unwrap();
    Run { desktop: desktop_result, phone: phone_result, desktop_person, phone_person }
}

#[test]
fn a_new_phone_is_paired_after_the_person_types_the_digits_and_gets_a_full_copy() {
    let desktop = desktop_with_data();
    {
        let conn = desktop.conn.lock().unwrap();
        // a currency change before pairing: the phone takes the currency and the generation as they are
        drop(conn);
        let mut conn = desktop.conn.lock().unwrap();
        currency::change(&mut conn, "USD", Some("2"), "2026-03-15").unwrap();
    }
    let phone = db("RON");
    let result = pair(&desktop, &phone, true);

    let (on_desktop, on_phone) = (result.desktop.unwrap(), result.phone.unwrap());
    assert!(!on_desktop.differences && !on_phone.differences);
    let rows = count(&desktop, "SELECT (SELECT count(*) FROM categories) + (SELECT count(*) FROM transactions) + (SELECT count(*) FROM budgets) + (SELECT count(*) FROM recurring_transactions)");
    assert_eq!(on_phone.summary.added as i64, rows, "every row the desktop has came to the phone");
    let asked = result.asked.unwrap();
    assert_eq!(Some(asked.as_str()), result.shown.as_deref(), "the desktop asks for the digits that the phone shows");
    assert_eq!(asked.len(), 6);
    same(&desktop, &phone);
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions"), 3);
    assert_eq!(count(&phone, "SELECT amount_minor FROM transactions WHERE name = 'Coffee'"), 700, "in the desktop's currency, already converted");

    // each stores the other with the same secret
    let (d_peers, p_peers) = (desktop.with(|c| peers::list(c)).unwrap(), phone.with(|c| peers::list(c)).unwrap());
    assert_eq!((d_peers.len(), p_peers.len()), (1, 1));
    assert_eq!((d_peers[0].name.as_str(), p_peers[0].name.as_str()), ("Phone", "Desktop"));
    let (d_secret, p_secret) = (desktop.with(|c| peers::secrets(c)).unwrap(), phone.with(|c| peers::secrets(c)).unwrap());
    assert_eq!(*d_secret[0].1, *p_secret[0].1);
    assert!(d_peers[0].last_sync_at.is_some() && p_peers[0].last_sync_at.is_some());
    assert_eq!(text(&phone, "SELECT currency FROM settings"), "USD");
    assert_eq!(count(&phone, "SELECT currency_generation FROM settings"), 1);
}

fn text(db: &LocalDb, sql: &str) -> String {
    db.conn.lock().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn wrong_digits_on_the_desktop_pair_nothing_and_copy_nothing() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    let result = pair(&desktop, &phone, false);
    assert!(matches!(result.desktop, Err(FlowError::Declined)), "{:?}", result.desktop);
    assert!(matches!(result.phone, Err(FlowError::Declined)), "{:?}", result.phone);
    assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
    assert_eq!(phone.with(|c| peers::list(c)).unwrap().len(), 0);
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions"), 0);
    assert!(result.asked.is_some(), "the desktop had asked for the digits");
}

#[test]
fn whoever_only_has_the_pairing_code_gets_nothing_until_the_digits_are_typed_on_the_desktop() {
    let desktop = desktop_with_data();
    let thief = db("EUR");
    let (secret, sid) = (new_secret(0x61), [0x71u8; SESSION_ID_LEN]);
    let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
    let payload = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x61), port: window.address().port(), addresses: vec![LOOPBACK] };
    let handle = {
        let desktop = desktop.clone();
        // the person has no digits to type: the phone in their hand never got in
        thread::spawn(move || flow::pair_as_desktop(window, &secret, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &mut Person::default()))
    };
    let mut channel = net::connect(&payload, Ikm::for_pairing(&payload.secret), limits(), None).unwrap();
    let hello = Message::Hello(thief.with(|c| engine::hello(c, "Phone", "1.0.0", super::stamp::now_ms())).unwrap());
    // it goes on as if the digits had been right
    channel.send(&hello).unwrap();
    let _ = channel.send(&hello);
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Declined)));
    match channel.receive() {
        Ok(Message::Error(e)) => assert_eq!(e.code, "cancelled"),
        Ok(other) => panic!("the desktop sent {other:?}"),
        Err(_) => {}
    }
    assert!(channel.receive().is_err(), "nothing follows");
    assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
}

#[test]
fn a_new_phone_of_an_older_protocol_is_turned_down_before_the_desktop_asks_for_digits() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    let (secret, sid) = (new_secret(0x61), [0x71u8; SESSION_ID_LEN]);
    let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
    let payload = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x61), port: window.address().port(), addresses: vec![LOOPBACK] };
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || {
            let mut person = Person { types_right_digits: true, ..Person::default() };
            let result = flow::pair_as_desktop(window, &secret, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &mut person);
            (result, person.asked_for)
        })
    };
    let mut channel = net::connect(&payload, Ikm::for_pairing(&payload.secret), limits(), None).unwrap();
    let mut hello = phone.with(|c| engine::hello(c, "Phone", "1.0.6", super::stamp::now_ms())).unwrap();
    hello.protocol = 13;
    channel.send(&Message::Hello(hello)).unwrap();
    assert!(matches!(channel.receive(), Ok(Message::Error(e)) if e.code == "protocol_mismatch"));
    let (result, asked) = handle.join().unwrap();
    assert!(matches!(result, Err(FlowError::Sync(SyncError::ProtocolMismatch))) && asked.is_none());
    assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
}

#[test]
fn a_phone_that_already_holds_data_is_not_paired_and_never_connects() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    {
        let conn = phone.conn.lock().unwrap();
        let c = categories::create(&conn, "Mine", CategoryType::Expense).unwrap().id;
        spend(&conn, c, "Own", "1.00");
    }
    let secret = new_secret(0x61);
    let sid = [0x71u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
    let payload = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x61), port: window.address().port(), addresses: vec![LOOPBACK] };
    let result = flow::pair_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default());
    assert!(matches!(result, Err(FlowError::Sync(SyncError::NotEmpty))), "{result:?}");
    // the window is still open and unused
    let cancel = Arc::new(AtomicBool::new(true));
    assert!(matches!(window.accept(&cancel), Err(NetError::Cancelled)));
    assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
}

/// A phone whose only data is about accounts: an edit of the main account, a second account. A phone nobody touched is still empty.
#[test]
fn a_phone_whose_main_account_was_edited_or_that_has_a_second_account_is_not_paired() {
    type Edit = fn(&Connection);
    let edits: [(&str, Edit); 2] = [
        ("the main account was renamed", |c| {
            crate::accounts::update(c, crate::accounts::MAIN_ID, &crate::accounts::AccountPatch { name: Some("Wallet".into()), ..Default::default() }, "2026-03-15").unwrap();
        }),
        ("a second account", |c| {
            crate::accounts::create(c, &crate::accounts::NewAccount { name: "Cash".into(), kind: crate::accounts::Kind::Cash, number: None, opening_balance: None, opening_date: None, bic: None, notes: None, group: None, include_in_net_worth: None, virtual_balance: None, currency: None, rate: None, interest_rate: None, interest_period: None, installment: None }, "2026-03-15").unwrap();
        }),
    ];
    for (what, edit) in edits {
        let desktop = desktop_with_data();
        let phone = db("EUR");
        edit(&phone.conn.lock().unwrap());
        let secret = new_secret(0x61);
        let sid = [0x71u8; SESSION_ID_LEN];
        let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
        let payload = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x61), port: window.address().port(), addresses: vec![LOOPBACK] };
        let result = flow::pair_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default());
        assert!(matches!(result, Err(FlowError::Sync(SyncError::NotEmpty))), "{what}: {result:?}");
        assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
    }
}

/// The desktop's accounts, a transfer and the rows in them come to a new phone with the rest, and the main account is one.
#[test]
fn a_new_phone_gets_the_accounts_the_transfers_and_the_account_of_every_row_in_its_first_copy() {
    let desktop = desktop_with_data();
    {
        let conn = desktop.conn.lock().unwrap();
        let savings = crate::accounts::create(&conn, &crate::accounts::NewAccount { name: "Savings".into(), kind: crate::accounts::Kind::Savings, number: Some("IE29".into()), opening_balance: Some("500.00".into()), opening_date: Some("2026-01-01".into()), bic: None, notes: None, group: None, include_in_net_worth: None, virtual_balance: None, currency: None, rate: None, interest_rate: None, interest_period: None, installment: None }, "2026-03-15").unwrap().id;
        crate::accounts::transfers::create(
            &conn,
            &crate::accounts::transfers::NewTransfer { from_account_id: crate::accounts::MAIN_ID.to_string(), to_account_id: savings.to_string(), amount: "100.00".into(), date: "2026-03-05".into(), note: Some("saving".into()), to_amount: None },
        )
        .unwrap();
        let coffee: i64 = conn.query_row("SELECT id FROM transactions WHERE name = 'Coffee'", [], |r| r.get(0)).unwrap();
        transactions::update(&conn, coffee, &transactions::TransactionPatch { account_id: Some(savings.to_string()), ..Default::default() }).unwrap();
    }
    let phone = db("EUR");
    let result = pair(&desktop, &phone, true);
    let (on_desktop, on_phone) = (result.desktop.unwrap(), result.phone.unwrap());
    assert!(!on_desktop.differences && !on_phone.differences);
    same(&desktop, &phone);
    assert_eq!(count(&phone, "SELECT count(*) FROM accounts"), 2);
    assert_eq!(text(&phone, "SELECT a.name FROM transactions t JOIN accounts a ON a.id = t.account_id WHERE t.name = 'Coffee'"), "Savings");
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions t JOIN accounts a ON a.id = t.account_id WHERE a.id = 1"), 2, "the other payments are in the main account");
    assert_eq!(count(&phone, "SELECT amount_minor FROM transfers"), 10000);
    assert_eq!(count(&phone, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert!(crate::accounts::check(&phone.conn.lock().unwrap()).unwrap());
}

/// The details of the desktop's accounts (the main one's too) come to a new phone in its first copy, over a real connection.
#[test]
fn a_new_phone_gets_the_details_of_the_accounts_in_its_first_copy() {
    use crate::accounts::{self, AccountPatch, Kind, NewAccount};
    let desktop = desktop_with_data();
    {
        let conn = desktop.conn.lock().unwrap();
        accounts::update(
            &conn,
            accounts::MAIN_ID,
            &AccountPatch { bic: Some(Some("COBADEFFXXX".into())), notes: Some(Some("main\nbank".into())), group: Some(Some("Everyday".into())), include_in_net_worth: Some(false), virtual_balance: Some("-5.00".into()), ..Default::default() },
            "2026-03-15",
        )
        .unwrap();
        let card = NewAccount {
            name: "Card".into(),
            kind: Kind::CreditCard,
            number: None,
            opening_balance: Some("-100.00".into()),
            opening_date: Some("2026-01-01".into()),
            bic: Some("DEUTDEFF500".into()),
            notes: None,
            group: Some("Cards".into()),
            include_in_net_worth: None,
            virtual_balance: Some("1000.00".into()),
            currency: None, rate: None,
            interest_rate: None, interest_period: None, installment: None,
        };
        accounts::create(&conn, &card, "2026-03-15").unwrap();
    }
    let phone = db("EUR");
    let result = pair(&desktop, &phone, true);
    let (on_desktop, on_phone) = (result.desktop.unwrap(), result.phone.unwrap());
    assert!(!on_desktop.differences && !on_phone.differences);
    same(&desktop, &phone);
    let list = accounts::list(&phone.conn.lock().unwrap(), "2026-03-15").unwrap();
    assert_eq!(list, accounts::list(&desktop.conn.lock().unwrap(), "2026-03-15").unwrap(), "the same accounts, with the same details and the same `available`");
    assert_eq!(count(&phone, "SELECT count(*) FROM accounts"), 2, "the main account is one, not two");
    let main = &list[0];
    assert_eq!((main.bic.as_deref(), main.notes.as_deref(), main.group.as_deref(), main.include_in_net_worth, main.virtual_balance.as_str()), (Some("COBADEFFXXX"), Some("main\nbank"), Some("Everyday"), false, "-5.00"));
    let card = &list[1];
    assert_eq!((card.bic.as_deref(), card.group.as_deref(), card.include_in_net_worth, card.virtual_balance.as_str(), card.available.as_str()), (Some("DEUTDEFF500"), Some("Cards"), true, "1000.00", "900.00"));
    assert!(accounts::check(&phone.conn.lock().unwrap()).unwrap());
}

#[test]
fn a_phone_that_scanned_another_code_is_not_answered() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    let secret = new_secret(0x61);
    let sid = [0x71u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Pair, LOOPBACK, sid, vec![Ikm::for_pairing(&secret)], limits()).unwrap();
    let port = window.address().port();
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = {
        let (desktop, cancel) = (desktop.clone(), cancel.clone());
        thread::spawn(move || flow::pair_as_desktop(window, &secret, &cancel, &*desktop, "Desktop", &mut Person::default()))
    };
    let wrong = Payload { kind: Kind::Pair, session_id: sid, secret: new_secret(0x99), port, addresses: vec![LOOPBACK] };
    let result = flow::pair_as_phone(&wrong, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default());
    assert!(matches!(result, Err(FlowError::Net(NetError::Closed)) | Err(FlowError::Net(NetError::Timeout))), "{result:?}");
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Net(NetError::Cancelled))));
    assert_eq!(desktop.with(|c| peers::list(c)).unwrap().len(), 0);
}

#[test]
fn a_paired_phone_syncs_again_with_a_fresh_code_and_both_changes_meet() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    let first = pair(&desktop, &phone, true);
    first.desktop.unwrap();
    first.phone.unwrap();

    {
        let conn = desktop.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        spend(&conn, food, "From the desktop", "10.00");
    }
    {
        let conn = phone.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        spend(&conn, food, "From the phone", "20.00");
        conn.execute("UPDATE categories SET name = 'Groceries' WHERE id = ?1", [food]).unwrap();
    }
    let (on_desktop, on_phone) = sync_with(&desktop, &phone, 0x33, 0x33);
    let ((on_desktop, device), on_phone) = (on_desktop.unwrap(), on_phone.unwrap());
    assert!(!on_desktop.differences && !on_phone.differences);
    same(&desktop, &phone);
    assert_eq!(count(&desktop, "SELECT count(*) FROM transactions"), 5);
    assert_eq!(text(&desktop, "SELECT name FROM categories WHERE name LIKE 'Gro%'"), "Groceries");
    assert_eq!((on_desktop.summary.added, on_phone.summary.added), (1, 1));
    assert_eq!(device, desktop.with(|c| peers::list(c)).unwrap()[0].device_id);

    // and a third, with nothing new, finds nothing to compare
    let (a, b) = sync_with(&desktop, &phone, 0x34, 0x34);
    let ((a, _), b) = (a.unwrap(), b.unwrap());
    assert!(a.compared.is_empty() && b.compared.is_empty() && a.summary.is_empty() && b.summary.is_empty());
}

#[test]
fn a_code_from_another_time_is_refused() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    let before = snapshot(&phone.conn.lock().unwrap()).unwrap();
    let (on_desktop, on_phone) = sync_with(&desktop, &phone, 0x33, 0x44);
    assert!(matches!(on_phone, Err(FlowError::Net(NetError::Closed)) | Err(FlowError::Net(NetError::Timeout))), "{on_phone:?}");
    assert!(matches!(on_desktop, Err(FlowError::Net(NetError::Cancelled))), "the desktop never heard a valid message");
    assert_eq!(snapshot(&phone.conn.lock().unwrap()).unwrap(), before);
}

#[test]
fn a_phone_the_desktop_forgot_can_be_paired_again_without_being_erased() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    // The person removes the phone on the desktop. The phone keeps its data and its pairing.
    let id = desktop.with(|c| peers::list(c)).unwrap()[0].device_id.clone();
    assert!(desktop.with(|c| peers::remove(c, &id)).unwrap());
    // While apart, both change, and the currency is changed on the desktop.
    {
        let conn = phone.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        spend(&conn, food, "Bought on the phone", "5.00");
    }
    {
        let mut conn = desktop.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        spend(&conn, food, "Bought on the desktop", "6.00");
        currency::change(&mut conn, "GBP", Some("0.8"), "2026-03-16").unwrap();
    }
    let result = pair(&desktop, &phone, true);
    let (on_desktop, on_phone) = (result.desktop.unwrap(), result.phone.unwrap());
    assert!(!on_desktop.differences && !on_phone.differences);
    same(&desktop, &phone);
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions WHERE name IN ('Bought on the phone', 'Bought on the desktop')"), 2, "what each did while apart is on both");
    assert_eq!(text(&phone, "SELECT currency FROM settings"), "GBP", "the phone caught up with the currency change");
    assert_eq!(count(&phone, "SELECT amount_minor FROM transactions WHERE name = 'Bought on the phone'"), 400);
    // both are paired again, with the same new secret, and the phone has the desktop once
    let (d_peers, p_peers) = (desktop.with(|c| peers::list(c)).unwrap(), phone.with(|c| peers::list(c)).unwrap());
    assert_eq!((d_peers.len(), p_peers.len()), (1, 1));
    let (d_secret, p_secret) = (desktop.with(|c| peers::secrets(c)).unwrap(), phone.with(|c| peers::secrets(c)).unwrap());
    assert_eq!(*d_secret[0].1, *p_secret[0].1);
    // and an ordinary sync works afterwards
    let (a, b) = sync_with(&desktop, &phone, 0x36, 0x36);
    a.unwrap();
    b.unwrap();
}

#[test]
fn a_phone_with_data_from_another_desktop_is_turned_down_and_the_desktop_keeps_nothing() {
    let first_desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&first_desktop, &phone, true).phone.unwrap();
    // another desktop, with its own data
    let other = db("EUR");
    {
        let conn = other.conn.lock().unwrap();
        let c = categories::create(&conn, "Elsewhere", CategoryType::Expense).unwrap().id;
        spend(&conn, c, "Other", "1.00");
    }
    // the phone follows the clock of a desktop it is going to sync with, not of one it turns down
    let held = |db: &LocalDb| {
        db.with(|c| {
            let clock = c.query_row("SELECT offset_ms, last_ms, last_counter FROM sync_clock", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)));
            Ok((clock.unwrap(), snapshot(c).unwrap()))
        })
        .unwrap()
    };
    pause();
    let before = held(&phone);
    let result = pair(&other, &phone, true);
    assert!(matches!(result.phone, Err(FlowError::Sync(SyncError::NotEmpty))), "{:?}", result.phone);
    assert_eq!(held(&phone), before, "a turned-down pairing leaves the phone's clock and stamps alone");
    assert!(result.desktop.is_err());
    assert_eq!(other.with(|c| peers::list(c)).unwrap().len(), 0, "the other desktop stored nothing");
    assert_eq!(phone.with(|c| peers::list(c)).unwrap().len(), 1, "the phone is still paired with its own");
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions WHERE name = 'Other'"), 0);
}

// --- the same thing changed on both devices -----------------------------------------------------------------------------

/// Long enough that a change after it is stamped later than the sync before it. The time of a sync is Rust's clock, but the stamps
/// are SQLite's 'now', which on Windows moves in steps of about 15 ms, so a shorter pause there could stamp a change no later than
/// the sync and it would not count as changed since.
pub(super) fn pause() {
    thread::sleep(Duration::from_millis(20));
}

fn set_amount(db: &LocalDb, name: &str, minor: i64) {
    let rows = db.conn.lock().unwrap().execute("UPDATE transactions SET amount_minor = ?1 WHERE name = ?2", rusqlite::params![minor, name]).unwrap();
    assert_eq!(rows, 1);
}

fn amount(db: &LocalDb, name: &str) -> i64 {
    db.conn.lock().unwrap().query_row("SELECT amount_minor FROM transactions WHERE name = ?1", [name], |r| r.get(0)).unwrap()
}

fn add(db: &LocalDb, name: &str, minor: &str) {
    let conn = db.conn.lock().unwrap();
    let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
    spend(&conn, food, name, minor);
}

/// A desktop and a phone that have met, with Coffee (3.50) and Tea (2.00) on both, and a moment after it.
pub(super) fn met() -> (Arc<LocalDb>, Arc<LocalDb>) {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    pause();
    (desktop, phone)
}

#[test]
fn a_thing_changed_on_one_device_only_is_taken_without_asking() {
    let (desktop, phone) = met();
    set_amount(&phone, "Coffee", 999);
    let run = sync_run(&desktop, &phone, 0x41, 0x41, Mode::Both, Person::default(), Person::default());
    run.desktop.unwrap();
    run.phone.unwrap();
    assert!(run.desktop_person.reviewed.is_empty() && run.phone_person.reviewed.is_empty(), "nobody was asked");
    assert_eq!(amount(&desktop, "Coffee"), 999);
    same(&desktop, &phone);
}

#[test]
fn the_same_thing_changed_on_both_is_put_to_the_desktop_and_the_choice_holds_on_both() {
    for (choice, expected) in [(Choice::Theirs, 1000), (Choice::Mine, 2000)] {
        let (desktop, phone) = met();
        set_amount(&phone, "Coffee", 1000);
        pause();
        set_amount(&desktop, "Coffee", 2000);
        // another change that is not in dispute, on each side
        add(&phone, "Only on the phone", "1.00");
        add(&desktop, "Only on the desktop", "2.00");
        let run = sync_run(&desktop, &phone, 0x42, 0x42, Mode::Both, Person { choose: always(choice), ..Person::default() }, Person::default());
        let (on_desktop, on_phone) = (run.desktop.unwrap().0, run.phone.unwrap());
        assert!(!on_desktop.differences && !on_phone.differences);
        // the desktop was asked, once, and saw what differs; the phone only waited
        let (asked, more) = &run.desktop_person.reviewed[0];
        assert_eq!((asked.len(), *more), (1, 0));
        let view = &asked[0];
        assert_eq!((view.table, view.title.as_str()), (Table::Transactions, "Coffee"));
        assert_eq!(view.fields.len(), 1);
        assert_eq!((view.fields[0].field, view.fields[0].mine.as_str(), view.fields[0].theirs.as_str()), ("amount", "20.00", "10.00"));
        assert!(run.phone_person.waited && run.phone_person.reviewed.is_empty());
        // the true version is on both, and so is what was not in dispute
        assert_eq!(amount(&desktop, "Coffee"), expected, "{choice:?}");
        assert_eq!(amount(&phone, "Coffee"), expected, "{choice:?}");
        assert_eq!(count(&desktop, "SELECT count(*) FROM transactions WHERE name LIKE 'Only on %'"), 2);
        same(&desktop, &phone);
        // and it stays so: the next sync finds nothing in dispute
        pause();
        let again = sync_run(&desktop, &phone, 0x43, 0x43, Mode::Both, Person::default(), Person::default());
        again.desktop.unwrap();
        assert!(again.desktop_person.reviewed.is_empty());
        assert_eq!(amount(&phone, "Coffee"), expected);
    }
}

#[test]
fn the_main_account_renamed_on_both_is_put_to_the_desktop_with_its_name_and_the_choice_holds_on_both() {
    for (choice, expected) in [(Choice::Theirs, "Phone wallet"), (Choice::Mine, "Desktop wallet")] {
        let (desktop, phone) = met();
        for (db, name) in [(&phone, "Phone wallet"), (&desktop, "Desktop wallet")] {
            pause();
            crate::accounts::update(&db.conn.lock().unwrap(), crate::accounts::MAIN_ID, &crate::accounts::AccountPatch { name: Some(name.into()), ..Default::default() }, "2026-03-15").unwrap();
        }
        let run = sync_run(&desktop, &phone, 0x48, 0x48, Mode::Both, Person { choose: always(choice), ..Person::default() }, Person::default());
        let (on_desktop, on_phone) = (run.desktop.unwrap().0, run.phone.unwrap());
        assert!(!on_desktop.differences && !on_phone.differences);
        let (asked, more) = &run.desktop_person.reviewed[0];
        assert_eq!((asked.len(), *more), (1, 0));
        let view = &asked[0];
        assert_eq!((view.table, view.title.as_str()), (Table::Accounts, "Desktop wallet"));
        assert_eq!(view.fields.iter().map(|f| (f.field, f.mine.as_str(), f.theirs.as_str())).collect::<Vec<_>>(), [("name", "Desktop wallet", "Phone wallet")]);
        for db in [&desktop, &phone] {
            assert_eq!(text(db, "SELECT name FROM accounts"), expected, "{choice:?}");
        }
        same(&desktop, &phone);
    }
}

#[test]
fn a_sync_to_the_desktop_sends_nothing_back_and_the_desktop_decides() {
    let (desktop, phone) = met();
    set_amount(&phone, "Coffee", 1000);
    pause();
    set_amount(&desktop, "Coffee", 2000);
    add(&phone, "Only on the phone", "1.00");
    add(&desktop, "Only on the desktop", "2.00");
    let run = sync_run(&desktop, &phone, 0x44, 0x44, Mode::ToDesktop, Person { choose: always(Choice::Theirs), ..Person::default() }, Person::default());
    let (on_desktop, on_phone) = (run.desktop.unwrap().0, run.phone.unwrap());
    assert!(on_desktop.one_way && on_phone.one_way && !on_desktop.differences, "the two are not meant to end equal");
    assert_eq!(run.desktop_person.reviewed.len(), 1, "the device that takes the changes in decides");
    assert_eq!(amount(&desktop, "Coffee"), 1000, "the phone's version was chosen");
    assert_eq!(count(&desktop, "SELECT count(*) FROM transactions WHERE name = 'Only on the phone'"), 1, "the phone's new row came");
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions WHERE name = 'Only on the desktop'"), 0, "nothing went back to the phone");
    assert_eq!(amount(&phone, "Coffee"), 1000);
}

#[test]
fn a_sync_to_the_phone_is_decided_on_the_phone_and_the_desktop_waits() {
    let (desktop, phone) = met();
    set_amount(&phone, "Coffee", 1000);
    pause();
    set_amount(&desktop, "Coffee", 2000);
    add(&phone, "Only on the phone", "1.00");
    add(&desktop, "Only on the desktop", "2.00");
    let run = sync_run(&desktop, &phone, 0x45, 0x45, Mode::ToPhone, Person::default(), Person { choose: always(Choice::Mine), ..Person::default() });
    run.desktop.unwrap();
    run.phone.unwrap();
    assert_eq!(run.phone_person.reviewed.len(), 1, "the phone takes the changes in, so the phone decides");
    assert!(run.desktop_person.waited && run.desktop_person.reviewed.is_empty());
    let view = &run.phone_person.reviewed[0].0[0];
    assert_eq!((view.fields[0].mine.as_str(), view.fields[0].theirs.as_str()), ("10.00", "20.00"), "mine is the phone's, theirs the desktop's");
    assert_eq!(amount(&phone, "Coffee"), 1000, "the phone kept its own");
    assert_eq!(amount(&desktop, "Coffee"), 2000, "and the desktop was not changed");
    assert_eq!(count(&phone, "SELECT count(*) FROM transactions WHERE name = 'Only on the desktop'"), 1, "the desktop's new row came");
    assert_eq!(count(&desktop, "SELECT count(*) FROM transactions WHERE name = 'Only on the phone'"), 0, "nothing went back to the desktop");
}

#[test]
fn a_change_on_one_side_against_a_delete_on_the_other_is_a_conflict_too() {
    for choice in [Choice::Theirs, Choice::Mine] {
        let (desktop, phone) = met();
        // the phone edits Coffee, the desktop deletes it
        set_amount(&phone, "Coffee", 1000);
        pause();
        {
            let conn = desktop.conn.lock().unwrap();
            let id: i64 = conn.query_row("SELECT id FROM transactions WHERE name = 'Coffee'", [], |r| r.get(0)).unwrap();
            transactions::delete(&conn, id).unwrap();
        }
        // The desktop reviews; "mine" is the delete, "theirs" is the edit.
        let run = sync_run(&desktop, &phone, 0x46, 0x46, Mode::Both, Person { choose: always(choice), ..Person::default() }, Person::default());
        run.desktop.unwrap();
        run.phone.unwrap();
        let view = &run.desktop_person.reviewed[0].0[0];
        assert!(view.mine_deleted && !view.theirs_deleted, "the desktop's version is the delete");
        assert!(view.fields.iter().any(|f| f.field == "amount" && f.mine.is_empty() && f.theirs == "10.00"), "what the other side still has is shown: {:?}", view.fields);
        // Choice::Theirs keeps the edited row; Choice::Mine keeps the delete
        let left = count(&desktop, "SELECT count(*) FROM transactions WHERE name = 'Coffee'");
        assert_eq!(left, if choice == Choice::Theirs { 1 } else { 0 });
        same(&desktop, &phone);
    }
}

#[test]
fn a_reviewer_who_gives_up_ends_the_sync_and_nothing_changes() {
    let (desktop, phone) = met();
    set_amount(&phone, "Coffee", 1000);
    pause();
    set_amount(&desktop, "Coffee", 2000);
    add(&phone, "Only on the phone", "1.00");
    let run = sync_run(&desktop, &phone, 0x47, 0x47, Mode::Both, Person::default(), Person::default());
    assert!(matches!(run.desktop, Err(FlowError::Declined)), "{:?}", run.desktop.map(|_| ()));
    assert!(matches!(run.phone, Err(FlowError::Declined)), "{:?}", run.phone);
    assert_eq!(amount(&desktop, "Coffee"), 2000);
    assert_eq!(amount(&phone, "Coffee"), 1000);
    assert_eq!(count(&desktop, "SELECT count(*) FROM transactions WHERE name = 'Only on the phone'"), 0);
}

#[test]
fn a_device_the_desktop_forgot_can_no_longer_sync() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    let id = desktop.with(|c| peers::list(c)).unwrap()[0].device_id.clone();
    assert!(desktop.with(|c| peers::remove(c, &id)).unwrap());

    let sid = [0x72u8; SESSION_ID_LEN];
    // with nobody paired there is nothing that could open a message, but a window can still be open
    let window = Window::open(Kind::Sync, LOOPBACK, sid, vec![], limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(0x33), port: window.address().port(), addresses: vec![LOOPBACK] };
    let cancel = Arc::new(AtomicBool::new(false));
    let handle = {
        let cancel = cancel.clone();
        thread::spawn(move || window.accept(&cancel).map(|_| ()))
    };
    let result = flow::sync_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default());
    assert!(matches!(result, Err(FlowError::Net(NetError::Closed)) | Err(FlowError::Net(NetError::Timeout))), "{result:?}");
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(matches!(handle.join().unwrap(), Err(NetError::Cancelled)));
}

#[test]
fn a_currency_change_made_after_pairing_reaches_the_phone_at_the_next_sync() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    {
        let conn = phone.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        spend(&conn, food, "Euros on the phone", "5.00");
    }
    {
        let mut conn = desktop.conn.lock().unwrap();
        currency::change(&mut conn, "GBP", Some("0.8"), "2026-03-16").unwrap();
    }
    let (a, b) = sync_with(&desktop, &phone, 0x35, 0x35);
    a.unwrap();
    b.unwrap();
    same(&desktop, &phone);
    assert_eq!(text(&phone, "SELECT currency FROM settings"), "GBP");
    assert_eq!(count(&phone, "SELECT amount_minor FROM transactions WHERE name = 'Euros on the phone'"), 400, "converted on the phone, then sent");
    assert_eq!(count(&desktop, "SELECT amount_minor FROM transactions WHERE name = 'Euros on the phone'"), 400);
}

#[test]
fn the_phone_is_told_why_a_sync_stops() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();

    // a phone from another version of the app: its hello says another schema
    let paired = desktop.with(|c| peers::secrets(c)).unwrap();
    let sid = [0x72u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Sync, LOOPBACK, sid, vec![Ikm::for_sync(&paired[0].1, &[0x36; SECRET_LEN])], limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(0x36), port: window.address().port(), addresses: vec![LOOPBACK] };
    let ids = vec![paired[0].0.clone()];
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || flow::sync_as_desktop(window, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &ids, Mode::Both, &mut Person::default()))
    };
    let mut channel = net::connect(&payload, Ikm::for_sync(&paired[0].1, &payload.secret), limits(), None).unwrap();
    let mut hello = phone.with(|c| engine::hello(c, "Phone", "9.9.9", super::stamp::now_ms())).unwrap();
    hello.schema += 1;
    channel.send(&Message::Hello(hello)).unwrap();
    let _desktops_hello = channel.receive();
    let reply = channel.receive();
    // either the hello of the desktop and then the error, or the error at once
    let code = match reply {
        Ok(Message::Error(e)) => e.code,
        Ok(other) => match channel.receive() {
            Ok(Message::Error(e)) => e.code,
            r => panic!("expected an error after {other:?}, got {r:?}"),
        },
        Err(e) => panic!("{e}"),
    };
    assert_eq!(code, "schema_mismatch");
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Sync(SyncError::SchemaMismatch { newer_here: false }))));
}

/// A phone that says it speaks `protocol` is told to update, over a real connection, and the desktop's sync ends with that error.
fn a_phone_of_an_older_protocol_is_told_to_update(protocol: u32) {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    let paired = desktop.with(|c| peers::secrets(c)).unwrap();
    let sid = [0x72u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Sync, LOOPBACK, sid, vec![Ikm::for_sync(&paired[0].1, &[0x37; SECRET_LEN])], limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(0x37), port: window.address().port(), addresses: vec![LOOPBACK] };
    let ids = vec![paired[0].0.clone()];
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || flow::sync_as_desktop(window, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &ids, Mode::Both, &mut Person::default()))
    };
    let mut channel = net::connect(&payload, Ikm::for_sync(&paired[0].1, &payload.secret), limits(), None).unwrap();
    let mut hello = phone.with(|c| engine::hello(c, "Phone", "0.9.0", super::stamp::now_ms())).unwrap();
    assert_eq!(hello.protocol, 14);
    hello.protocol = protocol;
    channel.send(&Message::Hello(hello)).unwrap();
    let _desktops_hello = channel.receive();
    let code = match channel.receive() {
        Ok(Message::Error(e)) => e.code,
        Ok(other) => match channel.receive() {
            Ok(Message::Error(e)) => e.code,
            r => panic!("expected an error after {other:?}, got {r:?}"),
        },
        Err(e) => panic!("{e}"),
    };
    assert_eq!(code, "protocol_mismatch");
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Sync(SyncError::ProtocolMismatch))));
}

#[test]
fn a_phone_of_the_version_before_accounts_is_told_to_update() {
    a_phone_of_an_older_protocol_is_told_to_update(8);
}

#[test]
fn a_phone_of_the_version_before_the_details_of_an_account_is_told_to_update() {
    a_phone_of_an_older_protocol_is_told_to_update(9);
}

#[test]
fn a_phone_of_the_version_before_a_currency_per_account_is_told_to_update() {
    a_phone_of_an_older_protocol_is_told_to_update(10);
}

#[test]
fn a_phone_of_the_version_before_stashes_is_told_to_update() {
    a_phone_of_an_older_protocol_is_told_to_update(11);
}

#[test]
fn a_phone_of_the_version_that_checks_the_digits_itself_is_told_to_update() {
    a_phone_of_an_older_protocol_is_told_to_update(13);
}

#[test]
fn a_phone_with_stamps_from_the_future_is_pulled_back_over_a_real_connection_and_the_computers_clock_stays_as_it_is() {
    const DAY: i64 = 86_400_000;
    let (desktop, phone) = met();
    // the phone's clock was 3 days ahead when it changed Coffee (the triggers read the real clock, so the skew goes in the offset)
    {
        let conn = phone.conn.lock().unwrap();
        conn.execute("UPDATE sync_clock SET offset_ms = ?1", [3 * DAY]).unwrap();
        conn.execute("UPDATE transactions SET amount_minor = 999 WHERE name = 'Coffee'", []).unwrap();
        conn.execute("UPDATE sync_clock SET offset_ms = 0", []).unwrap();
    }
    let ahead: String = text(&phone, "SELECT stamp FROM transactions WHERE name = 'Coffee'");
    assert!(super::stamp::Stamp::parse(&ahead).unwrap().ms > super::stamp::now_ms() + 2 * DAY as u64);

    let run = sync_run(&desktop, &phone, 0x42, 0x42, Mode::Both, Person::default(), Person::default());
    let (on_desktop, _) = run.desktop.unwrap();
    let on_phone = run.phone.unwrap();
    assert!(!on_desktop.differences && !on_phone.differences);
    assert_eq!(amount(&desktop, "Coffee"), 999, "the phone's change was not refused for its date");
    same(&desktop, &phone);

    let newest = phone.with(|c| Ok(super::stamp::max_stamp(c).unwrap().unwrap())).unwrap();
    assert!(newest.ms <= super::stamp::now_ms(), "nothing on the phone is dated after the computer's time");
    assert_eq!(desktop.with(|c| Ok(super::stamp::offset_ms(c).unwrap())).unwrap(), 0, "the computer's offset is always 0");
    let offset = phone.with(|c| Ok(super::stamp::offset_ms(c).unwrap())).unwrap();
    assert!(offset.abs() < 5_000, "two clocks on one machine: {offset}");
    assert!(on_phone.warnings.is_empty() && on_desktop.warnings.is_empty());

    // the time of the last sync is on the same clock as the stamps, so a change made now counts as made since then
    pause();
    phone.conn.lock().unwrap().execute("UPDATE transactions SET amount_minor = 111 WHERE name = 'Tea'", []).unwrap();
    let waiting = phone.with(|c| Ok(peers::list(c).unwrap()[0].changes_waiting)).unwrap();
    assert_eq!(waiting, Some(1));
}

#[test]
fn a_locked_desktop_ends_the_sync_and_says_so() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    // the idle lock fires between the QR code and the phone's arrival
    let paired = desktop.with(|c| peers::secrets(c)).unwrap();
    let ids = vec![paired[0].0.clone()];
    let sid = [0x72u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Sync, LOOPBACK, sid, vec![Ikm::for_sync(&paired[0].1, &[0x37; SECRET_LEN])], limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(0x37), port: window.address().port(), addresses: vec![LOOPBACK] };
    desktop.locked.store(true, std::sync::atomic::Ordering::Relaxed);
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || flow::sync_as_desktop(window, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &ids, Mode::Both, &mut Person::default()))
    };
    let result = flow::sync_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default());
    assert!(matches!(&result, Err(FlowError::Peer { code, .. }) if code == "busy"), "{result:?}");
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Sync(SyncError::Locked))));
}

#[test]
fn a_message_that_does_not_belong_ends_the_sync() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    pair(&desktop, &phone, true).phone.unwrap();
    let paired = desktop.with(|c| peers::secrets(c)).unwrap();
    let sid = [0x72u8; SESSION_ID_LEN];
    let window = Window::open(Kind::Sync, LOOPBACK, sid, vec![Ikm::for_sync(&paired[0].1, &[0x38; SECRET_LEN])], limits()).unwrap();
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret: new_secret(0x38), port: window.address().port(), addresses: vec![LOOPBACK] };
    let ids = vec![paired[0].0.clone()];
    let handle = {
        let desktop = desktop.clone();
        thread::spawn(move || flow::sync_as_desktop(window, &Arc::new(AtomicBool::new(false)), &*desktop, "Desktop", &ids, Mode::Both, &mut Person::default()))
    };
    let mut channel = net::connect(&payload, Ikm::for_sync(&paired[0].1, &payload.secret), limits(), None).unwrap();
    channel.send(&Message::Done(super::wire::DoneMessage { hash: "0".repeat(64) })).unwrap();
    assert!(matches!(handle.join().unwrap(), Err(FlowError::Protocol(_))));
}

#[test]
fn a_pairing_phone_cannot_use_a_sync_code_and_the_other_way_round() {
    let desktop = desktop_with_data();
    let phone = db("EUR");
    let secret = new_secret(0x61);
    let sid = [0x71u8; SESSION_ID_LEN];
    let payload = Payload { kind: Kind::Sync, session_id: sid, secret, port: 1, addresses: vec![LOOPBACK] };
    assert!(matches!(flow::pair_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default()), Err(FlowError::Protocol(_))));
    let payload = Payload { kind: Kind::Pair, ..payload };
    assert!(matches!(flow::sync_as_phone(&payload, &*phone, "Phone", limits(), Arc::new(AtomicBool::new(false)), &mut Person::default()), Err(FlowError::Protocol(_))));
    let _ = desktop;
}

#[test]
fn big_databases_in_both_directions_cross_a_real_connection_without_a_standstill() {
    let desktop = db("EUR");
    let phone = db("EUR");
    {
        let conn = desktop.conn.lock().unwrap();
        let food = categories::create(&conn, "Food", CategoryType::Expense).unwrap().id;
        conn.execute_batch("BEGIN").unwrap();
        for i in 0..4000 {
            conn.execute(
                "INSERT INTO transactions (category_id, name, amount_minor, payment_date, description) VALUES (?1, ?2, ?3, '2026-03-02', 'a description of some length to make the rows less small')",
                rusqlite::params![food, format!("desktop {i}"), 100 + i],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT").unwrap();
    }
    pair(&desktop, &phone, true).phone.unwrap();
    for (who, n) in [(&desktop, 3000), (&phone, 3000)] {
        let conn = who.conn.lock().unwrap();
        let food: i64 = conn.query_row("SELECT id FROM categories WHERE name = 'Food'", [], |r| r.get(0)).unwrap();
        conn.execute_batch("BEGIN").unwrap();
        for i in 0..n {
            conn.execute(
                "INSERT INTO transactions (category_id, name, amount_minor, payment_date, description) VALUES (?1, ?2, ?3, '2026-03-02', 'another description of some length for these rows too')",
                rusqlite::params![food, format!("more {i}"), 7 + i],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT").unwrap();
    }
    let (a, b) = sync_with(&desktop, &phone, 0x39, 0x39);
    let ((a, _), b) = (a.unwrap(), b.unwrap());
    assert!(!a.differences && !b.differences);
    assert_eq!(count(&desktop, "SELECT count(*) FROM transactions"), 10_000);
    same(&desktop, &phone);
    assert_eq!(a.compared, vec![Table::Transactions]);
}

// --- documents ------------------------------------------------------------------------------------------------------------

fn document_name(db: &LocalDb) -> String {
    db.conn.lock().unwrap().query_row("SELECT name FROM documents", [], |r| r.get(0)).unwrap()
}

#[test]
fn a_document_renamed_on_both_devices_is_put_to_the_desktop_with_what_differs_and_the_choice_holds_on_both() {
    for (choice, expected) in [(Choice::Theirs, "Warranty (phone).pdf"), (Choice::Mine, "Warranty (desktop).pdf")] {
        let (desktop, phone) = met();
        // a document the desktop made, which both now hold; its file is not part of this sync
        desktop.conn.lock().unwrap().execute(
            "INSERT INTO documents (name, media_type, size_bytes, sha256, document_date) VALUES ('Warranty.pdf', 'application/pdf', 1000, ?1, '2026-03-02')",
            ["ab".repeat(32)],
        )
        .unwrap();
        let first = sync_run(&desktop, &phone, 0x51, 0x51, Mode::Both, Person::default(), Person::default());
        first.desktop.unwrap();
        first.phone.unwrap();
        assert_eq!(document_name(&phone), "Warranty.pdf");
        pause();

        phone.conn.lock().unwrap().execute("UPDATE documents SET name = 'Warranty (phone).pdf', keep_on_phone = 1", []).unwrap();
        pause();
        desktop.conn.lock().unwrap().execute("UPDATE documents SET name = 'Warranty (desktop).pdf'", []).unwrap();
        let run = sync_run(&desktop, &phone, 0x52, 0x52, Mode::Both, Person { choose: always(choice), ..Person::default() }, Person::default());
        let (on_desktop, on_phone) = (run.desktop.unwrap().0, run.phone.unwrap());
        assert!(!on_desktop.differences && !on_phone.differences);

        let (asked, more) = &run.desktop_person.reviewed[0];
        assert_eq!((asked.len(), *more), (1, 0));
        let view = &asked[0];
        assert_eq!(view.table, Table::Documents);
        assert_eq!(view.title, "Warranty (desktop).pdf", "the title is the name of this device's version");
        let fields: Vec<(&str, &str, &str)> = view.fields.iter().map(|f| (f.field, f.mine.as_str(), f.theirs.as_str())).collect();
        assert_eq!(fields, [("name", "Warranty (desktop).pdf", "Warranty (phone).pdf"), ("keepOnPhone", "no", "yes")], "{choice:?}");

        // the true version is on both, as a whole (the switch goes with the name)
        assert_eq!(document_name(&desktop), expected, "{choice:?}");
        assert_eq!(document_name(&phone), expected, "{choice:?}");
        let keep = |db: &LocalDb| db.conn.lock().unwrap().query_row("SELECT keep_on_phone FROM documents", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(keep(&desktop), keep(&phone));
        same(&desktop, &phone);
        // and it stays so
        pause();
        let again = sync_run(&desktop, &phone, 0x53, 0x53, Mode::Both, Person::default(), Person::default());
        again.desktop.unwrap();
        assert!(again.desktop_person.reviewed.is_empty());
        assert_eq!(document_name(&phone), expected);
    }
}
