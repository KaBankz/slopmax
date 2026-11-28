//! The Program Resume Protocol (OSC 7577): telling a terminal that can
//! restore its panes, such as Rex, how to bring the terminal UI back after
//! the terminal restarts, so the pane reopens on slopmax rather than on a
//! bare shell.
//!
//! The terminal hands its first process a token in `OSC7577_TOKEN`; a
//! report carries a SHA-256 of its body and the token, never the token, so
//! text that is merely shown (a log, a remote host's output) can't make
//! one. The terminal decides what to resume: Rex needs a trust rule that
//! names slopmax first.
//!
//! The report is made when the screen is taken, and again after a suspend,
//! as another program may have reported in between. Quitting clears it;
//! the terminal closing (SIGHUP) or the process being stopped (SIGTERM)
//! leaves it, as that is when it is wanted.

use ring::digest::{SHA256, digest};

/// The variable the terminal sets.
pub const VARIABLE: &str = "OSC7577_TOKEN";

/// How the terminal UI reports itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    token: String,
    /// The command that brings the terminal UI back.
    argv: Vec<String>,
}

impl Resume {
    /// The reporter for this process, when the terminal takes reports and
    /// the command can say everything the terminal UI was started with.
    pub fn detect() -> Option<Self> {
        let program = program()?;
        Self::from_env(|name| std::env::var(name).ok(), program)
    }

    pub fn from_env(var: impl Fn(&str) -> Option<String>, program: String) -> Option<Self> {
        let token = var(VARIABLE)?;
        let valid = (22..=64).contains(&token.len())
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid {
            return None;
        }
        // Under tmux the report would reach tmux, not the terminal that
        // set the token, and tmux doesn't speak the protocol.
        if var("TMUX").is_some_and(|v| !v.is_empty()) {
            return None;
        }
        // A home picked by the environment can't be named in the command,
        // and the resumed terminal UI would open another home's proxy.
        if var("SLOPMAX_HOME").is_some_and(|v| !v.is_empty()) {
            return None;
        }
        Some(Self {
            token,
            argv: vec![program, "tui".into()],
        })
    }

    /// The report that brings the terminal UI back, made at `time` (Unix
    /// seconds) for process `pid`.
    pub fn report(&self, pid: u32, time: u64) -> String {
        let argv: Vec<String> = self
            .argv
            .iter()
            .map(|a| crate::terminal::base64(a.as_bytes()))
            .collect();
        self.sign(format!("pid={pid}:time={time}:argv={}", argv.join(",")))
    }

    /// The report that takes it back, as on quitting.
    pub fn clear(&self, pid: u32, time: u64) -> String {
        self.sign(format!("pid={pid}:time={time}:clear=1"))
    }

    fn sign(&self, body: String) -> String {
        let mut signed = Vec::with_capacity(body.len() + 1 + self.token.len());
        signed.extend_from_slice(body.as_bytes());
        signed.push(b':');
        signed.extend_from_slice(self.token.as_bytes());
        let mac: String = digest(&SHA256, &signed)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("\x1b]7577;{body}:mac={mac}\x1b\\")
    }
}

/// Seconds since the Unix epoch, as a report is stamped.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The program to resume: `slopmax`, found on `PATH` as it would be typed,
/// so an update that moves the binary still resumes; else this binary's
/// own path. `None` when neither can be reported.
fn program() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let stem = exe.file_stem()?.to_str()?;
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            let file = dir.join(stem);
            file.is_file() || file.with_extension("exe").is_file()
        })
    });
    if on_path && !stem.starts_with('-') {
        return Some(stem.to_owned());
    }
    let path = exe.to_str()?;
    (exe.is_absolute() && !path.chars().any(char::is_control)).then(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "dummy-token-replace-me";

    fn resume(vars: &[(&str, &str)]) -> Option<Resume> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Resume::from_env(
            move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
            "slopmax".into(),
        )
    }

    #[test]
    fn the_mac_is_the_specs_hash_of_body_and_token() {
        let r = resume(&[(VARIABLE, TOKEN)]).unwrap();
        // The spec's example, hashed by sha256sum: SHA-256 of
        // "pid=74877:time=1795543200:clear=1:dummy-token-replace-me".
        assert_eq!(
            r.clear(74877, 1_795_543_200),
            "\x1b]7577;pid=74877:time=1795543200:clear=1:mac=c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93\x1b\\"
        );
    }

    #[test]
    fn the_report_names_slopmax_tui_and_never_the_token() {
        let r = resume(&[(VARIABLE, TOKEN)]).unwrap();
        let sent = r.report(42, 1_795_543_200);
        // "slopmax" and "tui", each in base64.
        assert!(sent.starts_with("\x1b]7577;pid=42:time=1795543200:argv=c2xvcG1heA==,dHVp:mac="));
        assert!(!sent.contains(TOKEN));
        let body = sent
            .strip_prefix("\x1b]7577;")
            .and_then(|s| s.strip_suffix("\x1b\\"))
            .unwrap();
        for pair in body.split(':') {
            let (key, value) = pair.split_once('=').unwrap();
            assert!(key.chars().all(|c| c.is_ascii_lowercase()));
            assert!(
                value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.,+/=-".contains(c))
            );
        }
        assert!(sent.len() <= 2048);
    }

    #[test]
    fn no_report_without_a_good_token_under_tmux_or_another_home() {
        assert_eq!(resume(&[]), None);
        assert_eq!(resume(&[(VARIABLE, "short")]), None);
        assert_eq!(
            resume(&[(VARIABLE, "has spaces in it, so no thanks")]),
            None
        );
        assert_eq!(resume(&[(VARIABLE, TOKEN), ("TMUX", "/tmp/t,1,0")]), None);
        assert_eq!(resume(&[(VARIABLE, TOKEN), ("SLOPMAX_HOME", "/x")]), None);
        assert!(resume(&[(VARIABLE, TOKEN), ("TMUX", "")]).is_some());
    }
}
