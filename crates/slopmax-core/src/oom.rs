//! Where the proxy stands when Linux runs out of memory. The kernel kills
//! the process with the highest score: its share of memory plus its
//! `oom_score_adj`, thousandths of the machine's memory. systemd starts a
//! user's services at 200, which counts a proxy of a few megabytes as a
//! fifth of the machine, killed before the agents that filled it, and with
//! it every agent's stream.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where the kernel keeps a process's `oom_score_adj`. Only Linux has it:
/// elsewhere nothing here does anything.
const FILE: &str = "/proc/self/oom_score_adj";
/// Nearly last to be killed. Not -1000, which the kernel never kills: a
/// proxy that itself ran away with the memory should still go.
const PROTECTED: i32 = -900;
/// Where systemd starts a user's services.
const ORDINARY: i32 = 200;

/// Whether this process asked to be spared.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Has the kernel spare this process as far as it may ask. Without root
/// that is no lower than root last set it or an ancestor: 100 under an
/// ordinary systemd user manager, -900 where the machine's owner protected
/// that, 0 from most shells. The kernel refuses anything lower, so each is
/// tried in turn.
pub fn protect() {
    ASKED.store(true, Ordering::Relaxed);
    for score in [PROTECTED, 0, 100] {
        if current().is_none_or(|now| now <= score)
            || std::fs::write(FILE, score.to_string()).is_ok()
        {
            return;
        }
    }
}

fn current() -> Option<i32> {
    std::fs::read_to_string(FILE).ok()?.trim().parse().ok()
}

/// Runs `program` without the protection this process asked for, which a
/// child inherits: a browser or a notify command is not the proxy, and may
/// be what fills the memory. A shell gives it up before it becomes
/// `program`, so nothing `program` starts can have it.
pub fn unprotected(program: &str) -> Command {
    if !ASKED.load(Ordering::Relaxed)
        || current().is_none_or(|now| now >= ORDINARY)
        // Left to fail as it would without the shell.
        || slopmax_common::which(program).is_none()
    {
        return Command::new(program);
    }
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(format!(
        "{{ echo {ORDINARY} >{FILE}; }} 2>/dev/null; exec \"$0\" \"$@\""
    ));
    shell.arg(program);
    shell
}
