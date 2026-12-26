//! Desktop notifications through the terminal: a notice from the daemon
//! is toasted on screen and, while the terminal doesn't have focus, posted
//! by the terminal with an OSC sequence. There is no single standard, so
//! the sequence is picked by what the terminal is:
//!
//! - OSC 99 (kitty's protocol, which foot also speaks): a title and a
//!   body, and kitty itself holds it back while the window has focus;
//! - OSC 777 `notify` (rxvt-unicode's, taken up by Rex, Ghostty, WezTerm,
//!   foot and VTE terminals such as GNOME Terminal): a title and a body;
//! - OSC 9 (iTerm2's, which Ghostty, WezTerm, kitty and others read too):
//!   one line of text. Terminals that don't know it drop it, so it is the
//!   guess for a terminal not recognized.
//!
//! The terminal is told by the variables it sets, and else by the name it
//! gives when asked (XTVERSION, see [`crate::caps`]), which also works
//! over SSH.
//!
//! A terminal that speaks the Program Status Protocol (OSC 7501), such as
//! Rex, is told what holds slopmax up for as long as it does (see
//! [`crate::status`]). There the notices that a status record stands for
//! are left to it, which notifies by itself, rather than said twice, and
//! a provider serving again is a `done` record, which the terminal shows
//! until it is seen.
//!
//! Under tmux the sequence is passed through to the terminal outside,
//! which takes `set -g allow-passthrough on`. `SLOPMAX_TUI_NOTIFY` picks
//! the protocol (`osc9`, `osc777`, `osc99`, `bell`) or turns them `off`.

use std::collections::BTreeMap;

use slopmax_client::api::report::Notice;
use slopmax_client::api::{NoticeKind, Provider};

use crate::caps::Caps;
use crate::status::{self, Record};

/// The variable that picks the protocol, or turns notifications off.
pub const VARIABLE: &str = "SLOPMAX_TUI_NOTIFY";

/// How a notification reaches the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    /// `ESC ] 9 ; text BEL`: one line, no title.
    Osc9,
    /// `ESC ] 777 ; notify ; title ; body BEL`.
    Osc777,
    /// `ESC ] 99 ; metadata ; payload ESC \`, the title and body sent as
    /// two parts of one notification.
    Osc99,
    /// The terminal bell, for a terminal whose bell is set to notify.
    Bell,
    Off,
}

/// A notification to post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub kind: NoticeKind,
    /// The provider it is about, if one.
    pub provider: Option<Provider>,
    pub title: String,
    pub body: String,
}

impl Notification {
    /// A daemon notice as a notification, under its own title (a proxy
    /// older than titles sends none), saying `message` (the notice's, on
    /// this clock) with the backticks around commands dropped.
    pub fn of(notice: &Notice, message: &str) -> Self {
        let title = match notice.title.as_str() {
            "" => "slopmax",
            title => title,
        };
        Self {
            kind: notice.kind,
            provider: notice.provider,
            title: title.to_owned(),
            body: message.replace('`', ""),
        }
    }
}

/// Posts notifications in the terminal's own way.
#[derive(Debug, Clone)]
pub struct Notifier {
    protocol: Protocol,
    /// Inside tmux, whose passthrough carries the sequence out.
    tmux: bool,
    /// Whether the terminal has focus, as it last reported; `None` until
    /// it reports, and for a terminal (or a tmux without `focus-events`)
    /// that never does, so notifications are posted rather than lost.
    focused: Option<bool>,
    /// Numbers OSC 99's notifications, whose parts are tied by it.
    sent: u64,
    /// Whether the terminal takes status records (OSC 7501).
    status: bool,
    /// The records the terminal holds, by id, as last sent.
    records: BTreeMap<String, String>,
    /// Records ended as `done`, by id, with the report they replaced: that
    /// one isn't sent again while a report from before the notice still
    /// calls for it. Any other (an account still to sign in) is.
    done: BTreeMap<String, String>,
}

impl Notifier {
    /// The notifier for the terminal the environment and `caps` describe.
    pub fn detect(caps: &Caps) -> Self {
        Self::from_env(|name| std::env::var(name).ok(), caps)
    }

    pub fn from_env(var: impl Fn(&str) -> Option<String>, caps: &Caps) -> Self {
        let protocol = protocol(&var, caps);
        let tmux = var("TMUX").is_some_and(|v| !v.is_empty());
        let rex = var("TERM_PROGRAM").is_some_and(|v| v.eq_ignore_ascii_case("rex"))
            || var("TERM").is_some_and(|v| v == "xterm-rex")
            // tmux keeps the variables of the Rex pane it was started in.
            || (tmux && var("REX_BLOCK").is_some_and(|v| !v.is_empty()));
        Self {
            protocol,
            tmux,
            focused: None,
            sent: 0,
            status: (caps.status || rex) && protocol != Protocol::Off,
            records: BTreeMap::new(),
            done: BTreeMap::new(),
        }
    }

    /// Whether the terminal takes status records.
    pub fn takes_status(&self) -> bool {
        self.status
    }

    /// What to write to the terminal so it holds `records`: each that is
    /// new or changed, and a clear for each it holds no longer. Nothing
    /// when that is what it holds already. `&[]` clears them all, as on
    /// quitting, since a terminal keeps an `error` past the program.
    pub fn status(&mut self, records: &[Record], confirming: bool) -> Option<String> {
        if !self.status {
            return None;
        }
        let mut out = String::new();
        // A record that ended as `done` stays ended while reports still
        // call for just what it was; a report that calls for anything else
        // there is told.
        let mut wanted: BTreeMap<String, String> =
            records.iter().map(|r| (r.id(), r.sequence())).collect();
        // A pending confirmation is private. Keep account names, key names
        // and commands inside the pane. Returning to it clears the badge.
        if confirming && self.focused == Some(false) {
            let id = "slopmax/confirm";
            let title = crate::terminal::base64(b"Confirmation needed");
            let sequence = format!(
                "\x1b]7501;state=blocked:kind=permission:id={id}:app=slopmax:title={title}\x1b\\"
            );
            wanted.insert(id.into(), sequence);
        }
        self.done
            .retain(|id, ended| wanted.get(id).is_some_and(|now| now == ended));
        let wanted: BTreeMap<String, String> = wanted
            .into_iter()
            .filter(|(id, _)| !self.done.contains_key(id))
            .collect();
        for id in self.records.keys() {
            if !wanted.contains_key(id) {
                out.push_str(&status::clear(id));
            }
        }
        for (id, sequence) in &wanted {
            if self.records.get(id) != Some(sequence) {
                out.push_str(sequence);
            }
        }
        self.records = wanted;
        (!out.is_empty()).then(|| self.wrap(out))
    }

    /// The clears for the records the terminal holds, as the screen is
    /// given back: by quitting, a suspend or a panic. A `done` record
    /// isn't held, so it stays for the user to see.
    pub fn farewell(&self) -> String {
        if self.records.is_empty() {
            return String::new();
        }
        let out: String = self.records.keys().map(|id| status::clear(id)).collect();
        self.wrap(out)
    }

    /// Forgets the records sent, as after a suspend, whose farewell
    /// cleared them: the next status sends them all again.
    pub fn forget(&mut self) {
        self.records.clear();
    }

    fn wrap(&self, out: String) -> String {
        if self.tmux { tmux(&out) } else { out }
    }

    /// Notes the terminal gaining or losing focus.
    pub fn focus(&mut self, focused: bool) {
        self.focused = Some(focused);
    }

    /// What to write to the terminal for `n`; nothing while it has focus,
    /// as the toast says it there.
    pub fn sequence(&mut self, n: &Notification) -> Option<String> {
        if self.focused == Some(true) {
            return None;
        }
        // A status record stands for these, and the terminal notifies of
        // it by itself.
        if self.status && matches!(n.kind, NoticeKind::Exhausted | NoticeKind::SignedOut) {
            return None;
        }
        // A provider serving again ends its record as `done`, which the
        // terminal keeps until it is seen. Not held, so nothing clears it.
        // An account still to sign in there, held already, stays told.
        if self.status
            && n.kind == NoticeKind::Recovered
            && let Some(provider) = n.provider
            && self
                .records
                .get(&status::id(provider))
                .is_none_or(|held| held.starts_with("\x1b]7501;state=error"))
        {
            let (id, done) = status::done(provider, &n.body);
            if let Some(ended) = self.records.remove(&id) {
                self.done.insert(id, ended);
            }
            return Some(self.wrap(done));
        }
        let title = clean(&n.title);
        let body = clean(&n.body);
        let out = match self.protocol {
            Protocol::Off => return None,
            Protocol::Bell => "\x07".to_owned(),
            Protocol::Osc9 => format!("\x1b]9;{}\x07", osc9_text(&title, &body)),
            // The title ends at the first `;`; the body may hold more.
            Protocol::Osc777 => format!("\x1b]777;notify;{};{body}\x07", title.replace(';', ",")),
            Protocol::Osc99 => {
                self.sent += 1;
                let id = format!("slopmax-{}", self.sent);
                // Base64 (e=1), so nothing in the text can end the
                // sequence early; d=0 says the body follows. Kitty shows
                // it only while its window doesn't have focus.
                format!(
                    "\x1b]99;i={id}:d=0:e=1:o=unfocused:p=title;{}\x1b\\\x1b]99;i={id}:d=1:e=1:p=body;{}\x1b\\",
                    crate::terminal::base64(title.as_bytes()),
                    crate::terminal::base64(body.as_bytes()),
                )
            }
        };
        Some(self.wrap(out))
    }
}

/// The protocol `SLOPMAX_TUI_NOTIFY` names, or else the one the terminal
/// is known to speak, from the variables it sets. Some survive into tmux,
/// which replaces `TERM` and `TERM_PROGRAM`, so they tell the terminal
/// outside it.
fn protocol(var: &impl Fn(&str) -> Option<String>, caps: &Caps) -> Protocol {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    let term = var("TERM").unwrap_or_default();
    match var(VARIABLE)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "off" | "none" | "0" | "false" | "no" => return Protocol::Off,
        "osc9" | "9" => return Protocol::Osc9,
        "osc777" | "777" => return Protocol::Osc777,
        "osc99" | "99" | "kitty" => return Protocol::Osc99,
        "bell" => return Protocol::Bell,
        _ => {}
    }
    // The terminal slopmax runs in names itself first; tmux and screen
    // put their own name there, and the variables below tell what is
    // outside them.
    match var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "rex" | "ghostty" | "wezterm" => return Protocol::Osc777,
        "iterm.app" => return Protocol::Osc9,
        // Terminal.app posts none of them.
        "apple_terminal" => return Protocol::Off,
        _ => {}
    }
    if set("KITTY_WINDOW_ID") || term == "xterm-kitty" {
        return Protocol::Osc99;
    }
    if set("GHOSTTY_RESOURCES_DIR")
        || term == "xterm-ghostty"
        || term == "xterm-rex"
        || set("WEZTERM_PANE")
        || term.starts_with("foot")
        || term.starts_with("rxvt-unicode")
        || set("VTE_VERSION")
    {
        return Protocol::Osc777;
    }
    // The name the terminal gives when asked, which reaches over SSH where
    // its variables don't. tmux answers for itself, so it tells nothing.
    match caps.name().as_deref() {
        Some("kitty") => Protocol::Osc99,
        Some("rex" | "ghostty" | "wezterm" | "foot") => Protocol::Osc777,
        // iTerm2's name survives tmux and SSH here; anything else not
        // recognized drops OSC 9 if it doesn't take it.
        _ => Protocol::Osc9,
    }
}

/// OSC 9's one line: the title, then the body. ConEmu and Windows
/// Terminal read `9;<number>;` as a command of their own, which a title
/// never starts with, but a number is kept from leading all the same.
fn osc9_text(title: &str, body: &str) -> String {
    let text = if title.is_empty() {
        body.to_owned()
    } else {
        format!("{title}: {body}")
    };
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        format!("slopmax: {text}")
    } else {
        text
    }
}

/// `text` on one line with no control characters, any of which could end
/// the sequence early or be taken as one of the terminal's own.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

/// `sequence` wrapped for tmux to pass through to the terminal outside:
/// in a DCS, with each escape doubled.
pub fn tmux(sequence: &str) -> String {
    format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notifier(vars: &[(&str, &str)]) -> Notifier {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        notifier_with(&[], &vars)
    }

    fn notifier_with(caps: &[&str], vars: &[(String, String)]) -> Notifier {
        let vars = vars.to_vec();
        let caps = Caps {
            version: caps.first().map(|v| (*v).to_owned()),
            status: caps.contains(&"status"),
            graphics: false,
        };
        Notifier::from_env(
            move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
            &caps,
        )
    }

    fn note(title: &str, body: &str) -> Notification {
        Notification {
            kind: NoticeKind::Test,
            provider: None,
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn each_terminal_gets_the_protocol_it_speaks() {
        let cases: &[(&[(&str, &str)], Protocol)] = &[
            (&[("TERM", "xterm-kitty")], Protocol::Osc99),
            (
                &[("KITTY_WINDOW_ID", "1"), ("TERM", "tmux-256color")],
                Protocol::Osc99,
            ),
            (&[("TERM_PROGRAM", "rex")], Protocol::Osc777),
            // Rex started from kitty: the terminal that names itself wins.
            (
                &[("TERM_PROGRAM", "rex"), ("KITTY_WINDOW_ID", "3")],
                Protocol::Osc777,
            ),
            (&[("TERM_PROGRAM", "ghostty")], Protocol::Osc777),
            (&[("TERM", "xterm-ghostty")], Protocol::Osc777),
            (
                &[("GHOSTTY_RESOURCES_DIR", "/x"), ("TERM_PROGRAM", "tmux")],
                Protocol::Osc777,
            ),
            (&[("TERM_PROGRAM", "WezTerm")], Protocol::Osc777),
            (&[("TERM", "foot")], Protocol::Osc777),
            (&[("TERM", "rxvt-unicode-256color")], Protocol::Osc777),
            (&[("VTE_VERSION", "7600")], Protocol::Osc777),
            (&[("TERM_PROGRAM", "iTerm.app")], Protocol::Osc9),
            (&[("LC_TERMINAL", "iTerm2")], Protocol::Osc9),
            (&[("TERM_PROGRAM", "Apple_Terminal")], Protocol::Off),
            (&[("TERM", "xterm-256color")], Protocol::Osc9),
            (&[], Protocol::Osc9),
        ];
        for (vars, want) in cases {
            assert_eq!(notifier(vars).protocol, *want, "{vars:?}");
        }
    }

    #[test]
    fn the_variable_picks_the_protocol_over_the_terminal() {
        let pick = |value| notifier(&[("TERM", "xterm-kitty"), (VARIABLE, value)]).protocol;
        assert_eq!(pick("off"), Protocol::Off);
        assert_eq!(pick("OSC9"), Protocol::Osc9);
        assert_eq!(pick("osc777"), Protocol::Osc777);
        assert_eq!(pick("bell"), Protocol::Bell);
        assert_eq!(pick(" auto "), Protocol::Osc99);
        assert_eq!(pick("nonsense"), Protocol::Osc99);
    }

    #[test]
    fn each_protocol_writes_its_sequence() {
        let n = note(
            "Every account is limited",
            "Claude's accounts are all limited; back in 2h.",
        );
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        assert_eq!(
            osc9.sequence(&n).unwrap(),
            "\x1b]9;Every account is limited: Claude's accounts are all limited; back in 2h.\x07"
        );
        let mut osc777 = notifier(&[(VARIABLE, "osc777")]);
        assert_eq!(
            osc777.sequence(&note("a;b", "c;d")).unwrap(),
            "\x1b]777;notify;a,b;c;d\x07"
        );
        let mut osc99 = notifier(&[(VARIABLE, "osc99")]);
        assert_eq!(
            osc99.sequence(&note("Hi", "there")).unwrap(),
            "\x1b]99;i=slopmax-1:d=0:e=1:o=unfocused:p=title;SGk=\x1b\\\x1b]99;i=slopmax-1:d=1:e=1:p=body;dGhlcmU=\x1b\\"
        );
        // The next one is another notification, not more of the first.
        assert!(
            osc99
                .sequence(&n)
                .unwrap()
                .starts_with("\x1b]99;i=slopmax-2:")
        );
        let mut bell = notifier(&[(VARIABLE, "bell")]);
        assert_eq!(bell.sequence(&n).unwrap(), "\x07");
        assert_eq!(notifier(&[(VARIABLE, "off")]).sequence(&n), None);
    }

    #[test]
    fn control_characters_cannot_end_the_sequence_early() {
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        let sent = osc9
            .sequence(&note("T", "a\x07b\x1b]52;c;x\x1b\\\nc\u{9c}d"))
            .unwrap();
        assert_eq!(sent, "\x1b]9;T: a b ]52;c;x \\ c d\x07");
        // One BEL, the terminator; one ESC, the introducer.
        assert_eq!(sent.matches('\x07').count(), 1);
        assert_eq!(sent.matches('\x1b').count(), 1);
    }

    #[test]
    fn osc9_text_never_starts_with_a_number() {
        let mut osc9 = notifier(&[(VARIABLE, "osc9")]);
        assert_eq!(
            osc9.sequence(&note("", "4;1;50")).unwrap(),
            "\x1b]9;slopmax: 4;1;50\x07"
        );
    }

    #[test]
    fn tmux_passes_it_through_with_escapes_doubled() {
        let mut n = notifier(&[("TMUX", "/tmp/tmux-1/default,1,0"), (VARIABLE, "osc777")]);
        assert_eq!(
            n.sequence(&note("T", "b")).unwrap(),
            "\x1bPtmux;\x1b\x1b]777;notify;T;b\x07\x1b\\"
        );
    }

    #[test]
    fn nothing_is_posted_while_the_terminal_has_focus() {
        let mut n = notifier(&[(VARIABLE, "osc9")]);
        let it = note("T", "b");
        // Before the terminal says, it is posted.
        assert!(n.sequence(&it).is_some());
        n.focus(true);
        assert_eq!(n.sequence(&it), None);
        n.focus(false);
        assert!(n.sequence(&it).is_some());
    }

    #[test]
    fn rex_marks_an_unattended_confirmation_once_and_clears_on_return() {
        let mut rex = notifier(&[("TERM_PROGRAM", "rex")]);
        rex.focus(true);
        assert!(rex.status(&[], true).is_none());
        rex.focus(false);
        assert!(
            rex.status(&[], true)
                .unwrap()
                .contains("state=blocked:kind=permission:id=slopmax/confirm")
        );
        assert!(rex.status(&[], true).is_none());
        assert!(rex.farewell().contains("state=clear:id=slopmax/confirm"));
        rex.focus(true);
        assert!(
            rex.status(&[], true)
                .unwrap()
                .contains("state=clear:id=slopmax/confirm")
        );
    }

    #[test]
    fn rex_holds_status_records_and_is_told_only_what_changed() {
        let mut rex = notifier(&[("TERM_PROGRAM", "rex")]);
        assert_eq!(rex.protocol, Protocol::Osc777);
        assert!(rex.takes_status());
        let limited = Record {
            provider: slopmax_client::api::Provider::Claude,
            state: status::State::Error,
            msg: "x".into(),
        };
        let first = rex.status(std::slice::from_ref(&limited), false).unwrap();
        assert_eq!(first, limited.sequence());
        // The same again says nothing.
        assert_eq!(rex.status(std::slice::from_ref(&limited), false), None);
        // Gone: cleared.
        assert_eq!(
            rex.status(&[], false).unwrap(),
            "\x1b]7501;state=clear:id=slopmax/claude\x1b\\"
        );
        assert_eq!(rex.status(&[], false), None);
        // Elsewhere, or with notifications off, there are none.
        assert!(!notifier(&[("TERM_PROGRAM", "ghostty")]).takes_status());
        let mut off = notifier(&[("TERM_PROGRAM", "rex"), (VARIABLE, "off")]);
        assert_eq!(off.status(std::slice::from_ref(&limited), false), None);
    }

    #[test]
    fn rex_leaves_to_status_records_the_notices_they_stand_for() {
        let mut rex = notifier(&[("TERM_PROGRAM", "rex")]);
        let of = |kind| Notification {
            kind,
            provider: None,
            title: "T".into(),
            body: "b".into(),
        };
        let exhausted = of(NoticeKind::Exhausted);
        let signed_out = of(NoticeKind::SignedOut);
        let recovered = of(NoticeKind::Recovered);
        assert_eq!(rex.sequence(&exhausted), None);
        assert_eq!(rex.sequence(&signed_out), None);
        assert!(
            rex.sequence(&recovered)
                .unwrap()
                .starts_with("\x1b]777;notify;")
        );
        // A terminal without them is told every one.
        let mut ghostty = notifier(&[("TERM_PROGRAM", "ghostty")]);
        assert!(ghostty.sequence(&exhausted).is_some());
    }

    #[test]
    fn a_notice_keeps_its_title_and_loses_its_backticks() {
        let notice: Notice = serde_json::from_value(serde_json::json!({
            "kind": "reset-expiring",
            "key": "k",
            "title": "Limit reset on a expiring",
            "tone": "warn",
            "notify": true,
            "message": "Redeem it with `slopmax account redeem a`.",
            "at": "2026-11-01T09:30:00Z",
        }))
        .unwrap();
        let n = Notification::of(&notice, &notice.message);
        assert_eq!(n.title, "Limit reset on a expiring");
        assert_eq!(n.body, "Redeem it with slopmax account redeem a.");
        // From a hub older than titles, tones and the notify mark: posted,
        // under slopmax's name.
        let old: Notice = serde_json::from_value(serde_json::json!({
            "kind": "exhausted",
            "key": "k",
            "message": "Every Claude account is limited.",
            "at": "2026-11-01T09:30:00Z",
        }))
        .unwrap();
        assert!(old.notify);
        assert_eq!(Notification::of(&old, &old.message).title, "slopmax");
    }

    fn owned(vars: &[(&str, &str)]) -> Vec<(String, String)> {
        vars.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn the_name_the_terminal_gives_picks_the_protocol_over_ssh() {
        let pick = |version: &str| {
            notifier_with(&[version], &owned(&[("TERM", "xterm-256color")])).protocol
        };
        assert_eq!(pick("kitty(0.44.0)"), Protocol::Osc99);
        assert_eq!(pick("ghostty 1.2.3"), Protocol::Osc777);
        assert_eq!(pick("rex 0.1.0"), Protocol::Osc777);
        assert_eq!(pick("WezTerm 20240203-110809-5046fc22"), Protocol::Osc777);
        assert_eq!(pick("iTerm2 3.6.6"), Protocol::Osc9);
        // tmux answers for itself.
        assert_eq!(pick("tmux 3.4"), Protocol::Osc9);
        // Rex's TERM survives SSH where TERM_PROGRAM doesn't.
        let over_ssh = notifier(&[("TERM", "xterm-rex")]);
        assert_eq!(over_ssh.protocol, Protocol::Osc777);
        assert!(over_ssh.takes_status());
    }

    #[test]
    fn status_records_go_to_any_terminal_that_answers_for_them() {
        // Over SSH from Rex, with nothing in the environment to say so.
        assert!(notifier_with(&["rex 0.1.0", "status"], &[]).takes_status());
        assert!(!notifier_with(&["ghostty 1.2.3"], &[]).takes_status());
        // tmux started in a Rex pane keeps its variables.
        let tmux = owned(&[
            ("TMUX", "/t,1,0"),
            ("REX_BLOCK", "block:1"),
            ("TERM_PROGRAM", "tmux"),
        ]);
        assert!(notifier_with(&[], &tmux).takes_status());
    }

    fn limited(provider: slopmax_client::api::Provider) -> Record {
        Record {
            provider,
            state: status::State::Error,
            msg: "limited".into(),
        }
    }

    #[test]
    fn a_recovery_ends_the_record_as_done_and_it_isnt_cleared() {
        use slopmax_client::api::Provider;
        let mut rex = notifier(&[("TERM_PROGRAM", "rex")]);
        let claude = limited(Provider::Claude);
        rex.status(std::slice::from_ref(&claude), false).unwrap();
        let back = Notification {
            kind: NoticeKind::Recovered,
            provider: Some(Provider::Claude),
            title: "Claude is back".into(),
            body: "Claude serves again.".into(),
        };
        let sent = rex.sequence(&back).unwrap();
        assert!(sent.starts_with("\x1b]7501;state=done:id=slopmax/claude:app=slopmax:"));
        // The report from before the notice still calls for the record:
        // it isn't sent again over the `done`.
        assert_eq!(rex.status(std::slice::from_ref(&claude), false), None);
        // Gone from the report: nothing to clear, the `done` stays.
        assert_eq!(rex.status(&[], false), None);
        assert_eq!(rex.farewell(), "");
        // Limited again later: a new record.
        assert_eq!(
            rex.status(std::slice::from_ref(&claude), false).unwrap(),
            claude.sequence()
        );
        // An account still to sign in, which the ended record outranked,
        // is told at once rather than hidden behind the `done`.
        rex.sequence(&back).unwrap();
        let sign_in = Record {
            provider: Provider::Claude,
            state: status::State::SignIn,
            msg: "sign in".into(),
        };
        assert_eq!(
            rex.status(std::slice::from_ref(&sign_in), false).unwrap(),
            sign_in.sequence()
        );
        // The limit ran out before the notice came, and an account to sign
        // in is held there already: the notice leaves it be.
        let held = rex.status(std::slice::from_ref(&sign_in), false);
        assert_eq!(held, None);
        rex.status(&[], false).unwrap();
        rex.status(std::slice::from_ref(&claude), false).unwrap();
        rex.status(std::slice::from_ref(&sign_in), false).unwrap();
        assert!(!rex.sequence(&back).unwrap().contains("7501"));
        assert_eq!(rex.status(std::slice::from_ref(&sign_in), false), None);
        rex.status(std::slice::from_ref(&claude), false).unwrap();
        // While the terminal has focus, the toast says it and the record
        // is just cleared.
        rex.focus(true);
        assert_eq!(rex.sequence(&back), None);
        assert!(rex.status(&[], false).unwrap().contains("state=clear"));
    }

    #[test]
    fn the_farewell_clears_held_records_and_forget_sends_them_again() {
        use slopmax_client::api::Provider;
        let mut rex = notifier(&[("TERM_PROGRAM", "rex"), ("TMUX", "/t,1,0")]);
        assert_eq!(rex.farewell(), "");
        let codex = limited(Provider::Codex);
        rex.status(std::slice::from_ref(&codex), false).unwrap();
        assert_eq!(
            rex.farewell(),
            "\x1bPtmux;\x1b\x1b]7501;state=clear:id=slopmax/codex\x1b\x1b\\\x1b\\"
        );
        // After a suspend, which gave everything back, the next status
        // tells it all again, as the shell's prompt dropped `blocked`.
        rex.forget();
        assert!(rex.status(std::slice::from_ref(&codex), false).is_some());
    }
}
