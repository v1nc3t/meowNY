# Sync design

How the phone and the computer sync, directly, with no server. Section numbers are cited in the code; keep them.
User side: the [guide](https://v1nc3t.github.io/meowNY/guide.html#phone).

## In short

- The phone keeps a full copy. Both devices can change everything, and the phone works alone.
- Every sync starts on the unlocked computer, which shows a QR code. Both devices are on the same network.
- No server, relay or open router port.
- A sync needs the pairing secret (the paired phone) and a one-time secret (the screen right now).
- The larger stamp wins a row. A row changed on both sides is shown, and you choose.

## 1. What it has to do

- The phone is a full copy; both devices can change everything, and the phone works alone away from home.
- Every sync starts on the unlocked desktop, which shows a QR code; both devices are on the same network.
- No server, relay, signalling or open router port. Few dependencies: the crypto crates the app already has, `std::net`.
- Not goals: sync over the internet, many devices, merging inside a field, syncing tokens or backup settings.

## 2. The pieces

| Name | What | Where |
|---|---|---|
| Device id | 16 random bytes per device | `sync_clock` |
| Pairing secret (PS) | 32 random bytes, made at pairing | Encrypted database of both (`sync_peers`); never in a backup, export, CLI answer or sync |
| One-time secret (OTS) | 32 random bytes per sync | The QR code and memory, never stored |
| Session id | 8 random bytes per sync | The QR code |

A sync needs both the PS (the paired phone) and the OTS (the screen right now).

## 3. One sync in one picture

```
Phone                                         Desktop (unlocked): listener on its home address, shows QR
scan QR (session id, OTS, address, port)
 ── M1: hello sealed with K1 ────────────▶   tries each PS; silent if none opens it
 ◀──────────── M2: reply sealed with K2 ──   only a desktop with PS and OTS can make it
 ═══ numbered sealed frames: hello, currency, hashes, digest, rows, done, then documents' files ═══
```

The phone dials the desktop's home-network address; networks that isolate devices do not work.

## 4. The QR codes

`MNY1:` then base64url (no padding), big-endian: version `1` (1 byte), kind (1: `1` sync, `2` pair), session id (8),
secret (32: OTS, or the new PS when pairing), port (2), address count (1, up to 4), each address as family `4`/`6` (1)
plus 4 or 16 bytes. Expiry is the desktop's own timer (2 minutes sync, 5 pairing), never the phone's clock. The
address is the system's choice, shown in words, with a field to type another.

## 5. Pairing (once)

1. Desktop "add a phone": new PS, a 5-minute listener for one connection, a kind-2 QR holding the PS.
2. The phone connects; the section 6 handshake runs with the PS alone.
3. Both derive a 6-digit check code (`HKDF-Expand(prk, "check")`, first 4 bytes mod 1,000,000). The phone shows it,
   the person **types** it on the desktop, which compares it itself. Three misses end the pairing. The desktop sends nothing
   but an error, and stores nothing, before a match; there is no message with which a phone can say that the digits were right.
4. Ids and names are swapped; the desktop sends the full copy. Nothing is stored before the digits match.

Only an empty phone pairs (or one already paired with this desktop, which keeps its data). The PS is in the clear in
the pairing QR: single use, short life and the digits defend it. Someone who photographs the code and connects first gets
nothing, because the person has no phone in hand that shows the digits; section 7 says what a photo still gives.

## 6. The connection and the handshake

TCP on the one shown address, random port. `seal` is ChaCha20-Poly1305; `ikm` is `PS || OTS` for a sync, `PS` for a
pairing.

```
M1 (66 bytes)  header = "MNY1" || kind(1) || session_id(8) || Np(32)
               K1 = HKDF(salt = "MNY1" || kind || session_id || Np, ikm, info = "k1")
               M1 = header || seal(K1, nonce = 12 zero bytes, aad = header, "hello")
M2 (53 bytes)  prk = HKDF-Extract(salt = "MNY1" || kind || session_id || Np || Nd, ikm);  K2 = Expand(prk, "k2")
               M2 = Nd || seal(K2, nonce = 12 zero bytes, aad = M1 || Nd, "reply")
Keys           K_p2d = Expand(prk, "p2d"), K_d2p = Expand(prk, "d2p")
Frames         length(4) || seal(K_dir, nonce = 0x00000000 || counter(8), aad = dir(1) || counter(8), plaintext)
               dir 0x01 phone to desktop, 0x02 back; counter from 0, exactly +1 each frame; at most 64 KiB
```

- The desktop reads 66 bytes within 3 seconds, closes silently on anything wrong, burns the OTS as soon as M1 opens,
  and closes the listener after 5 bad handshakes or 30 connections.
- A wrong, repeated or skipped counter, a frame that does not open, or a reflected frame ends the session.
- Limits, for sending as for receiving, and a cancel or a lock ends both at once: 10 minutes, 30 seconds of silence, 256 MiB.

## 7. What each secret is for

Network only, a photo of a sync QR, or the PS alone: no sync, nothing readable. PS plus the QR of a window still open:
one sync in that window. PS plus a photo of an old QR plus a recording of that session: that session can be read.
There is no Diffie-Hellman step, so that last case is the honest limit.

A photo of the **pairing** QR is worth more, for it holds the PS. With it, someone on the network path at that moment can read
the pairing and its full copy, from a recording too, and can stand between the two devices: the side that answers picks `Nd` last,
so it can try values until both codes are the same six digits. They also have the PS from then on, which still needs the QR of a
sync to be of use. Pair where nobody can see the screen. Closing this takes an ephemeral key exchange with a commitment
(section 15). Secrets are 256 random bits, not passwords.

## 8. What is sent, and how the two sides end up equal

JSON messages with a `t` field, one per frame, long lists split. Money in minor units.

1. `hello`: id, name, versions (schema must match; protocol 14: the digits of a pairing are typed on the desktop), wall clock (a gap
   above a minute is told to the person, never stops the sync; section 10), currency generation, `since`, and the direction the
   desktop chose (both ways, to the computer, to the phone). Right after it the phone takes the computer's clock as the reference
   (section 10).
2. `currency`: changes the phone has not seen, applied before anything else (section 11).
3. `hashes` per table, then `digest` (`sync_id`, stamp, deleted) for tables that differ.
4. `rows`: each side sends what the other lacks or has older; deletions as markers. One-way syncs refuse the other side's rows.
5. **Conflicts:** a row changed on both since their last sync. The receiving side reviews up to 200 side by side;
   the choice is carried out with stamps only, then lists are compared again.
6. Apply in one transaction (section 12), count for the summary, then `done` compares a hash of the final state.
7. Documents' files move after `done` (`documents-design.md`, section 9).

States are compared, not change logs, so a broken or half sync is repaired by the next.

## 9. Database changes

Migrations `0008`, `0009`, `0012`, `0013`, `0014`, `0015`, `0016`, `0017`, `0018`, `0019`, `0020`, `0021`: a random `sync_id` and a `stamp` on every shared row (`categories`,
`budgets`, `recurring_transactions`, `transactions`, `people`, `ledger_entries`, `accounts`, `transfers`, `stashes`, `stash_entries`, `documents`, `document_links`, the
shared part of `settings`); `sync_deleted` markers made by delete triggers; `categories.merged_into`; `categories.position` (the order the person chose, per type; a move gives the row a new stamp,
so it travels in the category row, and ties are settled by id); `recurring_transactions.skipped_dates` (a JSON array of the later
occurrences skipped one by one, sorted, at most 100; part of protocol 5, checked when a row arrives); `sync_clock`;
`sync_peers`; `currency_changes`; `transactions.paid_by` and `recurring_transactions.split_paid_by` (the friend who paid a split
bill, sent as that person's `sync_id`; part of protocol 8); `accounts` (the main account has the same `sync_id` and the oldest stamp on every
device, so it is one account without a merge; `accounts.position` travels in the row) and `transfers`; `account_id` of `transactions`,
`recurring_transactions` and `ledger_entries`, sent as the account's `sync_id`; part of protocol 9; the five columns of `accounts` that `0019` adds, `bic`, `notes`,
`group_name` (sent as `group`), `include_net_worth` and `virtual_balance_minor`, which travel in the account's row like the others; part of protocol 10; the four columns that `0020` adds, `accounts.currency` and `accounts.rate` (sent as `currency` and `rate`), `transactions.native_amount_minor` (`nativeAmountMinor`) and `transfers.to_amount_minor` (`toAmountMinor`), which travel in their rows, all optional on the wire; part of protocol 11; `stashes` (money set aside in an account for a goal; the row names its account by the account's `sync_id`, and `position` travels in it) and `stash_entries` (the row names its stash and the transfer that came with it, if there is one, by their `sync_id`s; the sign of `amountMinor` says an add from a take), whose deletion triggers and the one that gives the entries of a deleted transfer a stamp are in `0021`; part of protocol 12; the columns that `0022` adds (`docs/loans-deposits-design.md`, section 7): `accounts.rate_milli`, `rate_period` and `installment_minor` (sent as `interestRate`, `interestPeriod` and `installment`, all three null for an account with none; the rate is the percent times 1000 as an integer, the period `MONTHLY` or `YEARLY`, and a rate and its period are there together; an installment is for a credit, a loan or a mortgage only), the three kinds of account you owe on (`CREDIT`, `LOAN`, `MORTGAGE`) in `accounts.kind`, and `stashes.kind` (`GOAL` or `DEPOSIT`), `rate_milli`, `rate_period`, `start_date`, `broken_on` and `returned_on` (sent as `kind`, `interestRate`, `interestPeriod`, `startDate`, `brokenOn` and `returnedOn`; the five after the kind are there for a deposit and null for a goal, and the maturity of a deposit is the `targetDate` the row has already); part of protocol 13. A row with a kind, a rate, a period or a day the checks of the columns refuse is refused like any bad row. The state of a deposit and what a liability owes are worked out and never sent; `brokenOn` and `returnedOn` are columns of the row and travel with it, the stash rules not being checked on a row that arrives. In the list of differences of a conflict they are the fields `interestRate` (the percent as the screens write it, empty for none), `interestPeriod` and `installment` of an account, and `kind`, `interestRate`, `interestPeriod`, `startDate`, `brokenOn` and `returnedOn` of a stash. What a stash holds is the sum of its entries and is never sent. Stamps come from triggers, which stand aside while
`sync_clock.applying` is on (`0016` adds `sync_clock.offset_ms` to the clock they read, section 10). A
bill's parts and a recurring item's template travel inside their parent's row. Never synced: `audit_log`,
`backup_schedule`, `api_tokens`, `sync_peers`, `sync_clock`, the language, lock settings.

## 10. Stamps and the clock

`{ms:013}-{counter:04x}-{first 8 hex of the device id}`; larger is newer. A new stamp uses `max(clock, last ms)` and counts
up within a millisecond; receiving rows moves the clock past everything seen. The dates a person types (a payment's day, a
due date) are fields and never come from a device clock.

**The computer's clock wins.** A phone with a wrong clock must not decide which change is newer or what day it is, and a sync
is never refused for a gap between the two clocks.

- The reference time is the computer's wall clock; its offset is always 0. The `clock` of a hello is the sender's wall clock
  (with no offset). A gap above a minute is shown as a warning on both devices after the sync, never an error.
- At every sync, when the computer's hello arrives, the phone sets `offset_ms = computer's hello ms - its own wall clock ms` (also when
  small). It is stored in `sync_clock`, so it belongs to the device like the rest of that table: not in a backup, a restore or a sync.
- The phone goes by `wall clock + offset_ms` for everything that is a date or a stamp: the clock the stamp triggers read
  (`0016`) and `stamp::tick`, the `now` of a sync (the check on incoming stamps, a currency change), the time of the last
  sync, and the app's "today", current month and due dates, which the UI gets from the same command, together with the offset,
  for the times of reminders. Durations, timeouts, the lock timer, the pairing and sync windows are not dated, and use the system's
  clock; neither do `created_at` and `updated_at`, which only note when a row was written here and are never compared.
  A pairing follows the computer's clock the same way, unless the phone turns that computer down.
- **Pull-back.** Right after the hello and before the lists, in one transaction with the triggers standing aside, the phone
  rewrites every stamp of its own data (rows, deletion markers, the record of currency changes) later than the computer's time `H`
  to a stamp at `H` that keeps its counter and device part, and sets `last_ms` to `H`. This is the one deliberate exception to
  "the clock never goes backwards": without it a phone that was set days ahead would win every fight over every row it ever
  touched. The rest of the conversation runs as before, so both devices end equal.
- The computer still refuses incoming stamps more than a day ahead of its own clock (`ClockFarOff`, reason `clock_far_off`): the
  net under a broken or hostile peer. An honest phone never trips it.

## 11. Merge rules

The larger stamp wins the whole row; a deletion marker is a row. Duplicates are matched by meaning (the same
`client_uuid`, the same payment of a recurring item, the same budget key, the same category or friend name): the newer
or lower `sync_id` stays, the other becomes a marker or is merged with `merged_into` and its rows move. A recurring
item's next due date moves past a payment it already has, and on past the occurrences after it that are paid or skipped; a payment of a later
occurrence leaves it where it is. A bill's parts are replaced with their bill. Stamps these rules
make are derived from the stamps involved (`derive`, `moved`), never the clock, so both devices agree. Accounts are never merged by name.
Rows of an account deleted on the other device move to the main account and take the later of their stamp and the deletion's; a transfer
left with the main account on both sides becomes a marker. A transfer that is then between two accounts in the app's currency loses its second amount (`toAmountMinor`), on both devices, and a transaction keeps its native amount, which counts for nothing in an account in the app's currency: the amounts of such a transfer may still be in the foreign account's currency, and the person corrects them. `accounts-design.md`, sections 7 and 21.6. Only the desktop
changes the currency; the lower generation converts all its rows first, and an out-of-range result stops the sync.
Stashes are never merged by name. A stash of an account deleted on the other device moves to the main account; entries of a stash deleted on the other device are not taken; an entry whose transfer was deleted loses the link and takes the later stamp. `stash-design.md`, section 7. A marker for an entry that was deleted on its own before its stash goes when a newer copy of the entry meets the stash's marker, for the other device drops that copy with the stash and leaves no marker, and both must end with the same list.
Documents: `documents-design.md`, section 10.

## 12. Applying changes safely

Rows from the other device are untrusted. Only synced tables and known fields; the same checks as the screens and the
API; bound parameters only; a fixed order (settings, categories, friends, accounts, recurring, budgets, transactions,
transfers, stashes, stash entries, ledger, documents, links, markers); unknown references stop the sync; `foreign_key_check` before commit. The markers are applied in the order ledger entries, transactions, stash entries, transfers, budgets,
recurring items, links, documents, stashes, accounts, so that a row deleted in the same batch is gone before the deletion of its parent would give it a newer stamp. The rules
of the delta of a stash (what a local write may put in or take out) are checked on the device that writes, never by a sync: two devices may each stay within them and
together go beyond (a stash above its target or below 0, an account with less than nothing free), and nothing is refused or repaired (`stash-design.md`, section 7.6).
Nothing from a sync is logged.

## 13. The phone

- Passphrase vault (Argon2), no OS keychain; 5 wrong passphrases erase the data, keys and PS (warnings from the 3rd);
  pair again to get a full copy back. No recovery key, no remote wipe.
- A backup restore on either device gives a new device id and removes the pairings.
- Android (`scripts/android-patch.py`): `allowBackup="false"`, `dataExtractionRules` that leave everything out, `FLAG_SECURE`, and an R8 rule that keeps ML Kit's
  registrars (without it the release app crashes when the camera opens). iOS: data folder kept out of iCloud backups at every
  start; screenshots cannot be blocked; documents are previewed only.
- Desktop screens live in settings, phone: paired phones, add, sync, the QR with countdown, the field for the six digits, the summary.

## 14. Threats and what stops them

Eavesdropping, tampering, replay and reflection: sealed, numbered, direction-bound frames and a burned OTS. A fake
desktop or phone cannot make M2 or M1 without the code on the screen, and with a pairing code it still needs the digits
(section 7). Port scans get no answer, and floods close the listener. A lost phone has the vault, the erase, and removal
on the desktop. A bad row from a paired device: section 12. Not protected: malware on an
unlocked device, the metadata (that a sync happened, when, roughly how much), a wasted sync window.

## 15. Open points

Per-month hashes if data grows a lot (ten years, 60,000 transactions: a first copy is 28 MB in 1.6 s, an idle sync
1.5 KB). IPv6 (the QR allows it). An ephemeral key exchange (X25519, with a commitment to the desktop's random value) in
the pairing, so that a photo of its code gives nothing. Whether markers can ever be dropped. Android 17's local network
permission.

## 16. Tests

Fixed test vectors (from a second implementation checked against RFC 8439 and 5869, `scripts/sync-vectors.py` in git history; held in `sync/crypto.rs`,
`sync/qr.rs`); hostile and damaged handshakes and frames; two in-memory devices over a real socket with random edits
from fixed seeds (`MEOWNY_SYNC_SEEDS`), every merge rule, and syncs cut at every message; currency changes; tables that
must never be sent. Tried by hand on a real Android phone (2026-10-16 and 2026-10-23).
