//! New-mail notifications, the tray icon and closing to the tray
//! (docs/GPUI-MIGRATION.md phase 11; the Slint app's
//! `src/app/notifications.rs`). The plumbing stays in the library:
//! `komorebi::notify` decides what to say, `komorebi::win_shell` owns the
//! tray icon, its menu and the native Windows notification. Everything is
//! local: notifications come from what the sync workers stored; nothing is
//! sent anywhere and nothing is logged.
//!
//! The main window owns the [`Tray`] (`window.rs`): it puts the icon up
//! after the first frame (never in a snapshot or a test), feeds it the
//! unread count, asks it before closing, and acts on its [`TrayEvent`]s.
//! The settings it reads (`notify`, `notify_detail`, `notify_off`,
//! `close_to_tray`) are read again each time, so the Settings view only
//! writes them.

use gpui::{Context, EventEmitter, Window};
use komorebi::db::{Db, InboxNotifications};
use komorebi::notify::{Arrivals, Content, Notifier, Settings, Toast};
use komorebi_i18n::{tr, trn};
use std::rc::Rc;

/// What the tray asks of the main window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// The icon's left click, Open Komorebi, a second launch: the window
    /// comes back from the tray (or from behind other windows).
    Show,
    /// Check mail: a Refresh.
    CheckMail,
    /// A tray menu change can make the last notification test obsolete.
    PauseChanged,
    /// Quit: really exit (drafts and tabs saved, the icon removed).
    Quit,
    /// A notification was clicked: the window comes back with this message
    /// in a tab (when it is still cached).
    OpenMessage(i64),
    /// A second launch handed over a `mailto:` link: the window comes back
    /// with a prefilled composer (never sent).
    Mailto(komorebi::mail::render::links::Mailto),
}

/// Notification marks for the current cache.
#[derive(Default)]
pub struct Notes {
    notifier: Notifier,
    inboxes: InboxNotifications,
}

impl Notes {
    /// Remember where each inbox starts. Older mail never notifies.
    pub fn begin(&mut self, db: &Db) {
        *self = Self::default();
        let _ = self.inboxes.take_new(db);
    }

    /// The unread arrivals since the last successful check.
    pub fn take_new(&mut self, db: &Db) -> Vec<Arrivals> {
        self.inboxes.take_new(db).unwrap_or_default()
    }

    /// The toast for the mail stored since the last call, if the settings
    /// and the window allow one (`focused`: the window is in front).
    pub fn decide(&mut self, db: &Db, focused: bool) -> Option<Toast> {
        let events = self.take_new(db);
        if events.is_empty() {
            return None;
        }
        let s = db.settings().ok()?;
        let settings = Settings {
            paused: s.notify_paused || !s.notify,
            content: if s.notify_detail {
                Content::SenderSubject
            } else {
                Content::Generic
            },
            enabled_accounts: events
                .iter()
                .map(|e| e.target.account_id)
                .filter(|id| !s.notify_off.contains(id))
                .collect(),
        };
        self.notifier.decide(&events, &settings, focused)
    }
}

/// The words of the tray and its notifications (`ui/tr.slint`).
pub mod text {
    use super::*;

    pub fn open() -> String {
        tr!("tray menu" => "Open Komorebi")
    }

    pub fn check() -> String {
        tr!("tray menu" => "Check mail")
    }

    pub fn pause() -> String {
        tr!("tray menu" => "Pause notifications")
    }

    pub fn quit() -> String {
        tr!("tray menu" => "Quit")
    }

    pub fn tooltip(unread: usize) -> String {
        crate::text::tray_tooltip(unread)
    }

    pub fn new_mail() -> String {
        tr!("New mail")
    }

    pub fn new_mail_body() -> String {
        tr!("Open Komorebi to read it.")
    }

    pub fn burst(n: usize) -> String {
        trn!("{n} new message", "{n} new messages", n)
    }

    pub fn burst_body() -> String {
        tr!("Open Komorebi to read them.")
    }

    // An embedded NUL terminates the shell string. An empty body would
    // withdraw a notification instead of displaying it.
    fn header(value: &str, fallback: impl FnOnce() -> String) -> String {
        let clean = value.replace(char::is_control, " ");
        let text = clean.trim();
        if text.is_empty() {
            fallback()
        } else {
            text.to_owned()
        }
    }

    /// A toast's title and body.
    pub fn toast(toast: &Toast) -> (String, String) {
        match toast {
            Toast::Message {
                sender, subject, ..
            } => (
                header(sender, new_mail),
                header(subject, crate::views::mail::text::no_subject),
            ),
            Toast::NewMail { .. } => (new_mail(), new_mail_body()),
            Toast::Burst { count, .. } => (burst(*count), burst_body()),
        }
    }
}

/// A manual test checks Windows delivery without consuming mail or opening a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationCheck {
    Off,
    Paused,
    Unavailable,
    Accepted,
}

fn check_banner(db: &Db, send: impl FnOnce(&str, &str) -> bool) -> NotificationCheck {
    // The tray can change the pause switch while Settings is already open.
    let Ok(s) = db.settings() else {
        return NotificationCheck::Unavailable;
    };
    if !s.notify {
        return NotificationCheck::Off;
    }
    if s.notify_paused {
        return NotificationCheck::Paused;
    }
    if send(
        &tr!("Komorebi notification test"),
        &tr!("This is a test. No email was sent."),
    ) {
        NotificationCheck::Accepted
    } else {
        NotificationCheck::Unavailable
    }
}

/// The tray icon and the notification state.
pub struct Tray {
    db: Rc<Db>,
    notes: Notes,
    /// Set by Quit: the next close really exits.
    quitting: bool,
    #[cfg(windows)]
    shell: Option<komorebi::win_shell::Shell>,
    _events: Option<gpui::Task<()>>,
}

impl EventEmitter<TrayEvent> for Tray {}

impl Tray {
    /// The notification marks start at the cache's end; no icon yet.
    pub fn new(db: Rc<Db>) -> Self {
        let mut notes = Notes::default();
        notes.begin(&db);
        Self {
            db,
            notes,
            quitting: false,
            #[cfg(windows)]
            shell: None,
            _events: None,
        }
    }

    /// The icon goes up in the notification area (Windows may refuse: the
    /// app then runs without one, and closing the window quits).
    pub fn start(&mut self, unread: usize, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            use futures::StreamExt as _;
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            // The handler runs inside the tray window's procedure: the
            // event waits for the next pass of the UI loop.
            self.shell =
                komorebi::win_shell::Shell::new(labels(), &text::tooltip(unread), move |e| {
                    tx.unbounded_send(e).ok();
                });
            if let Some(shell) = &self.shell {
                let paused = self.db.settings().is_ok_and(|s| s.notify_paused);
                shell.set_paused(paused);
                shell.set_unread(unread > 0);
            }
            self._events = Some(cx.spawn(async move |this, cx| {
                while let Some(event) = rx.next().await {
                    if this.update(cx, |t, cx| t.on_shell(event, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        #[cfg(not(windows))]
        let _ = (unread, cx);
    }

    /// Whether the icon is up (closing to the tray needs it).
    pub fn has_icon(&self) -> bool {
        #[cfg(windows)]
        return self.shell.is_some();
        #[cfg(not(windows))]
        false
    }

    /// Closing the window keeps the app in the tray (the setting, an icon
    /// to come back from, and not after Quit).
    pub fn keeps_running(&self) -> bool {
        !self.quitting && self.has_icon() && self.db.settings().is_ok_and(|s| s.close_to_tray)
    }

    /// Quit was chosen: the icon goes, the next close exits.
    pub fn quit(&mut self) {
        self.quitting = true;
        #[cfg(windows)]
        {
            self.shell = None;
        }
    }

    /// The unread count changed: the tooltip and the icon's dot follow, and
    /// the inbox mail stored since the last check notifies.
    pub fn set_unread(&mut self, unread: usize, focused: bool) {
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            shell.set_tooltip(&text::tooltip(unread));
            shell.set_unread(unread > 0);
        }
        self.notify_new_mail(focused);
    }

    /// Check by inbox UID so a read in the same refresh cannot hide an arrival.
    /// Returns the toast decided, if any.
    pub fn check_new(&mut self, focused: bool) -> Option<Toast> {
        self.notify_new_mail(focused)
    }

    /// The menu and the tooltip in the language shown.
    pub fn relabel(&self, unread: usize) {
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            shell.set_labels(labels());
            shell.set_tooltip(&text::tooltip(unread));
        }
        #[cfg(not(windows))]
        let _ = unread;
    }

    pub(crate) fn forget_account(&mut self, account: i64) {
        self.notes.notifier.forget_account(account);
        self.notes.inboxes.forget_account(account);
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            shell.forget_account(account);
        }
    }

    pub(crate) fn test_notification(&self) -> NotificationCheck {
        let result = check_banner(&self.db, |title, body| {
            #[cfg(windows)]
            if let Some(shell) = &self.shell {
                return shell.show_toast(title, body, None);
            }
            #[cfg(not(windows))]
            let _ = (title, body);
            false
        });
        if result == NotificationCheck::Paused && !self.has_icon() {
            // Don't direct the user to a missing tray menu.
            NotificationCheck::Unavailable
        } else {
            result
        }
    }

    fn notify_new_mail(&mut self, focused: bool) -> Option<Toast> {
        let toast = self.notes.decide(&self.db, focused)?;
        #[cfg(windows)]
        if let Some(shell) = &self.shell {
            let target = match &toast {
                Toast::Message { target, .. }
                | Toast::NewMail { target }
                | Toast::Burst { target, .. } => *target,
            };
            let (title, body) = text::toast(&toast);
            shell.show_toast(&title, &body, Some(target));
        }
        Some(toast)
    }

    #[cfg(windows)]
    fn on_shell(&mut self, event: komorebi::win_shell::ShellEvent, cx: &mut Context<Self>) {
        use komorebi::win_shell::ShellEvent;
        match event {
            ShellEvent::Open | ShellEvent::ActivateRequested => cx.emit(TrayEvent::Show),
            ShellEvent::Mailto(m) => cx.emit(TrayEvent::Mailto(m)),
            ShellEvent::CheckMail => cx.emit(TrayEvent::CheckMail),
            ShellEvent::TogglePause => {
                let paused = !self.db.settings().is_ok_and(|s| s.notify_paused);
                match self
                    .db
                    .set_setting("notify_paused", if paused { "1" } else { "0" })
                {
                    Ok(()) => {
                        if let Some(shell) = &self.shell {
                            shell.set_paused(paused);
                        }
                        cx.emit(TrayEvent::PauseChanged);
                    }
                    Err(e) => eprintln!("komorebi-gpui: saving notify_paused: {e:#}"),
                }
            }
            ShellEvent::Quit => cx.emit(TrayEvent::Quit),
            ShellEvent::ToastClicked(target) => {
                if self.db.notification_target_matches(target).unwrap_or(false) {
                    cx.emit(TrayEvent::OpenMessage(target.message_id));
                } else {
                    cx.emit(TrayEvent::Show);
                }
            }
        }
    }
}

#[cfg(windows)]
fn labels() -> komorebi::win_shell::TrayLabels {
    komorebi::win_shell::TrayLabels {
        open: text::open(),
        check_mail: text::check(),
        pause_notifications: text::pause(),
        quit: text::quit(),
    }
}

/// Both new-mail checks consume arrivals. A hidden or minimized window can
/// still report active while the activation change is queued.
pub fn focused_for_mail(window: &Window) -> bool {
    #[cfg(windows)]
    if let Some(hwnd) = crate::snapshot::window_handle(window) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, IsIconic, IsWindowVisible,
        };
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: GPUI owns this live top-level HWND. Both activation and
        // visibility callbacks can still be queued immediately after SW_HIDE.
        return unsafe {
            GetForegroundWindow() == hwnd
                && IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
        };
    }
    window.is_visible() && window.is_window_active()
}

/// Whether the unread count going from `before` to `now` flashes the
/// taskbar button: the setting is on, the window is in the background and
/// the count rose (the Slint app's `show_unread`).
pub fn should_flash(setting: bool, active: bool, before: i64, now: i64) -> bool {
    setting && !active && now > before
}

/// Flash the taskbar button until the window comes to the front.
pub fn flash_taskbar(window: &Window) {
    #[cfg(windows)]
    if let Some(hwnd) = crate::snapshot::window_handle(window) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
        };
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: HWND(hwnd as *mut core::ffi::c_void),
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: a sized struct naming GPUI's live top-level window.
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Hide the window to the tray, or show it again in front.
pub fn set_shown(window: &Window, shown: bool) {
    #[cfg(windows)]
    if let Some(hwnd) = crate::snapshot::window_handle(window) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow};
        let how = if shown { SW_SHOW } else { SW_HIDE };
        // SAFETY: the handle is GPUI's live top-level window.
        unsafe {
            let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), how);
        }
    }
    if shown {
        window.activate_window();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use komorebi::db::{Fp, NewAccount, NewHeader};
    use komorebi::i18n::Lang;
    use komorebi::providers::{Security, Server};
    use komorebi::role::Role;
    use komorebi_i18n::with_lang;

    fn account(db: &Db) -> (i64, i64) {
        named_account(db, "me@example.invalid")
    }

    fn named_account(db: &Db, email: &str) -> (i64, i64) {
        let server = |host: &str| Server {
            host: host.into(),
            port: 993,
            security: Security::Tls,
        };
        let id = db
            .add_account(&NewAccount {
                email: email.into(),
                name: String::new(),
                imap: server("imap.example.invalid"),
                smtp: server("smtp.example.invalid"),
                save_sent: true,
                imap_user: String::new(),
                smtp_user: String::new(),
                smtp_no_auth: false,
            })
            .unwrap();
        let inbox = db
            .upsert_folder(id, "INBOX", "Inbox", 0, Role::Inbox)
            .unwrap();
        (id, inbox)
    }

    fn mail(db: &mut Db, account: i64, folder: i64, uid: u32) {
        db.insert_headers(
            account,
            folder,
            &[NewHeader {
                uid,
                msgid: format!("<{uid}@example.invalid>"),
                subject: format!("Subject {uid}"),
                from_addr: "ana@example.invalid".into(),
                date: 1_700_000_000 + i64::from(uid),
                ..NewHeader::default()
            }],
        )
        .unwrap();
    }

    /// Port of `a_new_accounts_first_sync_is_silent_and_later_mail_notifies`
    /// (`src/app/notifications.rs`).
    #[test]
    fn a_new_accounts_first_sync_is_silent_and_later_mail_notifies() {
        let cache = crate::test_support::TempCache::new("notes-first");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        assert!(db.inbox_awaits_first_sync().unwrap());
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, acc, inbox, 1);
        mail(&mut db, acc, inbox, 2);
        assert!(notes.take_new(&db).is_empty());
        mail(&mut db, acc, inbox, 3);
        assert!(notes.take_new(&db).is_empty());
        mail(&mut db, acc, inbox, 4);
        db.finish_folder(
            inbox,
            Fp {
                uidnext: 5,
                messages: 4,
                hms: 1,
            },
        )
        .unwrap();
        assert!(!db.inbox_awaits_first_sync().unwrap());
        assert!(notes.take_new(&db).is_empty());
        mail(&mut db, acc, inbox, 5);
        let found = notes.take_new(&db);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target.account_id, acc);
        assert_eq!(found[0].sender, "ana@example.invalid");
        assert_eq!(found[0].subject, "Subject 5");
        assert!(notes.take_new(&db).is_empty());
    }

    #[test]
    fn a_manual_notification_respects_pause_and_never_consumes_mail() {
        let cache = crate::test_support::TempCache::new("notes-manual");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        db.set_rule_mark(inbox, 0, 1).unwrap();
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, acc, inbox, 1);
        db.set_rule_mark(inbox, 0, 2).unwrap();
        db.set_setting("notify", "0").unwrap();
        assert_eq!(
            check_banner(&db, |_, _| unreachable!()),
            NotificationCheck::Off
        );
        db.set_setting("notify", "1").unwrap();
        db.set_setting("notify_paused", "1").unwrap();
        assert_eq!(
            check_banner(&db, |_, _| unreachable!()),
            NotificationCheck::Paused
        );
        db.set_setting("notify_paused", "0").unwrap();
        assert_eq!(
            check_banner(&db, |_, _| false),
            NotificationCheck::Unavailable
        );
        for lang in [Lang::En, Lang::PtPt] {
            with_lang(lang, || {
                let result = check_banner(&db, |title, body| {
                    assert!(title.contains("Komorebi"));
                    assert!(!body.contains("Subject 1"));
                    assert!(!body.contains("ana@example.invalid"));
                    assert!(!body.is_empty());
                    true
                });
                assert_eq!(result, NotificationCheck::Accepted);
            });
        }
        assert!(
            matches!(notes.decide(&db, false), Some(Toast::Message { target, .. }) if target.uid == 1)
        );
        assert!(notes.decide(&db, false).is_none());
    }

    #[test]
    fn empty_or_malformed_headers_still_make_a_localized_banner() {
        let target = komorebi::notify::Target {
            account_id: 1,
            message_id: 2,
            folder_id: 3,
            uidvalidity: 7,
            uid: 4,
        };
        for lang in [Lang::En, Lang::PtPt] {
            with_lang(lang, || {
                let toast = Toast::Message {
                    sender: "\0 \r".into(),
                    subject: "\0\n".into(),
                    target,
                };
                assert_eq!(
                    text::toast(&toast),
                    (text::new_mail(), crate::views::mail::text::no_subject())
                );
            });
        }
    }

    #[test]
    fn a_waiting_inbox_cannot_mute_a_synced_one_after_restart() {
        let cache = crate::test_support::TempCache::new("notes-waiting");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        let (waiting, other) = named_account(&db, "waiting@example.invalid");
        db.set_uidvalidity(inbox, 7).unwrap();
        db.set_rule_mark(inbox, 7, 2).unwrap();
        mail(&mut db, acc, inbox, 1);
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, waiting, other, 50);
        mail(&mut db, acc, inbox, 2);
        // A whole sync may have finished by the time the UI handles the event.
        db.set_rule_mark(inbox, 7, 3).unwrap();
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Message { target, subject, .. })
                if target.account_id == acc && subject == "Subject 2"
        ));
        assert!(notes.decide(&db, false).is_none());
    }

    #[test]
    fn a_large_burst_counts_every_arrival_without_muting_another_inbox() {
        let cache = crate::test_support::TempCache::new("notes-burst");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        let (other, second) = named_account(&db, "other@example.invalid");
        for folder in [inbox, second] {
            db.set_rule_mark(folder, 0, 1).unwrap();
        }
        let mut notes = Notes::default();
        notes.begin(&db);
        let batch = |start| {
            (start..start + 201)
                .rev()
                .map(|uid| NewHeader {
                    uid,
                    ..NewHeader::default()
                })
                .collect::<Vec<_>>()
        };
        db.insert_headers(acc, inbox, &batch(1)).unwrap();
        db.set_rule_mark(inbox, 0, 202).unwrap();
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Burst { count: 201, target }) if target.uid == 201
        ));
        assert!(notes.decide(&db, false).is_none());

        db.set_setting("notify_off", &acc.to_string()).unwrap();
        db.insert_headers(acc, inbox, &batch(202)).unwrap();
        db.set_rule_mark(inbox, 0, 403).unwrap();
        mail(&mut db, other, second, 1);
        db.set_rule_mark(second, 0, 2).unwrap();
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Message { target, .. }) if target.account_id == other
        ));
        db.delete_setting("notify_off").unwrap();
        assert!(notes.decide(&db, false).is_none());
    }

    #[test]
    fn newest_first_backfill_and_uidvalidity_resets_stay_silent() {
        let cache = crate::test_support::TempCache::new("notes-reset");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        let mut notes = Notes::default();
        notes.begin(&db);
        for validity in [7, 8] {
            db.set_uidvalidity(inbox, validity).unwrap();
            assert!(notes.decide(&db, false).is_none());
            db.set_rule_mark(inbox, validity, 10).unwrap();
            assert!(notes.decide(&db, false).is_none());
            mail(&mut db, acc, inbox, 9);
            mail(&mut db, acc, inbox, 1);
            assert!(notes.decide(&db, false).is_none());
            // A read header arrives before an older unread header in the same pass.
            db.insert_headers(
                acc,
                inbox,
                &[NewHeader {
                    uid: 11,
                    seen: true,
                    ..NewHeader::default()
                }],
            )
            .unwrap();
            assert!(notes.decide(&db, false).is_none());
            mail(&mut db, acc, inbox, 10);
            db.set_rule_mark(inbox, validity, 12).unwrap();
            assert!(matches!(
                notes.decide(&db, false),
                Some(Toast::Message { target, .. }) if target.uid == 10 && target.uidvalidity == validity
            ));
        }
    }

    #[test]
    fn replacing_an_account_rearms_an_inbox_with_identical_ids() {
        let cache = crate::test_support::TempCache::new("notes-account-reuse");
        let mut db = cache.open();
        let mut tray = Tray::new(Rc::new(cache.open()));
        let mut old = None;
        for email in ["before@example.invalid", "after@example.invalid"] {
            let (acc, inbox) = named_account(&db, email);
            db.set_uidvalidity(inbox, 7).unwrap();
            db.set_rule_mark(inbox, 7, 1).unwrap();
            assert!(tray.check_new(false).is_none());
            mail(&mut db, acc, inbox, 1);
            db.set_rule_mark(inbox, 7, 2).unwrap();
            let Some(Toast::Message { target, .. }) = tray.check_new(false) else {
                panic!("expected one notification per account");
            };
            if let Some(previous) = old {
                assert_eq!(previous, target);
            }
            assert!(tray.check_new(false).is_none());
            old = Some(target);
            db.remove_account(acc).unwrap();
            tray.forget_account(acc);
        }
    }

    #[test]
    fn replacing_the_highest_cache_row_still_notifies_once() {
        let cache = crate::test_support::TempCache::new("notes-reuse");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        db.finish_folder(
            inbox,
            Fp {
                uidnext: 1,
                messages: 0,
                hms: 1,
            },
        )
        .unwrap();
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, acc, inbox, 1);
        let Some(Toast::Message { target, .. }) = notes.decide(&db, false) else {
            panic!("expected the first message");
        };
        assert!(db.notification_target_matches(target).unwrap());
        db.delete_uids(inbox, &[1]).unwrap();
        mail(&mut db, acc, inbox, 2);
        assert_eq!(db.max_message_id().unwrap(), target.message_id);
        assert!(!db.notification_target_matches(target).unwrap());
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Message { subject, .. }) if subject == "Subject 2"
        ));
        assert!(notes.decide(&db, false).is_none());
    }

    #[gpui_kit::test]
    fn hidden_window_with_stale_activation_allows_a_single_notification(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::test_support as t;
        t::init_app(cx);
        let (window, _) = t::open_main(cx, t::plain_init());
        t::in_window(cx, window, |win, _| win.activate_window());
        cx.run_until_parked();
        let cache = t::TempCache::new("notes-hidden");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        db.set_rule_mark(inbox, 0, 1).unwrap();
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, acc, inbox, 1);
        db.set_rule_mark(inbox, 0, 2).unwrap();
        t::in_window(cx, window, |win, _| {
            assert!(focused_for_mail(win));
            assert!(notes.decide(&db, focused_for_mail(win)).is_none());
        });
        cx.simulate_window_visibility_change(window, gpui::WindowVisibility::Hidden);
        mail(&mut db, acc, inbox, 2);
        db.set_rule_mark(inbox, 0, 3).unwrap();
        t::in_window(cx, window, |win, _| {
            assert!(win.is_window_active());
            assert!(matches!(
                notes.decide(&db, focused_for_mail(win)),
                Some(Toast::Message { target, .. }) if target.uid == 2
            ));
            assert!(notes.decide(&db, focused_for_mail(win)).is_none());
        });
    }

    /// The taskbar flashes for a rise while the window is behind, with the
    /// setting on.
    #[test]
    fn the_taskbar_flashes_for_a_rise_in_the_background() {
        assert!(should_flash(true, false, 2, 3));
        assert!(!should_flash(false, false, 2, 3), "the setting is off");
        assert!(!should_flash(true, true, 2, 3), "the window is in front");
        assert!(!should_flash(true, false, 3, 3), "no rise");
        assert!(!should_flash(true, false, 4, 3), "a fall");
    }

    /// A message read and one arriving in the same pass leave the unread
    /// total as it was, and the new one still notifies (found by id).
    #[test]
    fn a_read_and_a_new_message_in_one_pass_still_notify() {
        let cache = crate::test_support::TempCache::new("tray-same-total");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        db.finish_folder(
            inbox,
            Fp {
                uidnext: 1,
                messages: 0,
                hms: 1,
            },
        )
        .unwrap();
        db.set_setting("notify", "1").unwrap();
        mail(&mut db, acc, inbox, 1);
        let mut tray = Tray::new(Rc::new(db));
        let mut db = cache.open();
        // One read, one new: the total stays at one.
        let first = db.message_ids(&[inbox], "").unwrap();
        db.set_seen_many(&first, true).unwrap();
        mail(&mut db, acc, inbox, 2);
        assert!(tray.check_new(false).is_some(), "the new one notifies");
        assert!(tray.check_new(false).is_none(), "once");
    }

    /// Port of `a_synced_inbox_never_settles_and_read_mail_does_not_notify`.
    #[test]
    fn a_synced_inbox_never_settles_and_read_mail_does_not_notify() {
        let cache = crate::test_support::TempCache::new("notes-synced");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        mail(&mut db, acc, inbox, 1);
        db.finish_folder(
            inbox,
            Fp {
                uidnext: 2,
                messages: 1,
                hms: 1,
            },
        )
        .unwrap();
        let mut notes = Notes::default();
        notes.begin(&db);
        assert!(!db.inbox_awaits_first_sync().unwrap());
        assert!(notes.take_new(&db).is_empty());
        db.insert_headers(
            acc,
            inbox,
            &[NewHeader {
                uid: 2,
                msgid: "<2@example.invalid>".into(),
                seen: true,
                ..NewHeader::default()
            }],
        )
        .unwrap();
        assert!(notes.take_new(&db).is_empty());
        mail(&mut db, acc, inbox, 3);
        assert_eq!(notes.take_new(&db).len(), 1);
    }

    /// The toast follows the settings: off, paused, the window in front, an
    /// account turned off say nothing; sender and subject only with
    /// `notify_detail`.
    #[test]
    fn the_toast_follows_the_settings() {
        let cache = crate::test_support::TempCache::new("notes-settings");
        let mut db = cache.open();
        let (acc, inbox) = account(&db);
        db.finish_folder(
            inbox,
            Fp {
                uidnext: 1,
                messages: 0,
                hms: 1,
            },
        )
        .unwrap();
        db.set_setting("notify", "1").unwrap();
        db.set_setting("notify_detail", "1").unwrap();
        let mut notes = Notes::default();
        notes.begin(&db);
        mail(&mut db, acc, inbox, 1);
        assert!(notes.decide(&db, true).is_none(), "the window is in front");
        mail(&mut db, acc, inbox, 2);
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Message { ref subject, .. }) if subject == "Subject 2"
        ));
        db.set_setting("notify_detail", "0").unwrap();
        mail(&mut db, acc, inbox, 3);
        mail(&mut db, acc, inbox, 4);
        assert!(matches!(
            notes.decide(&db, false),
            Some(Toast::Burst { count: 2, .. })
        ));
        db.set_setting("notify_off", &acc.to_string()).unwrap();
        mail(&mut db, acc, inbox, 5);
        assert!(notes.decide(&db, false).is_none(), "the account is off");
        with_lang(Lang::En, || {
            let (title, body) = text::toast(&Toast::Burst {
                count: 3,
                target: komorebi::notify::Target {
                    account_id: acc,
                    message_id: 1,
                    folder_id: inbox,
                    uidvalidity: 0,
                    uid: 1,
                },
            });
            assert_eq!(
                (title.as_str(), body.as_str()),
                ("3 new messages", "Open Komorebi to read them.")
            );
        });
        with_lang(Lang::PtPt, || {
            assert_ne!(text::check(), "Check mail");
            assert_ne!(text::new_mail_body(), "Open Komorebi to read it.");
        });
    }
}
