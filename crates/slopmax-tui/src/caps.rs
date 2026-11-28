//! What the terminal can do beyond drawing cells, asked of it once before
//! the screen is taken over. Asking works where the environment can't
//! tell, as over SSH, where `TERM_PROGRAM` doesn't follow.
//!
//! The queries go in one write, followed by primary device attributes
//! (DA1), which every terminal answers. Replies come back in order, so
//! whatever hasn't answered by the time DA1's reply arrives doesn't speak
//! that query, and nothing waits on a timeout:
//!
//! - XTVERSION (`CSI > 0 q`): the terminal's name and version, such as
//!   `rex 0.1.0` or `ghostty 1.2.3`;
//! - the Program Status Protocol's feature query (`OSC 7501 ; ?`);
//! - the kitty graphics protocol's query, an image that is never stored.

/// The image id the graphics query uses, so its reply is told apart.
const QUERY_ID: u32 = 7501;

/// What the terminal answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caps {
    /// The terminal's name and version, as XTVERSION gives them.
    pub version: Option<String>,
    /// Whether it takes Program Status records (OSC 7501).
    pub status: bool,
    /// Whether it shows images with the kitty graphics protocol.
    pub graphics: bool,
}

impl Caps {
    /// Asks the terminal. Called before raw mode, as the questions and
    /// answers pass through the terminal; a terminal that can't be asked
    /// is taken to answer nothing.
    pub fn probe() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let query = query(&var);
        if query.is_empty() {
            return Self::default();
        }
        ask(&query).map_or_else(Self::default, |reply| parse(&reply))
    }

    /// Whether the logo can be shown through Unicode placeholders, which
    /// the graphics query doesn't ask about: only where they are known to
    /// work. WezTerm's stable build answers the query but draws the
    /// placeholders as missing glyphs.
    pub fn placeholders(&self) -> bool {
        self.graphics && matches!(self.name().as_deref(), Some("kitty" | "ghostty" | "rex"))
    }

    /// The terminal's name, lowercased, without its version.
    pub fn name(&self) -> Option<String> {
        let version = self.version.as_deref()?;
        let name = version.split([' ', '(']).next().unwrap_or(version);
        (!name.is_empty()).then(|| name.to_ascii_lowercase())
    }
}

/// What to ask, by what the environment says the terminal is: nothing of a
/// terminal that can't answer, and no graphics query where a multiplexer
/// would take it as one of its own (GNU screen sets its status line from
/// an APC string) or drop it.
pub fn query(var: &impl Fn(&str) -> Option<String>) -> String {
    let term = var("TERM").unwrap_or_default();
    if term.is_empty() || term == "dumb" || var("INSIDE_EMACS").is_some() {
        return String::new();
    }
    let mut out = String::from("\x1b[>0q\x1b]7501;?\x1b\\");
    let multiplexed = var("TMUX").is_some_and(|v| !v.is_empty()) || term.starts_with("screen");
    if !multiplexed {
        out.push_str(&format!(
            "\x1b_Gi={QUERY_ID},s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\"
        ));
    }
    out.push_str("\x1b[c");
    out
}

/// What the replies before DA1's say. Anything after it came too late to
/// count, and a reply cut short counts for nothing.
pub fn parse(reply: &[u8]) -> Caps {
    let end = da1(reply).map_or(reply.len(), |(start, _)| start);
    let reply = &reply[..end];
    let version = between(reply, b"\x1bP>|", b"\x1b\\")
        .map(|v| String::from_utf8_lossy(v).trim().to_owned())
        .filter(|v| !v.is_empty());
    let status = find(reply, b"\x1b]7501;?").is_some();
    let graphics = between(reply, format!("\x1b_Gi={QUERY_ID};").as_bytes(), b"\x1b\\")
        .is_some_and(|answer| answer == b"OK");
    Caps {
        version,
        status,
        graphics,
    }
}

/// Where DA1's reply (`CSI ? … c`) starts and ends.
fn da1(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(at) = find(&bytes[from..], b"\x1b[?") {
        let start = from + at;
        let params = &bytes[start + 3..];
        let len = params
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b';')
            .count();
        if params.get(len) == Some(&b'c') {
            return Some((start, start + 3 + len + 1));
        }
        from = start + 3;
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn between<'a>(bytes: &'a [u8], open: &[u8], close: &[u8]) -> Option<&'a [u8]> {
    let start = find(bytes, open)? + open.len();
    let len = find(&bytes[start..], close)?;
    Some(&bytes[start..start + len])
}

/// Writes `query` to the terminal and reads until DA1's reply, or for a
/// second at most, as over a slow SSH link.
#[cfg(unix)]
fn ask(query: &str) -> Option<Vec<u8>> {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let mut tty = terminal_trx::terminal().ok()?;
    if !tty.has_connected_stdio_stream() {
        return None;
    }
    let mut lock = tty.lock();
    let mut raw = lock.enable_raw_mode().ok()?;
    raw.write_all(query.as_bytes()).ok()?;
    raw.flush().ok()?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut reply = Vec::new();
    let mut chunk = [0u8; 256];
    while da1(&reply).is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let timeout = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        let ready = {
            let mut fds = [PollFd::new(&raw, PollFlags::IN)];
            poll(&mut fds, Some(&timeout))
        };
        match ready {
            Ok(0) => break,
            Ok(_) => match raw.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => reply.extend_from_slice(&chunk[..n]),
            },
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => break,
        }
    }
    Some(reply)
}

#[cfg(not(unix))]
fn ask(_query: &str) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query_for(vars: &[(&str, &str)]) -> String {
        query(&|name: &str| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    #[test]
    fn rex_answers_every_query() {
        // As Rex 0.1.0 answered, byte for byte.
        let reply = b"\x1bP>|rex 0.1.0-snapshot.2714\x1b\\\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\\x1b_Gi=7501;OK\x1b\\\x1b[?62;22c";
        let caps = parse(reply);
        assert_eq!(caps.version.as_deref(), Some("rex 0.1.0-snapshot.2714"));
        assert_eq!(caps.name().as_deref(), Some("rex"));
        assert!(caps.status);
        assert!(caps.graphics);
    }

    #[test]
    fn a_terminal_that_answers_only_da1_has_none() {
        assert_eq!(parse(b"\x1b[?1;2c"), Caps::default());
        assert_eq!(parse(b""), Caps::default());
    }

    #[test]
    fn replies_after_da1_and_refusals_count_for_nothing() {
        let late = parse(b"\x1b[?62c\x1b]7501;?\x1b\\");
        assert!(!late.status);
        let refused = parse(b"\x1b_Gi=7501;ENOTSUPPORTED:no\x1b\\\x1b[?62c");
        assert!(!refused.graphics);
        let kitty = parse(b"\x1bP>|kitty(0.44.0)\x1b\\\x1b_Gi=7501;OK\x1b\\\x1b[?62;c");
        assert_eq!(kitty.name().as_deref(), Some("kitty"));
        assert!(kitty.graphics && !kitty.status && kitty.placeholders());
        let wezterm =
            parse(b"\x1bP>|WezTerm 20240203-110809-5046fc22\x1b\\\x1b_Gi=7501;OK\x1b\\\x1b[?62c");
        assert!(wezterm.graphics && !wezterm.placeholders());
    }

    #[test]
    fn multiplexers_are_not_asked_for_graphics_and_dumb_terminals_nothing() {
        let plain = query_for(&[("TERM", "xterm-ghostty")]);
        assert!(plain.contains("\x1b_G") && plain.ends_with("\x1b[c"));
        let tmux = query_for(&[("TERM", "tmux-256color"), ("TMUX", "/tmp/t,1,0")]);
        assert!(!tmux.contains("\x1b_G") && tmux.contains("7501;?"));
        assert!(!query_for(&[("TERM", "screen")]).contains("\x1b_G"));
        assert_eq!(query_for(&[("TERM", "dumb")]), "");
        assert_eq!(query_for(&[]), "");
    }
}
