//! Which account made each of Claude's advisor calls.
//!
//! Claude seals an advisor's result to the account that made the call and
//! refuses it from any other, so a conversation that moves to another
//! account would carry the old account's results there and be refused;
//! Claude Code then drops every advisor result in the conversation, the new
//! account's too. Knowing who made each call, slopmax leaves behind only
//! the results the new account cannot read, and keeps the ones it made.

use std::collections::{HashMap, VecDeque};

#[derive(Debug, Default)]
pub struct Advisors {
    owners: HashMap<String, String>,
    order: VecDeque<String>,
    /// How many of the calls remembered each account made, so a request
    /// whose account made them all (or with none remembered, the usual
    /// case) skips looking through its conversation.
    made: HashMap<String, usize>,
}

impl Advisors {
    /// Calls remembered at most; the oldest go first. One forgotten is sent
    /// as is, and if Claude refuses it the request goes again without any.
    const MAX: usize = 8192;

    /// Records that `account` made the advisor call `call`.
    pub fn remember(&mut self, call: String, account: &str) {
        if self.owners.contains_key(&call) {
            return;
        }
        if self.owners.len() >= Self::MAX
            && let Some(oldest) = self.order.pop_front()
            && let Some(owner) = self.owners.remove(&oldest)
            && let Some(count) = self.made.get_mut(&owner)
        {
            *count -= 1;
            if *count == 0 {
                self.made.remove(&owner);
            }
        }
        self.order.push_back(call.clone());
        self.owners.insert(call, account.to_owned());
        *self.made.entry(account.to_owned()).or_default() += 1;
    }

    /// Whether another account than `account` made any call remembered:
    /// when none did, `account` can read every result.
    pub fn others_made(&self, account: &str) -> bool {
        self.owners.len() > self.made.get(account).copied().unwrap_or(0)
    }

    /// Whether `account` can read the result of the advisor call `call`: it
    /// made the call, or slopmax did not see who did.
    pub fn readable(&self, call: &str, account: &str) -> bool {
        self.owners.get(call).is_none_or(|owner| owner == account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_belong_to_the_account_that_made_them() {
        let mut advisors = Advisors::default();
        advisors.remember("s1".into(), "claude-a");
        // A later sighting of the same call does not change its maker.
        advisors.remember("s1".into(), "claude-b");
        assert!(advisors.readable("s1", "claude-a"));
        assert!(!advisors.readable("s1", "claude-b"));
        assert!(advisors.readable("unseen", "claude-b"));
        assert!(advisors.others_made("claude-b"));
        assert!(!advisors.others_made("claude-a"));
        assert!(!Advisors::default().others_made("claude-a"));
    }

    #[test]
    fn the_oldest_calls_are_forgotten_first() {
        let mut advisors = Advisors::default();
        for i in 0..=Advisors::MAX {
            advisors.remember(format!("s{i}"), "claude-a");
        }
        assert_eq!(advisors.owners.len(), Advisors::MAX);
        assert!(advisors.readable("s0", "claude-b"));
        assert!(!advisors.readable("s1", "claude-b"));
        assert_eq!(advisors.made["claude-a"], Advisors::MAX);
        advisors.remember("t".into(), "claude-b");
        assert_eq!(advisors.made["claude-a"], Advisors::MAX - 1);
        assert!(advisors.others_made("claude-a"));
    }
}
