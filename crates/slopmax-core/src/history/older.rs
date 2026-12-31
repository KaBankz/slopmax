//! The ledger's days before the month [`Kept`](super::index::Kept) holds
//! by the hour, a day each, for the ranges that go
//! back further.
//!
//! Read the first time such a range is asked for, and then a day more as each
//! day leaves the kept month, so a page left open on it does not read the
//! whole ledger again. These days are over and written: nothing here waits
//! on the requests under way, or holds them up.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use super::index::{Span, cell, day_of, hour_of};
use super::{date_of, midnight_of};
use crate::ledger::{self, Entry};
use crate::time::{SignedDuration, Timestamp};
use crate::waste;

/// Days before the kept month whose speeds stay by day: the rest of a
/// 90-day range, and two to spare.
const SPEEDS_BY_DAY: i64 = 62;

#[derive(Debug, Default)]
pub(super) struct Older {
    /// The local day after the last held: every day before it is here.
    /// `None` until read.
    upto: Option<i64>,
    /// By local day, those with requests. The speeds of days no range but all
    /// time covers are in `all` instead.
    pub(super) days: BTreeMap<i64, Span>,
    /// Those days' speeds together.
    pub(super) all: Span,
    /// The windows that reset in those days.
    pub(super) lapses: Vec<waste::Record>,
    names: HashSet<Arc<str>>,
}

impl Older {
    /// The first local day not held here.
    pub(super) fn upto(&self) -> i64 {
        self.upto.unwrap_or(i64::MIN)
    }

    /// Reads the days before `upto` it does not hold yet from the ledger in
    /// `usage`, and the windows that reset in them, from there and from the
    /// older file `windows`. A line at a time, so a long ledger is never in
    /// memory whole.
    pub(super) fn read_to(&mut self, usage: &Path, windows: &Path, upto: i64) {
        let held = self.upto();
        if held >= upto {
            return;
        }
        let day = |at: Timestamp| day_of(hour_of(at));
        let new = |at: Timestamp| (held..upto).contains(&day(at));
        // A day's margin either side: the days are told by their local
        // hours, below.
        let margin = SignedDuration::from_hours(24);
        let from = match self.upto {
            Some(day) => midnight_of(day) - margin,
            None => Timestamp::UNIX_EPOCH,
        };
        let mut lapses = waste::read(windows, from);
        ledger::lines_between(usage, from, midnight_of(upto) + margin, |line| {
            if line.starts_with("{\"window\"") {
                lapses.extend(
                    serde_json::from_str::<waste::Line>(line)
                        .ok()
                        .map(|line| line.window),
                );
                return;
            }
            let Ok(entry) = serde_json::from_str::<Entry>(line) else {
                return;
            };
            if !new(entry.at) || (!entry.answered() && !entry.failed()) {
                return;
            }
            let cell = cell(&mut self.names, &entry);
            let span = self.days.entry(day(entry.at)).or_default();
            span.count(cell, &entry);
        });
        lapses.retain(|r| new(r.ended_at));
        self.lapses.append(&mut lapses);
        for (_, span) in self.days.range_mut(..upto - SPEEDS_BY_DAY) {
            self.all.take_speeds(span);
        }
        self.upto = Some(upto);
    }
}

/// The date of local day `day`, `2026-11-15`.
pub(super) fn iso(day: i64) -> String {
    let (y, m, d) = date_of(day);
    format!("{y:04}-{m:02}-{d:02}")
}
