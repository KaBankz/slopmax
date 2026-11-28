//! What slopmax is held up by, as the Program Status Protocol (OSC 7501)
//! tells a terminal that speaks it, such as Rex. Unlike a notification,
//! which is said once, a status record stands while its cause does: Rex
//! marks the tab, badges the Dock, and notifies while it is in the
//! background, and the mark goes when the record is cleared.
//!
//! Each provider held up has a record: `error` while every account is
//! limited so its requests fail, `blocked` (`kind=auth`) while an account
//! needs signing in again. Nudges have no standing state; they stay
//! notifications.

use slopmax_client::api::Provider;
use slopmax_client::api::report::{Condition, Report};

use crate::format::{self, Now};

/// What a record says about slopmax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Requests fail: every account of the provider is limited.
    Error,
    /// Waiting on the user to sign an account in again.
    SignIn,
}

/// One provider's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub provider: Provider,
    pub state: State,
    pub msg: String,
}

impl Record {
    /// The record's path: under `slopmax`, so it is apart from anything
    /// else in the terminal.
    pub fn id(&self) -> String {
        id(self.provider)
    }

    /// The report that sets the record, ended by ST.
    pub fn sequence(&self) -> String {
        let state = match self.state {
            State::Error => "state=error",
            State::SignIn => "state=blocked:kind=auth",
        };
        format!(
            "\x1b]7501;{state}:id={}:app=slopmax:title={}:msg={}\x1b\\",
            self.id(),
            encode(self.provider.title()),
            encode(&self.msg),
        )
    }
}

pub fn id(provider: Provider) -> String {
    format!("slopmax/{}", provider.as_str())
}

/// The id and report of `provider`'s record ended as `done`: it serves
/// again, which the terminal keeps on show until it is seen.
pub fn done(provider: Provider, msg: &str) -> (String, String) {
    let id = id(provider);
    let sequence = format!(
        "\x1b]7501;state=done:id={id}:app=slopmax:title={}:msg={}\x1b\\",
        encode(provider.title()),
        encode(msg),
    );
    (id, sequence)
}

/// The report that takes away the record at `id`.
pub fn clear(id: &str) -> String {
    format!("\x1b]7501;state=clear:id={id}\x1b\\")
}

/// The longest message the protocol takes, decoded.
const MSG_MAX: usize = 2048;

/// `text` as a value takes it: one line, no control characters, within
/// the protocol's length, in base64.
fn encode(text: &str) -> String {
    let mut line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if line.len() > MSG_MAX {
        let mut end = MSG_MAX;
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
    }
    crate::terminal::base64(line.as_bytes())
}

/// The records `report` calls for at `now`, a provider's at most one: its
/// requests failing outranks an account to sign in.
pub fn records(report: Option<&Report>, now: &Now) -> Vec<Record> {
    let Some(report) = report else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for provider in Provider::ALL {
        let serving: Vec<_> = report
            .accounts
            .iter()
            .filter(|a| a.provider == provider && !a.disabled)
            .map(|a| (a, a.condition.at(now.at)))
            .collect();
        let signed_out: Vec<String> = serving
            .iter()
            .filter(|(_, c)| matches!(c, Condition::SignInNeeded { .. }))
            .map(|(a, _)| a.name.clone())
            .collect();
        let soonest = serving
            .iter()
            .filter_map(|(_, c)| match c {
                Condition::Limited { until } => Some(*until),
                _ => None,
            })
            .min();
        let out = signed_out.len()
            + serving
                .iter()
                .filter(|(_, c)| matches!(c, Condition::Limited { .. }))
                .count();
        let title = provider.title();
        let login = format!("slopmax login {}", provider.as_str());
        let record = |state, msg| Record {
            provider,
            state,
            msg,
        };
        if !serving.is_empty() && out == serving.len() {
            records.push(match soonest {
                Some(at) => record(
                    State::Error,
                    format!(
                        "Every {title} account is limited, so {title} requests fail until {}",
                        now.clock(at)
                    ),
                ),
                // Every one signed out: only signing in brings it back.
                None => record(
                    State::SignIn,
                    format!(
                        "Every {title} account is signed out, so {title} requests fail; run {login}"
                    ),
                ),
            });
        } else if !signed_out.is_empty() {
            let verb = if signed_out.len() == 1 {
                "needs"
            } else {
                "need"
            };
            records.push(record(
                State::SignIn,
                format!(
                    "{} {verb} signing in again; run {login}",
                    format::listed(&signed_out)
                ),
            ));
        }
    }
    records
}

#[cfg(test)]
mod tests {
    use slopmax_client::api::report::AccountView;

    use super::*;
    use crate::ui::tests::{fixture, now};

    fn report(edit: impl Fn(&mut [AccountView])) -> Report {
        let mut report: Report = fixture("system.status.ok");
        edit(&mut report.accounts);
        report
    }

    fn claude(report: &mut [AccountView]) -> Vec<&mut AccountView> {
        report
            .iter_mut()
            .filter(|a| a.provider == Provider::Claude)
            .collect()
    }

    #[test]
    fn nothing_stands_while_every_provider_serves() {
        let ok = report(|accounts| {
            for a in accounts {
                a.condition = Condition::Ready;
            }
        });
        assert_eq!(records(Some(&ok), &now()), []);
        assert_eq!(records(None, &now()), []);
    }

    #[test]
    fn a_provider_whose_accounts_are_all_limited_is_an_error_until_one_is_back() {
        let at = |h| now().at + slopmax_common::time::SignedDuration::from_hours(h);
        let all_limited = report(|accounts| {
            for (i, a) in claude(accounts).into_iter().enumerate() {
                a.disabled = false;
                a.condition = Condition::Limited {
                    until: at(2 + i as i64),
                };
            }
        });
        let found = records(Some(&all_limited), &now());
        let mine: Vec<_> = found
            .iter()
            .filter(|r| r.provider == Provider::Claude)
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].state, State::Error);
        assert_eq!(
            mine[0].msg,
            "Every Claude account is limited, so Claude requests fail until 11:30"
        );
        // Once the soonest limit has passed, the record goes.
        let later = Now {
            at: at(3),
            offset: now().offset,
        };
        assert!(
            records(Some(&all_limited), &later)
                .iter()
                .all(|r| r.provider != Provider::Claude)
        );
    }

    #[test]
    fn an_account_to_sign_in_blocks_on_auth() {
        let one_out = report(|accounts| {
            for a in accounts.iter_mut() {
                a.condition = Condition::Ready;
                a.disabled = false;
            }
            let first = claude(accounts).into_iter().next().unwrap();
            first.condition = Condition::SignInNeeded {
                error: "refresh token revoked".into(),
            };
        });
        let name = one_out
            .accounts
            .iter()
            .find(|a| a.provider == Provider::Claude)
            .unwrap()
            .name
            .clone();
        let found = records(Some(&one_out), &now());
        assert_eq!(
            found,
            [Record {
                provider: Provider::Claude,
                state: State::SignIn,
                msg: format!("{name} needs signing in again; run slopmax login claude"),
            }]
        );
        let sent = found[0].sequence();
        assert!(sent.starts_with(
            "\x1b]7501;state=blocked:kind=auth:id=slopmax/claude:app=slopmax:title=Q2xhdWRl:msg="
        ));
        assert!(sent.ends_with("\x1b\\"));
    }

    #[test]
    fn values_hold_only_what_the_grammar_allows() {
        let r = Record {
            provider: Provider::Codex,
            state: State::Error,
            msg: "a\nb".repeat(2000),
        };
        let sent = r.sequence();
        let body = sent
            .strip_prefix("\x1b]7501;")
            .and_then(|s| s.strip_suffix("\x1b\\"))
            .unwrap();
        assert!(!body.contains(';'));
        for pair in body.split(':') {
            let (key, value) = pair.split_once('=').unwrap();
            assert!(key.chars().all(|c| c.is_ascii_lowercase()), "{key}");
            assert!(
                value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.,+/=-".contains(c)),
                "{value}"
            );
        }
        // Within the sequence's cap.
        assert!(sent.len() <= 4096);
        assert_eq!(
            clear("slopmax/codex"),
            "\x1b]7501;state=clear:id=slopmax/codex\x1b\\"
        );
    }
}
