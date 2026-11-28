//! What the terminal shows around the screen rather than in it:
//!
//! - the window title (OSC 2), which names slopmax and what holds it up,
//!   for the tab bar and the window switcher; the title the shell had is
//!   pushed on the way in and popped on the way out;
//! - a progress indicator (OSC 9;4, ConEmu's, which Ghostty draws as a bar
//!   along the top of the window): red while a provider's requests fail,
//!   paused while an account waits to be signed in. Only for a terminal
//!   known to draw it and not to take OSC 9;4 for an iTerm2 notification,
//!   and not where Program Status records (OSC 7501) say it already;
//! - the pointer's shape (OSC 22): a hand over what can be clicked.

use crate::caps::Caps;
use crate::status::{Record, State};

/// What the progress indicator shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Requests fail: ConEmu's error state.
    Error,
    /// Waiting on the user: the paused state.
    Paused,
}

#[derive(Debug, Clone)]
pub struct Chrome {
    /// Whether the terminal draws OSC 9;4.
    progress: bool,
    /// Inside tmux, whose passthrough carries OSC 9;4 out.
    tmux: bool,
    /// What was last sent, so only changes are.
    title: Option<String>,
    shown: Option<Progress>,
    hand: bool,
}

impl Chrome {
    /// For the terminal `caps` and the environment describe; `status` is
    /// whether it takes Program Status records.
    pub fn detect(caps: &Caps, status: bool) -> Self {
        Self::from_env(|name| std::env::var(name).ok(), caps, status)
    }

    pub fn from_env(var: impl Fn(&str) -> Option<String>, caps: &Caps, status: bool) -> Self {
        let tmux = var("TMUX").is_some_and(|v| !v.is_empty());
        Self {
            progress: !status && draws_progress(&var, caps, tmux),
            tmux,
            title: None,
            shown: None,
            hand: false,
        }
    }

    /// What to write so the title and the progress indicator say what
    /// `records` hold slopmax up with; nothing when they say it already.
    pub fn update(&mut self, records: &[Record], hub: Option<&str>) -> Option<String> {
        let mut out = String::new();
        let title = title(records, hub);
        if self.title.as_ref() != Some(&title) {
            out.push_str(&format!("\x1b]2;{title}\x1b\\"));
            self.title = Some(title);
        }
        if self.progress {
            let shown = if records.iter().any(|r| r.state == State::Error) {
                Some(Progress::Error)
            } else if records.is_empty() {
                None
            } else {
                Some(Progress::Paused)
            };
            if shown != self.shown {
                let sequence = match shown {
                    Some(Progress::Error) => "\x1b]9;4;2;100\x07",
                    Some(Progress::Paused) => "\x1b]9;4;4;100\x07",
                    None => "\x1b]9;4;0\x07",
                };
                out.push_str(&self.wrap(sequence));
                self.shown = shown;
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// What to write so the pointer is a hand, or the terminal's own.
    pub fn pointer(&mut self, hand: bool) -> Option<String> {
        if hand == self.hand {
            return None;
        }
        self.hand = hand;
        Some(pointer(hand).to_owned())
    }

    /// What puts back what was changed, as the screen is given back. The
    /// title is popped by the screen itself.
    pub fn farewell(&self) -> String {
        let mut out = String::new();
        if self.shown.is_some() {
            out.push_str(&self.wrap("\x1b]9;4;0\x07"));
        }
        if self.hand {
            out.push_str(pointer(false));
        }
        out
    }

    /// Forgets what was sent, as after a suspend, which gave everything
    /// back: the next update sends it all again.
    pub fn forget(&mut self) {
        self.title = None;
        self.shown = None;
        self.hand = false;
    }

    fn wrap(&self, sequence: &str) -> String {
        if self.tmux {
            crate::notify::tmux(sequence)
        } else {
            sequence.to_owned()
        }
    }
}

fn pointer(hand: bool) -> &'static str {
    if hand {
        "\x1b]22;pointer\x1b\\"
    } else {
        "\x1b]22;default\x1b\\"
    }
}

/// The window's title: slopmax, the hub it shows, and what holds it up.
pub fn title(records: &[Record], hub: Option<&str>) -> String {
    let mut parts = vec![match hub {
        Some(hub) => format!("slopmax (hub {hub})"),
        None => "slopmax".to_owned(),
    }];
    for record in records {
        let provider = record.provider.title();
        parts.push(match record.state {
            State::Error => format!("{provider} limited"),
            State::SignIn => format!("sign in to {provider}"),
        });
    }
    // One line, nothing that could end the sequence early.
    parts
        .join(" · ")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Whether the terminal draws OSC 9;4 and won't show it as an iTerm2
/// notification: Ghostty from 1.2.0, iTerm2 from 3.6.6, kitty from
/// 0.47.0, Windows Terminal and ConEmu.
fn draws_progress(var: &impl Fn(&str) -> Option<String>, caps: &Caps, tmux: bool) -> bool {
    if var("WT_SESSION").is_some() || var("ConEmuPID").is_some() {
        return true;
    }
    // The terminal's own name and version: XTVERSION's answer, or the
    // variables it sets, which tmux replaces with its own.
    let (name, version) = match (caps.name(), caps.version.as_deref()) {
        (Some(name), Some(version)) if name != "tmux" => (name, version_of(version)),
        _ if !tmux => (
            var("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase(),
            var("TERM_PROGRAM_VERSION").and_then(|v| version_of(&v)),
        ),
        _ => return false,
    };
    let at_least = |want: (u32, u32, u32)| version.is_some_and(|v| v >= want);
    match name.as_str() {
        "ghostty" => at_least((1, 2, 0)),
        "iterm2" | "iterm.app" => at_least((3, 6, 6)),
        "kitty" => at_least((0, 47, 0)),
        _ => false,
    }
}

/// The first `major.minor.patch` in `text`, as in `ghostty 1.2.3`,
/// `kitty(0.47.0)` or `3.6.6beta1`.
fn version_of(text: &str) -> Option<(u32, u32, u32)> {
    // A digit that starts a word: not the 2 of `iTerm2`.
    let start = text.char_indices().find_map(|(i, c)| {
        let starts_word = text[..i]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphabetic());
        (c.is_ascii_digit() && starts_word).then_some(i)
    })?;
    let mut parts = text[start..].split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use slopmax_client::api::Provider;

    use super::*;

    fn chrome(vars: &[(&str, &str)], version: Option<&str>, status: bool) -> Chrome {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let caps = Caps {
            version: version.map(str::to_owned),
            ..Caps::default()
        };
        Chrome::from_env(
            move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
            &caps,
            status,
        )
    }

    fn record(provider: Provider, state: State) -> Record {
        Record {
            provider,
            state,
            msg: "m".into(),
        }
    }

    #[test]
    fn progress_goes_only_to_terminals_that_draw_it() {
        let draws = |vars: &[(&str, &str)], version| chrome(vars, version, false).progress;
        assert!(draws(&[], Some("ghostty 1.2.3")));
        assert!(!draws(&[], Some("ghostty 1.1.3")));
        assert!(draws(
            &[
                ("TERM_PROGRAM", "ghostty"),
                ("TERM_PROGRAM_VERSION", "1.2.0")
            ],
            None
        ));
        assert!(draws(&[], Some("iTerm2 3.6.6")));
        // Older iTerm2 would post "4;2;100" as a notification.
        assert!(!draws(&[], Some("iTerm2 3.5.14")));
        assert!(draws(&[], Some("kitty(0.47.1)")));
        assert!(!draws(&[], Some("kitty(0.44.0)")));
        assert!(draws(&[("WT_SESSION", "x")], None));
        assert!(!draws(&[], Some("WezTerm 20240203")));
        assert!(!draws(&[], None));
        // Inside tmux only the terminal's own answer counts.
        let tmux = [
            ("TMUX", "/t,1,0"),
            ("TERM_PROGRAM", "ghostty"),
            ("TERM_PROGRAM_VERSION", "3.4"),
        ];
        assert!(!draws(&tmux, Some("tmux 3.4")));
        // Program Status records say it already.
        assert!(!chrome(&[], Some("ghostty 1.2.3"), true).progress);
    }

    #[test]
    fn the_title_and_progress_follow_the_records_and_change_once() {
        let mut c = chrome(&[], Some("ghostty 1.2.3"), false);
        assert_eq!(c.update(&[], None).unwrap(), "\x1b]2;slopmax\x1b\\");
        assert_eq!(c.update(&[], None), None);
        let limited = [
            record(Provider::Claude, State::Error),
            record(Provider::Codex, State::SignIn),
        ];
        assert_eq!(
            c.update(&limited, None).unwrap(),
            "\x1b]2;slopmax · Claude limited · sign in to ChatGPT\x1b\\\x1b]9;4;2;100\x07"
        );
        assert_eq!(
            c.update(&limited[1..], None).unwrap(),
            "\x1b]2;slopmax · sign in to ChatGPT\x1b\\\x1b]9;4;4;100\x07"
        );
        assert_eq!(c.farewell(), "\x1b]9;4;0\x07");
        assert_eq!(
            c.update(&[], None).unwrap(),
            "\x1b]2;slopmax\x1b\\\x1b]9;4;0\x07"
        );
        assert_eq!(c.farewell(), "");
        c.forget();
        assert!(c.update(&[], None).is_some());
        assert_eq!(title(&[], Some("box")), "slopmax (hub box)");
    }

    #[test]
    fn the_pointer_changes_once_and_is_put_back() {
        let mut c = chrome(&[], None, false);
        assert_eq!(c.pointer(false), None);
        assert_eq!(c.pointer(true).unwrap(), "\x1b]22;pointer\x1b\\");
        assert_eq!(c.pointer(true), None);
        assert_eq!(c.farewell(), "\x1b]22;default\x1b\\");
        assert_eq!(c.pointer(false).unwrap(), "\x1b]22;default\x1b\\");
        assert_eq!(c.farewell(), "");
    }

    #[test]
    fn progress_under_tmux_is_passed_through() {
        let mut c = chrome(&[("TMUX", "/t,1,0")], Some("ghostty 1.2.3"), false);
        // The query is answered by the terminal outside when tmux passes
        // it through; here, as if it had been.
        c.progress = true;
        let out = c
            .update(&[record(Provider::Claude, State::Error)], None)
            .unwrap();
        assert!(out.ends_with("\x1bPtmux;\x1b\x1b]9;4;2;100\x07\x1b\\"));
    }
}
