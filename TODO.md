# Roadmap and known gaps

Scope and non-goals are in [`docs/SCOPE.md`](docs/SCOPE.md). The history of
what shipped is in [`CHANGELOG.md`](CHANGELOG.md). This file lists what is
open, what is deferred on purpose, what to check by hand before a release,
and the gaps we know about.

## Product budgets

GPUI app targets (see `docs/PERF.md` section 0 for the measurement method):

- Launch to window under 200 ms; cached message list under 600 ms.
- CI checks that `komorebi.exe` is at most 21,500,000 bytes with
  `cargo xtask size`. The [1.1.2 portable build](https://github.com/RusticStack/komorebi/releases/tag/v1.1.2)
  contains a 19,616,256-byte executable.
- Memory: no promise. The GPUI app holds more memory at idle than the 0.7
  Slint app (about 9 to 11 MB private there); that is accepted for 1.0 and
  optimizing it is 1.1 work.

## Open

### Date and time libraries

- [ ] Replace Chrono for mail dates and calendar calculations. Cover time
      zones, daylight saving transitions and recurring appointments. Check
      `cargo tree --workspace -i chrono` when upgrading IMAP and GPUI. Both
      also depend on Chrono. Remove the maintenance notice exception in
      `deny.toml` when [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)
      no longer applies.

### Self-update from GitHub releases

- [ ] Installer, on a real desktop (nothing here was installed): update
      from the previous release with the app running in the tray (window
      hidden, close to tray on), with the window open, and with a second
      cache open. Check that the Restart Manager's close request
      (`WM_QUERYENDSESSION` then `WM_ENDSESSION`, which the app now
      answers by quitting) really reaches the hidden tray window, that the
      silent update starts Komorebi again (the `[Run]` entry for
      `/RESTARTAPPLICATIONS`; an app older than this change passes that
      switch too), that it is not elevated after an all-users install,
      and that the "close it first" text appears for a manual install.

### Installer and release

- [ ] `mailto:` links on a real desktop: make Komorebi the default mail
      app in Settings, click a mail link in a browser with the app closed,
      open in the tray, and open in the window. Known limits: a second
      launch hands the URL to the running copy through its tray window,
      so with no tray icon (or while the first copy is still starting) it
      only comes forward and the link is dropped; with no account the
      composer says to add one.
- [ ] Code signing: choose a provider and certificate, then add the
      `SIGN_CERT_PFX` and `SIGN_CERT_PASSWORD` secrets (or replace
      `scripts/sign.ps1` with the provider's step). Until then the binary
      and installer are unsigned and Windows SmartScreen will warn.
- [ ] Run the release workflow once by hand (`workflow_dispatch`, the dry
      run) and check the setup, the zip and `SHA256SUMS` it keeps.
- [ ] On a clean machine: install, first run, add an account, "Remove all
      data", uninstall (both answers to the cache prompt).
- [ ] Smoke-test the static-CRT release build (TLS sign-in and Credential
      Manager) on a real account before a release.
- [ ] A cold-start measurement on a clean machine
      (`KOMOREBI_TIMING=1` prints "first frame drawn").

### Providers and servers

- [ ] Validate against more real providers (Purelymail, a self-hosted
      Dovecot, Stalwart, Cyrus, Proton Bridge). Manual accounts,
      certificate pinning, "Find settings" and the capability fallbacks are
      tested only on the local fakes (`src/mail/fake.rs`).
- [ ] Check which `authserv-id` each provider writes in
      `Authentication-Results` (the sender notice trusts the topmost header
      whose id has the IMAP host's registrable domain; tested for host
      name, domain, foreign, missing and spoofed headers), and that the
      server strips such headers arriving from outside. Unverified for every
      provider: a provider whose id is in another domain shows no DMARC
      notice.
- [ ] Confirm whether Purelymail saves sent mail server-side; if so, set
      `save_sent: false` on its preset in `src/providers.rs`.
- [ ] Verify the IDLE silent-server detection and the server draft Edit
      (`IdleHealth`, `adopt_server_draft`) on real Postale.io and Purelymail
      accounts; both are tested on the local fakes only.

### Reader and composer

- [x] Dark logos on a clear ground get a light plate in dimmed mail.
      Left: the plate follows the whole message being dimmed, not the
      colour right behind the image, so a dark logo on a mid-tone brand
      header gets one too.
- [x] Copying formatted text out of the composer. Left: a selection with a
      signature or a stored quote inside it (not at its ends) copies plain
      text only.
- [x] Arrow keys inside the colour flyout.
- [x] A caret blink in the composer.
- [x] Narrator on a message over 16 KB: told its length and that it reads
      the part around the cursor (Slint gives the proxy one value; a whole
      long message there would lay out on every key).
- [x] Recipient chips wrap onto more lines as the field fills (the GPUI
      `ChipField`; test `recipient_chips_wrap_onto_more_lines`).

### Windows 11 look

- [ ] Check the optional Mica and Acrylic backgrounds and their solid
      fallback on supported and unsupported Windows builds.
- [ ] Check by hand on Windows that the tray menu and the system menu turn
      dark with the app (uxtheme ordinals 135/136; snapshots draw no native
      menu) and that moving the Text size slider resizes the text at once.

### Tabs and windows

- [ ] Below 720 px (one pane) the reading pane's "open in its own window"
      placeholder for a popped-out draft is not shown (the list shows);
      it needs a Back to list there first.
- [ ] F6 in Settings opened from a message tab still aims at the folder
      pane (the pane itself stays; the mail view's `pane_stops` decides).

### Encrypted cache

The engine is in `src/cachecrypt.rs` (design, threat model and numbers in
`docs/PERF.md` section 10): a SQLite VFS shim sealing every cache and WAL
page with AES-256-GCM through Windows CNG, a per-cache random key under
DPAPI in `cache.sqlite3.key`, crash-safe migration both ways, and
`Db::open`/`open_worker` route an encrypted file through it. Settings >
Privacy turns it on (opt-in; the choice waits in `cache.sqlite3.encrypt`
and `Db::open_ui` converts before any worker opens the cache), a locked
cache shows its own dialog (Start a fresh cache or Quit), and an all-zero
page inside the file is refused as tampering. In-memory caches (tests) stay
plain on purpose. Left:

- [ ] Convert in the background with a progress bar instead of at the next
      start (the start now waits for the conversion, unmeasured on a large
      cache, with no progress shown).
- [ ] `cache.drafts` (attachment copies) and `cache.open` (opened
      attachments) are plain files outside SQLite: encrypt them with the
      same key (the setting says they are not covered).
- [ ] Key in Credential Manager instead of a file beside the cache
      (survives a copied cache folder less easily); DPAPI file chosen now
      because Remove all data and set-aside already handle files.
- [ ] Cancelling the Encrypt question leaves the switch drawn On (its
      `ToggleSwitch` sets its own `checked`, breaking `SettingsCard`'s
      binding) until the Privacy page is opened again; nothing is recorded.
- [ ] Start a fresh cache leaves the old accounts' passwords in Credential
      Manager (as a damaged cache does) until an account takes their place.

### Calendar

The GPUI app has no calendar views, event editor, CalDAV sync or reminders.
Keep the calendar library (`src/cal/`, `src/dav/caldav`, the calendar
tables in the cache, `invite::record` and their tests) compiling and tested.

## Deferred on purpose

- Code-signed release builds (waiting for a certificate).
- CA pinning: the review offers the issuing CA from the chain Windows built
  (SChannel directly), but a fake server cannot present a private CA (SChannel
  as a server sends only chains to a root it trusts), so the offered path is
  tested through `issuer_of` and the `account-cert-ca` snapshot, not end to
  end; an intermediate CA pin is untested. Check both on a real self-hosted
  server.
- Anything on the non-goals list in `docs/SCOPE.md` (the calendar included).

## Contacts and DAV (wf5/c)

- Size: the release exe at 6b52621 is 20,558,336 bytes, 878,080 over
  0.5.0 (19,680,256) and 58,336 over the 20,500,000 ceiling, above the
  spec's 230 to 420 KB estimate. Before merging: `cargo bloat --release
  --crates` and trim (the Slint contacts page and its repeaters are the
  likely bulk), or revisit the ceiling with the rules and calendar work.

- Done: local store with groups (schema v15, `src/db/contacts.rs`), vCard
  2.1/3.0/4.0 (`src/mail/vcard.rs`), suggestions contacts first, the
  Contacts view (`ui/contacts.slint`, `src/app/contacts.rs`), CardDAV read
  only and read and write with merges and conflicts
  (`src/dav/carddav.rs`), the sync pane (`src/app/contacts_sync.rs`), the
  fake DAV server (`src/dav/fake.rs`).
- Shared DAV layer for CalDAV, `src/dav/`: `Client::new(base, user,
  password, pin, allow_private)` / `Client::anonymous`; `propfind`,
  `report`, `get`, `put(url, body, type, Precondition::New|Match)`,
  `delete(url, if_match)`; `xml::multistatus` (namespace aware, no DTD,
  nodes, depth and response caps) and the `PROPFIND_*` bodies,
  `xml::sync_collection`, `xml::multiget(card, hrefs)`;
  `discover::well_known(Service, domain)`, `discover::home`,
  `discover::collections`; `sync::changes` (sync-collection with 507 and
  `valid-sync-token`, else ctag then Depth 1 ETags) and `sync::multiget`.
  `dav_accounts` (with `allow_private`) and `account:{id}:dav` are shared.
- Left: "Review certificate" for the DAV host (the pin column and
  `Client` support exist; no button yet), the Contacts view as a `View`
  with a `last_view` token (it is a page over the Mail tab today), the
  release-build timing of 10k contacts and the suggestion bench in
  `examples/`, seeded contacts in `examples/seed.rs`, an Inbox selection
  that stays highlighted under Contacts, a 600 px one-pane snapshot,
  per-account interval setting in the UI (30 minutes, stored), the
  "Allow a server on my local network" toggle (`dav_accounts.allow_private`,
  shared with CalDAV; until then a CardDAV server on a private address is
  refused), and checks against a real Radicale or Stalwart server.

## Rules (wf5/r)

- Server-side rules (Sieve/ManageSieve) stay out of scope (`docs/SCOPE.md`).
- Rules, still to do: Run now on a folder (with Undo and a live preview
  count), Move back to Inbox and Show message from the activity, Create
  rule from a message, a List-Id condition, and a More menu on each rule
  card instead of the order and delete buttons.

## Manual test checklist

Snapshots cannot capture native menus, window chrome or real servers, so
check these by hand before a release. Use throwaway or self-addressed mail
only.

1. Lists and menus
   - Mouse-wheel scrolling of the folder pane and of the message list with
     many rows.
   - The row menu opens at the pointer on a right-click (also on a row
     scrolled down the list, and at 900 px wide); the More menu opens under
     its button; Move to lists the folders; the labels follow the selection
     (Mark as read or unread, Not junk in Junk).
   - The overlay pane's smoke takes clicks (closes the pane).
2. Composer
   - Drag files from Explorer onto the composer (accent border while
     hovering, all files attached, ignored with the composer closed); copy
     files in Explorer and Ctrl+V in the composer.
   - Composer windows (Ctrl+O on the composer or a Drafts row): files
     dragged onto one attach to its draft (accent border while hovering);
     Bring to front in the main window's pane brings it forward; quit from
     the tray with one open and check the draft is in Drafts.
   - Open on a PDF (Protected View or the downloaded-file warning) and on an
     `.exe` (refused).
   - Server draft copies: write a draft to yourself, wait 30 s, edit it,
     close the composer; the Drafts folder must hold exactly one copy,
     flagged as a draft, with the last text. Send it and check the copy is
     gone and Sent has the message. Note whether the server has UIDPLUS.
3. Saving and forwarding
   - Save as .eml from the More menu and with Ctrl+S (the dialog offers
     `<subject> (<date>).eml` in Downloads; the file opens in another mail
     app), also on a message not yet downloaded; Forward as attachment to
     yourself.
4. Windows integration
   - With "Flash the taskbar button" on and the window in the background,
     new mail flashes the button until the window comes to the front.
   - With the theme on System, switching Windows between light and dark
     follows at once.
   - Ctrl+, opens Settings on a non-US keyboard layout.
   - After a real sleep of a few minutes the next check finds new mail
     within seconds; unplugging the network shows "Can't reach the server"
     once, and a flag change made meanwhile reaches the server later.
   - Narrator reads the folder pane, the list, the reader and the composer.
5. Notifications and tray
   - In an isolated Windows session with synthetic mail, check one banner
     and one permitted sound with the window behind another window,
     minimized, closed to the tray and started hidden. Click to restore
     the window and open the correct message. Repeat after Explorer restarts.
   - Check the global and per-account switches, Pause notifications, a
     focused window and Windows Do not disturb. Suppressed mail stays quiet
     when these settings change.
   - Tray icon: left click opens; the menu has Open, Check mail and Pause.
   - Close with "Keep running in the notification area" on: the window
     hides and the app keeps checking.
   - "Start with Windows" on: sign out and in; Komorebi starts hidden in
     the tray.
6. Languages and sizes
   - Run once with `KOMOREBI_LANG=pt-PT`; check 1280x800 and 900x700 and
     that nothing clips.

## Known gaps

- Not yet validated against real Purelymail or Postale.io accounts beyond
  the maintainer's own testing, nor against real self-hosted servers; see
  "Providers and servers".
- The mail cache is plaintext unless encryption is enabled. Attachment
  copies and the background image stay outside the encrypted database.
- The installer awaits an Authenticode certificate. Updates are verified
  with an Ed25519 signature.
- Dovecot-style servers that keep a selected folder do not report later
  deliveries on that session. Komorebi handles it by re-selecting before an
  action on a UID at or above the folder's UIDNEXT, and by running its
  LIST-STATUS, STATUS and keepalive NOOP with no folder selected.
- The `imap` crate's parsers reject some legal unsolicited responses while
  a folder is selected, so the sync worker leaves its folder whenever it
  goes idle.
