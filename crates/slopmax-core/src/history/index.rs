//! The ledger summed by local hour, which a [`History`] is read from
//! without going back to the ledger: each hour holds, for each account,
//! model and agent, what was answered and what failed, the agents'
//! conversations, and how soon answers began and how fast they came.
//!
//! The daemon keeps one for the last month ([`Kept`]): built on a blocking
//! thread the first time a history is asked for, and added to as each
//! request settles, so `/history` reads no file after that. Longer
//! ranges take the days before that month from [`Older`], read when one is
//! first asked for.
//!
//! Waits and speeds are counted in [`Hist`] bins, exact below 1,024 and
//! within 0.1% above, so an hour holds a few hundred numbers however busy
//! it was; a median read from them is within 0.1% of the exact one.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use slopmax_api::ledger::Grain;

use super::daily::Days;
use super::older::Older;
use super::{
    Bucket, History, Part, Prices, Range, Speed, WARMUP, agent, cached, grain_over, label, ranked,
    slot_of, speed, tokens,
};
use crate::ledger::Entry;
use crate::pricing::{self, Price, Pricing};
use crate::provider::ProviderId;
use crate::summary::{self, Totals};
use crate::time::Timestamp;

/// Local days an index the daemon keeps holds: the longest range, and the
/// day it began on.
const KEPT_DAYS: i64 = 31;

/// What one span's requests to one account, of one model, from one agent
/// came to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Cell {
    provider: ProviderId,
    /// The account's id; empty for a failure that reached none.
    account: Arc<str>,
    model: Option<Arc<str>>,
    agent: Option<Arc<str>>,
    /// The machine that sent them, when another than this one did.
    machine: Option<Arc<str>>,
    /// Whether these requests' prompts were long enough for the model's
    /// long-prompt prices, which each request pays on its own.
    long: bool,
}

#[derive(Debug, Clone, Default)]
struct Sums {
    /// Answers, and what they moved.
    answered: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    failed: u64,
    /// Answers that needed another account, and what they moved.
    rescued: u64,
    rescued_moved: Moved,
}

/// The tokens some answers moved.
#[derive(Debug, Clone, Copy, Default)]
struct Moved {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Moved {
    fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    fn cost(&self, price: Option<Price>) -> f64 {
        price.map_or(0., |p| {
            p.cost(self.input, self.output, self.cache_read, self.cache_write)
        })
    }
}

impl Sums {
    fn merge(&mut self, other: &Sums) {
        self.answered += other.answered;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.failed += other.failed;
        self.rescued += other.rescued;
        let (mine, theirs) = (&mut self.rescued_moved, other.rescued_moved);
        mine.input += theirs.input;
        mine.output += theirs.output;
        mine.cache_read += theirs.cache_read;
        mine.cache_write += theirs.cache_write;
    }

    fn moved(&self) -> Moved {
        Moved {
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
        }
    }

    /// As a ledger summary counts them, at `price` when the model has one.
    fn totals(&self, price: Option<Price>) -> Totals {
        let mut totals = Totals {
            requests: self.answered,
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
            failed: self.failed,
            ..Totals::default()
        };
        if self.answered > 0 {
            match price {
                Some(p) => {
                    totals.cost =
                        p.cost(self.input, self.output, self.cache_read, self.cache_write);
                }
                None => totals.unpriced = self.answered,
            }
        }
        totals
    }
}

/// A local hour, or a whole day rolled up from its hours.
#[derive(Debug, Clone, Default)]
pub(super) struct Span {
    cells: Vec<(Cell, Sums)>,
    /// The agents' conversations answered in it, hashed, sorted, each once.
    sessions: Vec<u64>,
    /// The agents' answers by the hour of the day, warmups aside.
    work: [u64; 24],
    /// Milliseconds to the first byte of each answer.
    waits: Hist,
    /// Each model's output tokens a second, in thousandths, once each
    /// answer began.
    speeds: Vec<(Model, Hist)>,
    /// When its first request arrived, and when its last one ended: the
    /// stretch of the ledger its lines were written in.
    first: Option<Timestamp>,
    settled: Option<Timestamp>,
}

/// A model as the history lists it, with the provider that served it.
type Model = (Option<Arc<str>>, ProviderId);

impl Span {
    fn sums(&mut self, cell: &Cell) -> &mut Sums {
        let i = match self.cells.iter().position(|(c, _)| c == cell) {
            Some(i) => i,
            None => {
                self.cells.push((cell.clone(), Sums::default()));
                self.cells.len() - 1
            }
        };
        &mut self.cells[i].1
    }

    fn merge(&mut self, other: &Span) {
        for (cell, sums) in &other.cells {
            self.sums(cell).merge(sums);
        }
        self.sessions = union(&self.sessions, &other.sessions);
        for (mine, theirs) in self.work.iter_mut().zip(other.work) {
            *mine += theirs;
        }
        self.waits.merge(&other.waits);
        for (model, hist) in &other.speeds {
            self.speeds(model).merge(hist);
        }
        self.first = self.first.into_iter().chain(other.first).min();
        self.settled = self.settled.into_iter().chain(other.settled).max();
    }

    /// Counts `entry`, an answer or a failure, in its `cell`.
    pub(super) fn count(&mut self, cell: Cell, entry: &Entry) {
        let (answered, failed) = (entry.answered(), entry.failed());
        let settled = entry.at + crate::time::SignedDuration::from_millis(entry.ms as i64);
        self.first = Some(self.first.map_or(entry.at, |f| f.min(entry.at)));
        self.settled = Some(self.settled.map_or(settled, |s| s.max(settled)));
        if answered && entry.agent.as_deref() != Some(WARMUP) {
            self.work[hour_of(entry.at).rem_euclid(24) as usize] += 1;
        }
        if answered && let Some(session) = &entry.session {
            let mut hasher = DefaultHasher::new();
            session.hash(&mut hasher);
            let hashed = hasher.finish();
            if let Err(i) = self.sessions.binary_search(&hashed) {
                self.sessions.insert(i, hashed);
            }
        }
        if answered {
            if let Some(ms) = entry.first_byte_ms {
                self.waits.add(ms);
            }
            if let Some(speed) = speed(entry) {
                self.speeds(&(cell.model.clone(), cell.provider))
                    .add((speed * 1e3).round() as u64);
            }
        }
        let sums = self.sums(&cell);
        if failed {
            sums.failed += 1;
            return;
        }
        sums.answered += 1;
        sums.input += entry.input;
        sums.output += entry.output;
        sums.cache_read += entry.cache_read;
        sums.cache_write += entry.cache_write;
        if entry.attempts > 1 {
            sums.rescued += 1;
            let moved = &mut sums.rescued_moved;
            moved.input += entry.input;
            moved.output += entry.output;
            moved.cache_read += entry.cache_read;
            moved.cache_write += entry.cache_write;
        }
    }

    /// Moves `other`'s speeds into this one's.
    pub(super) fn take_speeds(&mut self, other: &mut Span) {
        for (model, hist) in std::mem::take(&mut other.speeds) {
            self.speeds(&model).merge(&hist);
        }
    }

    fn speeds(&mut self, model: &Model) -> &mut Hist {
        let i = match self.speeds.iter().position(|(m, _)| m == model) {
            Some(i) => i,
            None => {
                self.speeds.push((model.clone(), Hist::default()));
                self.speeds.len() - 1
            }
        };
        &mut self.speeds[i].1
    }
}

/// `name` as the cells hold it, once in `names`.
fn held(names: &mut HashSet<Arc<str>>, name: &str) -> Arc<str> {
    if let Some(held) = names.get(name) {
        return held.clone();
    }
    let held: Arc<str> = name.into();
    names.insert(held.clone());
    held
}

/// The cell `entry`, an answer or a failure, counts in.
pub(super) fn cell(names: &mut HashSet<Arc<str>>, entry: &Entry) -> Cell {
    Cell {
        provider: entry.provider,
        account: held(names, &entry.account),
        model: entry.model.as_deref().map(|m| held(names, m)),
        agent: entry.agent.as_deref().map(|a| held(names, a)),
        machine: entry.machine.as_deref().map(|m| held(names, m)),
        long: entry.answered()
            && entry.model.as_deref().is_some_and(|m| {
                pricing::is_long(m, entry.input + entry.cache_read + entry.cache_write)
            }),
    }
}

/// Two sorted lists of distinct values as one.
fn union(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                (i, j) = (i + 1, j + 1);
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// Values counted by bin: exact below 1,024, and above it to ten
/// significant bits, which is within 0.1%. Sorted by bin.
#[derive(Debug, Clone, Default)]
pub(super) struct Hist(Vec<(u32, u32)>);

impl Hist {
    fn bin(value: u64) -> u32 {
        if value < 1024 {
            return value as u32;
        }
        let shift = 54 - value.leading_zeros();
        (shift << 10) | (value >> shift) as u32
    }

    fn value(bin: u32) -> u64 {
        u64::from(bin & 1023) << (bin >> 10)
    }

    fn add(&mut self, value: u64) {
        let bin = Self::bin(value);
        match self.0.binary_search_by_key(&bin, |(b, _)| *b) {
            Ok(i) => self.0[i].1 += 1,
            Err(i) => self.0.insert(i, (bin, 1)),
        }
    }

    fn merge(&mut self, other: &Hist) {
        if other.0.is_empty() {
            return;
        }
        let (a, b) = (&self.0, &other.0);
        let mut out = Vec::with_capacity(a.len() + b.len());
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            match a[i].0.cmp(&b[j].0) {
                std::cmp::Ordering::Less => {
                    out.push(a[i]);
                    i += 1;
                }
                std::cmp::Ordering::Greater => {
                    out.push(b[j]);
                    j += 1;
                }
                std::cmp::Ordering::Equal => {
                    out.push((a[i].0, a[i].1 + b[j].1));
                    (i, j) = (i + 1, j + 1);
                }
            }
        }
        out.extend_from_slice(&a[i..]);
        out.extend_from_slice(&b[j..]);
        self.0 = out;
    }
}

/// A hasher for the few short keys a history groups by (names, models,
/// providers): a multiply for each eight bytes, a fraction of what the
/// default hasher's rounds cost.
#[derive(Default, Clone, Copy)]
struct Mix(u64);

impl Mix {
    fn add(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(last));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
}

type Fast = std::hash::BuildHasherDefault<Mix>;

/// Percentiles `ps` of what `hists` counted together, each as the sorted
/// values' element at `len * p / 100` would be. One list is read as it is;
/// several are counted in one array by bin, from the lowest any holds to
/// the highest, as each is sorted and its ends bound it.
fn percentiles<const N: usize>(hists: &[&Hist], ps: [u64; N]) -> [Option<u64>; N] {
    let [one] = hists else {
        let low = hists.iter().filter_map(|h| h.0.first()).map(|b| b.0).min();
        let high = hists.iter().filter_map(|h| h.0.last()).map(|b| b.0).max();
        let Some((low, high)) = low.zip(high) else {
            return [None; N];
        };
        let mut counts = vec![0u64; (high - low) as usize + 1];
        for hist in hists {
            for &(bin, n) in &hist.0 {
                counts[(bin - low) as usize] += u64::from(n);
            }
        }
        let bins = counts.iter().enumerate().map(|(i, &n)| (low + i as u32, n));
        return ranks(bins, ps);
    };
    ranks(one.0.iter().map(|&(bin, n)| (bin, u64::from(n))), ps)
}

/// Percentiles `ps` of the values `bins` counted, by bin in order.
fn ranks<const N: usize>(
    bins: impl Iterator<Item = (u32, u64)> + Clone,
    ps: [u64; N],
) -> [Option<u64>; N] {
    let count: u64 = bins.clone().map(|(_, n)| n).sum();
    ps.map(|p| {
        if count == 0 {
            return None;
        }
        let rank = (count * p / 100).min(count - 1);
        let mut seen = 0;
        bins.clone().find_map(|(bin, n)| {
            seen += n;
            (seen > rank).then(|| Hist::value(bin))
        })
    })
}

/// The conversations in sorted lists of distinct values, each counted once:
/// the longest list as it is, and what the others hold that it does not.
fn distinct(lists: &[&[u64]]) -> u64 {
    let Some(longest) = (0..lists.len()).max_by_key(|&i| lists[i].len()) else {
        return 0;
    };
    let rest = lists
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != longest)
        .fold(Vec::new(), |all, (_, list)| union(&all, list));
    let most = lists[longest];
    let more = rest.iter().filter(|s| most.binary_search(s).is_err());
    (most.len() + more.count()) as u64
}

/// The ledger by local hour, with the days before today rolled up as they
/// are first read.
#[derive(Debug, Default)]
pub struct Index {
    /// By local hour: hours since the epoch on this machine's clock.
    hours: BTreeMap<i64, Span>,
    /// Days before today, by local day, rolled up from their hours.
    days: HashMap<i64, Span>,
    /// What each range's days before today came to together, by the
    /// range, its first day and today.
    pasts: HashMap<(Range, i64, i64), Past>,
    /// Each name once, shared by the cells that use it.
    names: HashSet<Arc<str>>,
}

/// A range's days before today: their conversations, waits and speeds as
/// one span, and each day's median and 95th percentile wait, which every
/// read of the range would otherwise work out again. Made the first time
/// the range is read on a day, and dropped when a late answer changes one
/// of its days.
#[derive(Debug, Default)]
struct Past {
    all: Span,
    first_byte: Vec<Option<(u64, u64)>>,
}

/// The first hour an index the daemon keeps holds at `now`, in part.
fn kept_from(now: Timestamp) -> i64 {
    hour_of(now) - 24 * KEPT_DAYS
}

/// The first local day `older` does not hold.
fn held_to(older: Option<&Older>) -> i64 {
    older.map_or(i64::MIN, Older::upto)
}

/// An instant's local hour, counted from the epoch.
pub(crate) fn hour_of(at: Timestamp) -> i64 {
    (at.as_second() + at.local_offset().as_secs()).div_euclid(3_600)
}

pub(super) fn day_of(hour: i64) -> i64 {
    hour.div_euclid(24)
}

impl Index {
    /// An index of `entries`.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Self {
        let mut index = Self::default();
        for entry in entries {
            index.add(entry);
        }
        index
    }

    /// Counts `entry`: an answer or a failure. An agent's housekeeping, which
    /// moved no tokens, counts in no total and is left out.
    pub fn add(&mut self, entry: &Entry) {
        if !entry.answered() && !entry.failed() {
            return;
        }
        let cell = cell(&mut self.names, entry);
        let hour = hour_of(entry.at);
        // A late answer changes a day already rolled up, and what the
        // days before today came to.
        if self.days.remove(&day_of(hour)).is_some() {
            self.pasts.clear();
        }
        self.hours.entry(hour).or_default().count(cell, entry);
    }

    /// What the requests from `since` on that `query` takes came to, what
    /// they can be filtered by, and the hours that hold them, for the
    /// Requests page: counted here, so no line is read for them. `since`
    /// starts a local hour (the ranges start at midnight): the index holds
    /// whole hours.
    pub fn requests(
        &self,
        query: &crate::browse::Query,
        since: Timestamp,
        prices: &BTreeMap<String, pricing::Custom>,
    ) -> crate::browse::Tally {
        use slopmax_api::ledger::{RequestOutcome, Sender};
        let mut tally = crate::browse::Tally::default();
        let mut priced: HashMap<Arc<str>, Option<Pricing>, Fast> = HashMap::default();
        let (mut accounts, mut models) = (BTreeSet::new(), BTreeSet::new());
        let mut agents = [false; Sender::ALL.len()];
        for (&hour, span) in self.hours.range(hour_of(since)..).rev() {
            let mut matched = 0;
            for (cell, sums) in &span.cells {
                let sender = cell.agent.as_deref().and_then(crate::api::sender);
                if !cell.account.is_empty() {
                    accounts.insert(cell.account.clone());
                }
                if let Some(model) = &cell.model {
                    models.insert(model.clone());
                }
                if let Some(i) = Sender::ALL.iter().position(|s| Some(*s) == sender) {
                    agents[i] = true;
                }
                if !query.takes_one(&cell.account, cell.model.as_deref(), sender) {
                    continue;
                }
                let (n, failed, rescued, moved) = match query.outcome {
                    RequestOutcome::All => (
                        sums.answered + sums.failed,
                        sums.failed,
                        sums.rescued,
                        sums.moved(),
                    ),
                    RequestOutcome::Answered => (sums.answered, 0, sums.rescued, sums.moved()),
                    RequestOutcome::Failed => (sums.failed, sums.failed, 0, Moved::default()),
                    RequestOutcome::Rescued => (sums.rescued, 0, sums.rescued, sums.rescued_moved),
                };
                if n == 0 {
                    continue;
                }
                matched += n;
                tally.failed += failed;
                tally.rescued += rescued;
                tally.tokens += moved.tokens();
                if moved.tokens() > 0 {
                    let price = cell.model.as_ref().and_then(|model| {
                        priced
                            .entry(model.clone())
                            .or_insert_with(|| pricing::price(model, prices))
                            .map(|p| p.tier(cell.long))
                    });
                    tally.cost += moved.cost(price);
                }
            }
            tally.matched += matched;
            if matched > 0
                && let (Some(first), Some(settled)) = (span.first, span.settled)
            {
                tally.hours.push(crate::browse::Hour {
                    hour,
                    matched,
                    first,
                    settled,
                });
            }
        }
        tally.facets = slopmax_api::ledger::RequestFacets {
            accounts: accounts.into_iter().map(|a| a.to_string()).collect(),
            models: models.into_iter().map(|m| m.to_string()).collect(),
            agents: Sender::ALL
                .into_iter()
                .zip(agents)
                .filter_map(|(s, seen)| seen.then_some(s))
                .collect(),
        };
        tally
    }

    /// What the requests from `since` on came to, grouped `by` day, model,
    /// account or machine, as [`summary::build`] counts them from the
    /// ledger: counted here, so no line is read. `since` starts a local
    /// hour (the ranges start at midnight): the index holds whole hours.
    /// `names` and `here` are as [`summary::build`] takes them.
    pub fn summary(
        &self,
        since: Timestamp,
        by: &str,
        prices: &BTreeMap<String, pricing::Custom>,
        names: &HashMap<String, String>,
        here: &str,
    ) -> summary::Summary {
        self.summary_with(None, since, by, prices, names, here)
    }

    /// As [`Index::summary`], with the days `older` holds taken from it.
    fn summary_with(
        &self,
        older: Option<&Older>,
        since: Timestamp,
        by: &str,
        prices: &BTreeMap<String, pricing::Custom>,
        names: &HashMap<String, String>,
        here: &str,
    ) -> summary::Summary {
        let from = hour_of(since);
        let spans = older
            .into_iter()
            .flat_map(|o| o.days.range(day_of(from)..))
            .map(|(&day, span)| (day, span))
            .chain(
                self.hours
                    .range(from.max(held_to(older).saturating_mul(24))..)
                    .map(|(&hour, span)| (day_of(hour), span)),
            );
        let mut priced: HashMap<Arc<str>, Option<Pricing>, Fast> = HashMap::default();
        let mut rows: BTreeMap<String, Totals> = BTreeMap::new();
        let mut total = Totals::default();
        let mut day = (i64::MIN, String::new());
        for (at, span) in spans {
            if by == "day" && day.0 != at {
                // The hour's local date, as a ledger summary dates each
                // request by its own local offset.
                day = (at, super::older::iso(at));
            }
            for (cell, sums) in &span.cells {
                let price = cell.model.as_ref().and_then(|model| {
                    priced
                        .entry(model.clone())
                        .or_insert_with(|| pricing::price(model, prices))
                        .map(|p| p.tier(cell.long))
                });
                let totals = sums.totals(price);
                let key: &str = match by {
                    "model" => cell.model.as_deref().unwrap_or("-"),
                    "machine" => cell.machine.as_deref().unwrap_or(here),
                    // Failures that reached no account: every one was limited.
                    "account" if cell.account.is_empty() => summary::NO_ACCOUNT,
                    "account" => names
                        .get(&*cell.account)
                        .map_or(&*cell.account, String::as_str),
                    _ => &day.1,
                };
                match rows.get_mut(key) {
                    Some(row) => row.merge(&totals),
                    None => {
                        rows.insert(key.to_owned(), totals.clone());
                    }
                }
                total.merge(&totals);
            }
        }
        summary::Summary {
            since,
            by: by.to_owned(),
            rows,
            total,
        }
    }

    /// Forgets the hours before `hour`, and the days they made.
    fn keep_from(&mut self, hour: i64) {
        self.hours = self.hours.split_off(&hour);
        self.days.retain(|&day, _| day >= day_of(hour));
        // A long range's days left before.
        self.pasts
            .retain(|&(range, first, _), _| range.is_long() || first >= day_of(hour));
    }

    /// What went through over `range` up to `now`. `names` gives accounts
    /// their display names.
    pub fn history(
        &mut self,
        range: Range,
        now: Timestamp,
        prices: &Prices,
        names: &HashMap<String, String>,
    ) -> History {
        self.history_with(None, range, now, prices, names)
    }

    /// As [`Index::history`], with the days `older` holds taken from it.
    fn history_with(
        &mut self,
        older: Option<&Older>,
        range: Range,
        now: Timestamp,
        prices: &Prices,
        names: &HashMap<String, String>,
    ) -> History {
        let last = hour_of(now);
        let today = day_of(last);
        // The days from here on are this index's own.
        let own = held_to(older);
        // The first day with a request from `day` on, or today without one.
        let used_from = |day: i64| {
            let first = older
                .and_then(|o| o.days.range(day..).next().map(|(&day, _)| day))
                .or_else(|| {
                    let mut hours = self.hours.range(own.max(day).saturating_mul(24)..);
                    hours.next().map(|(&hour, _)| day_of(hour))
                });
            first.map_or(today, |day| day.min(today))
        };
        let first = match range {
            Range::All => used_from(i64::MIN) * 24,
            _ => hour_of(summary::since(range.key(), now).unwrap_or(now)),
        };
        let first_day = day_of(first);
        let mut daily = range
            .is_long()
            .then(|| Days::over(used_from(first_day), today, prices.accounts));
        let grain = match range {
            Range::Today => Grain::Hour,
            Range::Week | Range::Month | Range::Quarter => Grain::Day,
            Range::All => grain_over(first_day, today),
        };
        let count = match range {
            Range::Today => (last - first + 1).max(0) as usize,
            Range::Week => 7,
            Range::Month => 30,
            Range::Quarter => 90,
            Range::All => slot_of(grain, first_day, today) + 1,
        };
        // Each bucket's spans: today's hours as they are, and each day
        // before today as one roll-up, made the first time it is read.
        for day in first_day.max(own)..today {
            if self.days.contains_key(&day) {
                continue;
            }
            let mut rolled = Span::default();
            for (_, hour) in self.hours.range(day * 24..(day + 1) * 24) {
                rolled.merge(hour);
            }
            self.days.insert(day, rolled);
        }
        // The days before today in the range, as one, for what is counted
        // across the whole range.
        let rolled = &self.days;
        let day_span = |day: i64| match older {
            Some(older) if day < own => older.days.get(&day),
            _ => rolled.get(&day),
        };
        let past = (range != Range::Today).then_some((range, first_day, today));
        if let Some(key) = past {
            self.pasts.retain(|&(_, _, to), _| to == today);
            if let std::collections::hash_map::Entry::Vacant(past) = self.pasts.entry(key) {
                let mut all = Span::default();
                let mut first_byte = Vec::new();
                if let Some(older) = older.filter(|_| range == Range::All) {
                    for (model, hist) in &older.all.speeds {
                        all.speeds(model).merge(hist);
                    }
                }
                for day in first_day..today {
                    let slot = slot_of(grain, first_day, day);
                    if slot >= count {
                        break;
                    }
                    let Some(span) = day_span(day) else {
                        first_byte.push(None);
                        continue;
                    };
                    all.sessions = union(&all.sessions, &span.sessions);
                    all.waits.merge(&span.waits);
                    for (model, hist) in &span.speeds {
                        all.speeds(model).merge(hist);
                    }
                    let [p50, p95] = percentiles(&[&span.waits], [50, 95]);
                    first_byte.push(p50.zip(p95));
                }
                past.insert(Past { all, first_byte });
            }
        }
        let past = past.map(|key| &self.pasts[&key]);
        let mut spans: Vec<(usize, i64, &Span)> = Vec::new();
        match range {
            Range::Today => spans.extend(
                self.hours
                    .range(first..=last)
                    .map(|(&h, span)| ((h - first) as usize, day_of(h), span)),
            ),
            _ => {
                let slot = |day| slot_of(grain, first_day, day);
                spans.extend(
                    (first_day..today).filter_map(|day| Some((slot(day), day, day_span(day)?))),
                );
                spans.extend(
                    self.hours
                        .range(today * 24..=last)
                        .map(|(_, span)| (slot(today), today, span)),
                );
            }
        }
        spans.retain(|(slot, _, _)| *slot < count);
        let providers: Vec<ProviderId> = ProviderId::ALL
            .into_iter()
            .filter(|p| {
                spans.iter().any(|(_, _, span)| {
                    span.cells
                        .iter()
                        .any(|(c, s)| c.provider == *p && s.answered > 0)
                })
            })
            .collect();

        let mut priced: HashMap<Arc<str>, Option<Pricing>, Fast> = HashMap::default();
        let mut price = |cell: &Cell| -> Option<Price> {
            let model = cell.model.as_ref()?;
            let pricing = priced
                .entry(model.clone())
                .or_insert_with(|| pricing::price(model, prices.models));
            pricing.map(|p| p.tier(cell.long))
        };

        struct Filling<'a> {
            totals: Totals,
            work: Totals,
            tokens: Vec<u64>,
            costs: Vec<f64>,
            rescued: u64,
            sessions: Vec<&'a [u64]>,
            waits: Vec<&'a Hist>,
            first_byte: Option<(u64, u64)>,
        }
        let mut buckets: Vec<Filling> = (0..count)
            .map(|_| Filling {
                totals: Totals::default(),
                work: Totals::default(),
                tokens: vec![0; providers.len()],
                costs: vec![0.; providers.len()],
                rescued: 0,
                sessions: Vec::new(),
                waits: Vec::new(),
                first_byte: None,
            })
            .collect();
        let mut total = Totals::default();
        let mut work = Totals::default();
        let (mut rescued, mut unplaced) = (0, 0);
        let mut billed = Totals::default();
        let mut cache_saved = 0.;
        let mut token_costs = slopmax_api::ledger::TokenCosts::default();
        // Across the range: the days before today as one, then today's
        // hours.
        let mut sessions: Vec<&[u64]> = Vec::new();
        let mut waits: Vec<&Hist> = Vec::new();
        let mut activity = [[0; 24]; 7];
        let mut models: HashMap<Model, Totals, Fast> = HashMap::default();
        let mut accounts: HashMap<(Arc<str>, ProviderId), Totals, Fast> = HashMap::default();
        let mut agents: BTreeMap<&'static str, Totals> = BTreeMap::new();
        let mut speeds: HashMap<Model, Vec<&Hist>, Fast> = HashMap::default();
        if let Some(past) = past {
            sessions.push(&past.all.sessions);
            waits.push(&past.all.waits);
            for (model, hist) in &past.all.speeds {
                speeds.entry(model.clone()).or_default().push(hist);
            }
        }

        for (slot, day, span) in spans {
            let bucket = &mut buckets[slot];
            bucket.sessions.push(&span.sessions);
            let weekday = (day + 3).rem_euclid(7) as usize;
            for (hour, n) in span.work.iter().enumerate() {
                activity[weekday][hour] += n;
            }
            if let Some(days) = &mut daily
                && span.work.iter().any(|n| *n > 0)
            {
                days.worked(day);
            }
            match past {
                // A bucket of days, each before today: its own waits.
                Some(_) if day < today && matches!(grain, Grain::Week | Grain::Month) => {
                    bucket.waits.push(&span.waits);
                }
                Some(past) if day < today => bucket.first_byte = past.first_byte[slot],
                _ => {
                    bucket.waits.push(&span.waits);
                    sessions.push(&span.sessions);
                    waits.push(&span.waits);
                    for (model, hist) in &span.speeds {
                        speeds.entry(model.clone()).or_default().push(hist);
                    }
                }
            }
            for (cell, sums) in &span.cells {
                let price = price(cell);
                let totals = sums.totals(price);
                bucket.totals.merge(&totals);
                total.merge(&totals);
                if cell.account.is_empty() {
                    unplaced += sums.failed;
                } else {
                    accounts
                        .entry((cell.account.clone(), cell.provider))
                        .or_default()
                        .merge(&totals);
                }
                if sums.answered == 0 {
                    continue;
                }
                let answers = Totals {
                    failed: 0,
                    ..totals
                };
                if !cell.provider.spec().is_subscription() {
                    billed.merge(&answers);
                }
                if let Some(days) = &mut daily {
                    days.answered(day, &cell.account, cell.provider, &answers);
                }
                if let Some(i) = providers.iter().position(|p| *p == cell.provider) {
                    bucket.tokens[i] += tokens(&answers);
                    bucket.costs[i] += answers.cost;
                }
                bucket.rescued += sums.rescued;
                rescued += sums.rescued;
                if let Some(price) = price {
                    // Each cell already has the right tier for its prompt
                    // length, including custom prices and long prompts.
                    token_costs.input += sums.input as f64 * price.input / 1e6;
                    token_costs.cache_read += sums.cache_read as f64 * price.cache_read / 1e6;
                    token_costs.cache_write += sums.cache_write as f64 * price.cache_write / 1e6;
                    token_costs.output += sums.output as f64 * price.output / 1e6;
                    cache_saved += sums.cache_read as f64 * (price.input - price.cache_read) / 1e6;
                }
                let key = (cell.model.clone(), cell.provider);
                if cell.agent.as_deref() != Some(WARMUP) {
                    bucket.work.merge(&answers);
                    work.merge(&answers);
                }
                models.entry(key).or_default().merge(&answers);
                agents
                    .entry(agent(cell.agent.as_deref()))
                    .or_default()
                    .merge(&answers);
            }
        }

        let buckets = buckets
            .into_iter()
            .enumerate()
            .map(|(i, b)| {
                let first_byte = b.first_byte.or_else(|| {
                    let [p50, p95] = percentiles(&b.waits, [50, 95]);
                    p50.zip(p95)
                });
                Bucket {
                    label: label(grain, first_day, i),
                    requests: b.totals.requests,
                    failed: b.totals.failed,
                    rescued: b.rescued,
                    sessions: distinct(&b.sessions),
                    cost: b.totals.cost,
                    cached: cached(&b.work),
                    first_byte,
                    tokens: b.tokens,
                    costs: b.costs,
                    unpriced: b.totals.unpriced,
                }
            })
            .collect();
        let mut agents: Vec<Part> = agents
            .into_iter()
            .map(|(name, totals)| Part { name, totals })
            .collect();
        agents.sort_by_key(|a| std::cmp::Reverse(tokens(&a.totals)));
        // By the names people read: an account by its display name, a
        // model that named none as `unknown`.
        let model_name =
            |model: Option<Arc<str>>| model.map_or_else(|| "unknown".to_owned(), |m| m.to_string());
        let mut by_speed: BTreeMap<(String, ProviderId), Vec<&Hist>> = BTreeMap::new();
        for ((model, provider), hists) in speeds {
            by_speed
                .entry((model_name(model), provider))
                .or_default()
                .extend(hists);
        }
        let mut speeds: Vec<Speed> = by_speed
            .into_iter()
            .filter_map(|((model, provider), hists)| {
                let [median] = percentiles(&hists, [50]);
                Some(Speed {
                    model,
                    provider,
                    tokens_per_second: median? as f64 / 1e3,
                })
            })
            .collect();
        speeds.sort_by(|a, b| b.tokens_per_second.total_cmp(&a.tokens_per_second));
        let mut by_model: BTreeMap<(String, ProviderId), Totals> = BTreeMap::new();
        for ((model, provider), totals) in models {
            by_model
                .entry((model_name(model), provider))
                .or_default()
                .merge(&totals);
        }
        // Match by stable ID before grouping display names. Include idle
        // subscriptions, since they still contribute to the current fee.
        let mut plans = Vec::new();
        if range == Range::Month || range.is_long() {
            for account in prices
                .accounts
                .iter()
                .filter(|a| a.provider.spec().is_subscription())
            {
                let key = (Arc::from(account.id.as_str()), account.provider);
                let totals = accounts
                    .get(&key)
                    .map(crate::api::totals)
                    .unwrap_or_default();
                let monthly_fee = account
                    .plan
                    .as_deref()
                    .and_then(|plan| pricing::plan_monthly(account.provider, plan, prices.plans));
                let joined = daily.as_mut().map(|days| days.pay(account, monthly_fee));
                plans.push(slopmax_api::ledger::PlanUsage {
                    name: account.name(),
                    provider: crate::api::provider(account.provider),
                    plan: account.plan.clone(),
                    monthly_fee,
                    fees: joined.as_ref().and_then(|j| j.fees),
                    since: joined.map(|j| j.since),
                    totals,
                });
            }
            plans.sort_by(|a, b| b.totals.cost.total_cmp(&a.totals.cost));
        }
        let mut by_account: BTreeMap<(String, ProviderId), Totals> = BTreeMap::new();
        for ((account, provider), totals) in accounts {
            let name = names
                .get(&*account)
                .cloned()
                .unwrap_or_else(|| account.to_string());
            by_account
                .entry((name, provider))
                .or_default()
                .merge(&totals);
        }
        let [first_byte] = percentiles(&waits, [50]);
        History {
            range,
            grain,
            buckets,
            providers,
            monthly: match range {
                Range::Week => Some(total.cost * 30. / 7.),
                _ => None,
            },
            total,
            rescued,
            unplaced,
            billed: billed.cost,
            plans,
            token_costs,
            left: crate::waste::Left::default(),
            cache_saved,
            cached: cached(&work),
            sessions: distinct(&sessions),
            first_byte,
            previous: None,
            activity,
            models: ranked(by_model),
            accounts: ranked(by_account),
            agents,
            speeds,
            daily: daily.map(|days| days.finish(range == Range::All)),
        }
    }
}

/// The index the daemon keeps of its own ledger, and of the windows that
/// reset: none until it is built (the daemon builds it as it starts), then
/// the last month's, kept current as requests settle.
///
/// A request that settles never waits on a page reading it: [`Kept::add`]
/// runs on the daemon's one runtime thread, under the ledger's lock, so
/// when a reader holds the index it leaves the entry in `pending` instead,
/// and whoever takes the index next counts it first.
#[derive(Debug, Default)]
pub struct Kept {
    stage: Mutex<Stage>,
    /// What settled while the index was held, oldest first. Held only to
    /// push or take, never across other work or another lock.
    pending: Mutex<Vec<Entry>>,
    /// Held through a build, so a second caller waits for the first's
    /// rather than reading the ledger again.
    building: Mutex<()>,
    /// The days before the kept month, once a long range is asked for. Taken
    /// before `stage`, and never by a request that settles.
    older: Mutex<Older>,
}

#[derive(Debug, Default)]
enum Stage {
    /// Not asked for yet: nothing kept.
    #[default]
    Cold,
    /// Reading the ledger: what settles meanwhile waits here, and the
    /// windows that reset.
    Building(Vec<Entry>, Vec<crate::waste::Record>),
    Ready(Box<Ready>),
}

#[derive(Debug)]
struct Ready {
    index: Index,
    lapses: Vec<crate::waste::Record>,
}

impl Stage {
    fn add(&mut self, entry: &Entry) {
        match self {
            Stage::Cold => {}
            Stage::Building(waiting, _) => waiting.push(entry.clone()),
            Stage::Ready(ready) => ready.index.add(entry),
        }
    }
}

impl Kept {
    /// The days before the kept month, as of `now`: those that left it
    /// since they were last asked for are read from the ledger. Blocks,
    /// the first time for as long as the whole ledger takes to read; only
    /// what asks for a long range waits for it.
    fn older(
        &self,
        usage: &Path,
        windows: &Path,
        now: Timestamp,
    ) -> std::sync::MutexGuard<'_, Older> {
        let mut older = self.older.lock().unwrap_or_else(|p| p.into_inner());
        // The kept month's first day is there only in part.
        older.read_to(usage, windows, day_of(kept_from(now)) + 1);
        older
    }

    /// The index, with what settled while it was held counted first.
    fn stage(&self) -> std::sync::MutexGuard<'_, Stage> {
        let mut stage = self.stage.lock().unwrap_or_else(|p| p.into_inner());
        self.catch_up(&mut stage);
        stage
    }

    /// Counts what [`Kept::add`] left pending, oldest first. Each entry is
    /// taken out once, so it is counted once.
    fn catch_up(&self, stage: &mut Stage) {
        let pending = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|p| p.into_inner()));
        for entry in &pending {
            stage.add(entry);
        }
    }

    /// Counts a request that settled, once the index is kept. Never waits
    /// for the index: while a reader holds it the entry is left pending,
    /// for the next to take it. Called under the ledger's lock, as
    /// [`Ledger::record_then`](crate::ledger::Ledger::record_then) runs
    /// it, so it and a build's start agree on which entries the build
    /// reads.
    pub fn add(&self, entry: &Entry) {
        match self.stage.try_lock() {
            Ok(mut stage) => {
                self.catch_up(&mut stage);
                stage.add(entry);
            }
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let mut stage = p.into_inner();
                self.catch_up(&mut stage);
                stage.add(entry);
            }
            Err(std::sync::TryLockError::WouldBlock) => self
                .pending
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(entry.clone()),
        }
    }

    /// Counts windows that reset, once the index is kept. One the build
    /// also reads counts once, as every window does.
    pub fn lapsed(&self, records: &[crate::waste::Record]) {
        match &mut *self.stage() {
            Stage::Cold => {}
            Stage::Building(_, lapses) => lapses.extend_from_slice(records),
            Stage::Ready(ready) => ready.lapses.extend_from_slice(records),
        }
    }

    /// Forgets the index when `stale` says the ledger holds what it lacks
    /// (another process, a daemon this one took over from, wrote to it),
    /// for the next reader to read the ledger again. Readers asking at
    /// once wait for each other, so none passes with the index stale while
    /// another forgets it; and for a build under way. Blocks: for a
    /// blocking thread.
    pub fn forget_if(&self, stale: impl FnOnce() -> bool) {
        let _one = self.building.lock().unwrap_or_else(|p| p.into_inner());
        if stale() {
            *self.stage() = Stage::Cold;
        }
    }

    /// Whether the index is kept already, so a history needs no file.
    pub fn is_ready(&self) -> bool {
        matches!(*self.stage(), Stage::Ready(_))
    }

    /// Reads the last month of the ledger in `usage`, up to the lengths
    /// `ledger.mark` gives, and the windows in `windows` that reset, into
    /// the index. Blocks: for a blocking thread, and while another caller
    /// builds it. `mark` runs under the ledger's lock and starts the build
    /// there, so each request lands either in what is read or in what
    /// waits, never both.
    pub fn build(
        &self,
        usage: &Path,
        windows: &Path,
        now: Timestamp,
        mark: impl FnOnce(&mut dyn FnMut()) -> Vec<(PathBuf, u64)>,
    ) {
        let _one = self.building.lock().unwrap_or_else(|p| p.into_inner());
        // Another caller built it while this one waited.
        if self.is_ready() {
            return;
        }
        let lengths = {
            let mut start = || {
                let mut stage = self.stage();
                if matches!(*stage, Stage::Cold) {
                    *stage = Stage::Building(Vec::new(), Vec::new());
                }
            };
            mark(&mut start)
        };
        if !matches!(*self.stage(), Stage::Building(..)) {
            return;
        }
        let from = now - crate::time::SignedDuration::from_hours(24 * KEPT_DAYS);
        let mut index = Index::default();
        for entry in crate::ledger::read_upto(usage, from, &lengths) {
            index.add(&entry);
        }
        let mut lapses = crate::waste::read_both(usage, windows, from);
        let mut stage = self.stage();
        if let Stage::Building(waiting, lapsed) = std::mem::take(&mut *stage) {
            for entry in &waiting {
                index.add(entry);
            }
            lapses.extend(lapsed);
            *stage = Stage::Ready(Box::new(Ready { index, lapses }));
        }
    }

    /// What the Requests page's `query` from `since` on came to, when the
    /// index is kept, and the ledger's lengths `mark` gave as it was
    /// counted: the rows within them are the ones counted. Else `None`,
    /// and [`Kept::build`] is due.
    ///
    /// The index is held from before `mark` until counted, so nothing
    /// settled after the mark is added meanwhile: it waits pending. Under
    /// `mark`, the ledger's lock, what settled before it is caught up. The
    /// count runs after, with the ledger free for requests to settle.
    ///
    /// The ledger's lock is taken here under the index's, the other way
    /// round from a build's start; a build reaches its start only before
    /// the index is kept, and this only after, so the two never meet.
    pub fn requests(
        &self,
        query: &crate::browse::Query,
        since: Timestamp,
        now: Timestamp,
        prices: &BTreeMap<String, pricing::Custom>,
        mark: impl FnOnce(&mut dyn FnMut()) -> Vec<(PathBuf, u64)>,
    ) -> Option<(crate::browse::Tally, Vec<(PathBuf, u64)>)> {
        let mut stage = self.stage();
        if !matches!(*stage, Stage::Ready(_)) {
            return None;
        }
        let lengths = mark(&mut || self.catch_up(&mut stage));
        let Stage::Ready(ready) = &mut *stage else {
            unreachable!("a kept index stays kept");
        };
        ready.index.keep_from(kept_from(now));
        Some((ready.index.requests(query, since, prices), lengths))
    }

    /// The history over `range`, when the index is kept; else `None`, and
    /// [`Kept::build`] is due. A long range takes the days before the kept
    /// month from the ledger in `usage` and the windows in `windows`.
    pub fn history(
        &self,
        usage: &Path,
        windows: &Path,
        range: Range,
        now: Timestamp,
        prices: &Prices,
        names: &HashMap<String, String>,
    ) -> Option<History> {
        let older = range.is_long().then(|| self.older(usage, windows, now));
        let older = older.as_deref();
        let mut stage = self.stage();
        let Stage::Ready(ready) = &mut *stage else {
            return None;
        };
        ready.index.keep_from(kept_from(now));
        let since = summary::since(range.key(), now).unwrap_or(now);
        ready.lapses.retain(|r| {
            r.ended_at >= now - crate::time::SignedDuration::from_hours(24 * KEPT_DAYS)
        });
        let mut history = ready.index.history_with(older, range, now, prices, names);
        let before = match range {
            Range::Today => Some(crate::time::SignedDuration::from_hours(24)),
            Range::Week => Some(crate::time::SignedDuration::from_hours(24 * 7)),
            Range::Month | Range::Quarter | Range::All => None,
        };
        if let Some(before) = before {
            let earlier = ready.index.history(range, now - before, prices, names);
            history.previous = Some(super::Previous {
                total: earlier.total,
                rescued: earlier.rescued,
                sessions: earlier.sessions,
            });
        }
        // A window kept both here and there counts once.
        let lapsed: Vec<crate::waste::Record> = crate::waste::once(
            older
                .into_iter()
                .flat_map(|o| &o.lapses)
                .chain(&ready.lapses)
                .filter(|r| r.ended_at >= since)
                .cloned()
                .collect(),
        );
        history.left = crate::waste::left(&lapsed, prices.plans, names);
        Some(history)
    }

    /// The usage from `since` on grouped `by` something, as
    /// [`Index::summary`] counts it, when the index is kept; else `None`:
    /// a build is due. Days before the kept month are read as for
    /// [`Kept::history`].
    #[allow(clippy::too_many_arguments)]
    pub fn summary(
        &self,
        usage: &Path,
        windows: &Path,
        since: Timestamp,
        now: Timestamp,
        by: &str,
        prices: &BTreeMap<String, pricing::Custom>,
        names: &HashMap<String, String>,
        here: &str,
    ) -> Option<summary::Summary> {
        let older = (!Self::holds(since, now)).then(|| self.older(usage, windows, now));
        let mut stage = self.stage();
        let Stage::Ready(ready) = &mut *stage else {
            return None;
        };
        ready.index.keep_from(kept_from(now));
        Some(
            ready
                .index
                .summary_with(older.as_deref(), since, by, prices, names, here),
        )
    }

    /// Whether the index, once kept, holds every request from `since` on:
    /// it keeps the last [`KEPT_DAYS`] days, the first of its hours only
    /// in part.
    fn holds(since: Timestamp, now: Timestamp) -> bool {
        hour_of(since) > kept_from(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bins_are_exact_below_1024_and_close_above() {
        for value in [0, 1, 512, 1023] {
            assert_eq!(Hist::value(Hist::bin(value)), value);
        }
        for value in [1024u64, 1500, 99_999, 100_000, 7_654_321, u64::MAX / 3] {
            let back = Hist::value(Hist::bin(value));
            assert!(back <= value, "{value} → {back}");
            assert!(
                (value - back) as f64 / value as f64 <= 1e-3,
                "{value} → {back}"
            );
        }
        // Bins sort as their values do.
        let mut last = 0;
        for value in (0..2_000_000u64).step_by(997) {
            let bin = Hist::bin(value);
            assert!(bin >= last);
            last = bin;
        }
    }

    #[test]
    fn percentiles_read_from_bins_as_from_sorted_values() {
        let mut hist = Hist::default();
        for value in 1..=100 {
            hist.add(value);
        }
        assert_eq!(percentiles(&[&hist], [50, 95]), [Some(51), Some(96)]);
        assert_eq!(percentiles(&[], [50]), [None]);
        assert_eq!(percentiles(&[&Hist::default()], [50]), [None]);
        // Merged lists count as one, and as the lists read together.
        let mut other = Hist::default();
        for value in [0, 51, 5_000, 7_654_321] {
            other.add(value);
        }
        let mut merged = hist.clone();
        merged.merge(&other);
        assert_eq!(merged.0.iter().find(|(b, _)| *b == 51).unwrap().1, 2);
        assert_eq!(merged.0.iter().map(|(_, n)| n).sum::<u32>(), 104);
        for ps in [[0, 1], [50, 95], [99, 100]] {
            let read = percentiles(&[&merged], ps);
            assert_eq!(percentiles(&[&hist, &other], ps), read);
            assert_eq!(percentiles(&[&other, &Hist::default(), &hist], ps), read);
        }
        assert_eq!(percentiles(&[&other, &hist], [100]), [Some(7_651_328)]);
    }

    #[test]
    fn conversations_count_once_across_spans() {
        assert_eq!(distinct(&[]), 0);
        assert_eq!(distinct(&[&[1, 5, 9]]), 3);
        assert_eq!(distinct(&[&[1, 5, 9], &[], &[2, 5, 10], &[9]]), 5);
        assert_eq!(distinct(&[&[3], &[1, 2, 3, 4], &[0, 4]]), 5);
    }

    #[test]
    fn what_is_kept_between_reads_answers_as_a_fresh_index_does() {
        let now = Timestamp::now();
        let entry = |hours_ago: i64, session: &str, wait: u64| Entry {
            at: now - crate::time::SignedDuration::from_hours(hours_ago),
            account: "claude-1".into(),
            provider: ProviderId::Claude,
            model: Some("claude-opus-5-5".into()),
            status: 200,
            input: 100,
            output: 300 + wait,
            cache_read: 1_000,
            cache_write: 10,
            ms: 9_000 + wait,
            first_byte_ms: Some(wait),
            attempts: 1,
            agent: Some("claude".into()),
            session: Some(session.into()),
            end: None,
            machine: None,
        };
        let early: Vec<Entry> = (0..40)
            .map(|i| entry(i * 13, &format!("s{}", i % 7), 300 + i as u64 * 41))
            .collect();
        // Late answers for days already read, one of them a new
        // conversation; then today's, one resuming an old conversation.
        let late = [
            entry(50, "new", 9_000),
            entry(24 * 9, "s1", 5),
            entry(0, "s3", 700),
            entry(0, "fresh", 800),
        ];
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        let read = |index: &mut Index, range| {
            let history = index.history(range, now, &prices, &HashMap::new());
            serde_json::to_string(&history).unwrap()
        };
        let mut kept = Index::of(&early);
        for range in Range::ALL {
            read(&mut kept, range);
        }
        for entry in &late {
            kept.add(entry);
        }
        let all: Vec<Entry> = early.iter().chain(&late).cloned().collect();
        for range in Range::ALL {
            let fresh = read(&mut Index::of(&all), range);
            assert_eq!(read(&mut kept, range), fresh, "{range:?}");
            // And again, from what the first read kept.
            assert_eq!(read(&mut kept, range), fresh, "{range:?}");
        }
    }

    #[test]
    fn a_build_asked_for_while_one_runs_waits_for_it_and_reads_nothing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;
        let dir = crate::testkit::temp_dir("kept-build");
        let (usage, windows) = (dir.join("usage"), dir.join("windows"));
        let now = Timestamp::now();
        let (kept, marks) = (Kept::default(), AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            // The daemon's build, held in the middle until the page asks.
            let (kept, marks, usage, windows) = (&kept, &marks, &usage, &windows);
            scope.spawn(move || {
                kept.build(usage, windows, now, |start| {
                    marks.fetch_add(1, Ordering::SeqCst);
                    start();
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Vec::new()
                });
            });
            started_rx.recv().unwrap();
            let page = scope.spawn(move || {
                kept.build(usage, windows, now, |start| {
                    marks.fetch_add(1, Ordering::SeqCst);
                    start();
                    Vec::new()
                });
                kept.is_ready()
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!page.is_finished(), "the page's build waits for the first");
            release_tx.send(()).unwrap();
            assert!(page.join().unwrap(), "and finds the index kept");
        });
        assert_eq!(marks.load(Ordering::SeqCst), 1, "the ledger is read once");
        // Built: asking again reads nothing.
        kept.build(&usage, &windows, now, |_| {
            marks.fetch_add(1, Ordering::SeqCst);
            Vec::new()
        });
        assert_eq!(marks.load(Ordering::SeqCst), 1);
    }

    fn settled(at: Timestamp, session: &str) -> Entry {
        Entry {
            at,
            account: "claude-1".into(),
            provider: ProviderId::Claude,
            model: Some("claude-opus-5-5".into()),
            status: 200,
            input: 100,
            output: 300,
            cache_read: 1_000,
            cache_write: 10,
            ms: 9_000,
            first_byte_ms: Some(400),
            attempts: 1,
            agent: Some("claude".into()),
            session: Some(session.into()),
            end: None,
            machine: None,
        }
    }

    /// A kept index, built from an empty ledger.
    fn kept_ready(now: Timestamp) -> (Kept, crate::testkit::TempDir) {
        let dir = crate::testkit::temp_dir("kept-pending");
        let kept = Kept::default();
        kept.build(&dir.join("usage"), &dir.join("windows"), now, |start| {
            start();
            Vec::new()
        });
        assert!(kept.is_ready());
        (kept, dir)
    }

    fn answered(kept: &Kept, now: Timestamp) -> u64 {
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        let none = Path::new("/nonexistent");
        kept.history(none, none, Range::Month, now, &prices, &HashMap::new())
            .unwrap()
            .total
            .requests
    }

    /// Runs `then` while another thread holds the index, as a page
    /// reading it does, and gives back how long `then` took.
    fn while_held(kept: &Kept, then: impl FnOnce()) -> std::time::Duration {
        use std::sync::mpsc;
        let (held_tx, held_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<std::time::Duration>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let _held = kept.stage.lock().unwrap();
                held_tx.send(()).unwrap();
                // Held until `then` returns, or for long enough to tell.
                let _ = done_rx.recv_timeout(std::time::Duration::from_secs(5));
            });
            held_rx.recv().unwrap();
            let started = std::time::Instant::now();
            then();
            let took = started.elapsed();
            let _ = done_tx.send(took);
            took
        })
    }

    #[test]
    fn a_request_that_settles_while_a_page_reads_waits_for_nothing() {
        let now = Timestamp::now();
        let (kept, _dir) = kept_ready(now);
        kept.add(&settled(now, "a"));
        let took = while_held(&kept, || {
            kept.add(&settled(now, "b"));
            kept.add(&settled(now, "c"));
        });
        assert!(
            took < std::time::Duration::from_secs(1),
            "add waited {took:?} for the reader"
        );
        assert_eq!(kept.pending.lock().unwrap().len(), 2, "left pending");
        // The next read counts them, and each once however often it reads.
        assert_eq!(answered(&kept, now), 3);
        assert!(kept.pending.lock().unwrap().is_empty());
        assert_eq!(answered(&kept, now), 3);
        // Pending ones are counted before the next that settles.
        while_held(&kept, || kept.add(&settled(now, "d")));
        kept.add(&settled(now, "e"));
        assert!(kept.pending.lock().unwrap().is_empty());
        assert_eq!(answered(&kept, now), 5);
    }

    #[test]
    fn what_settles_before_a_build_starts_is_left_to_the_build() {
        let now = Timestamp::now();
        let dir = crate::testkit::temp_dir("kept-cold");
        let kept = Kept::default();
        // Settled while the index was cold and held: the build reads it from
        // the ledger, up to the lengths its mark gives, so it is not counted
        // again from pending.
        while_held(&kept, || kept.add(&settled(now, "before")));
        assert_eq!(kept.pending.lock().unwrap().len(), 1);
        kept.build(&dir.join("usage"), &dir.join("windows"), now, |start| {
            start();
            Vec::new()
        });
        assert_eq!(answered(&kept, now), 0);
        // Settled after the build started: counted.
        kept.add(&settled(now, "after"));
        assert_eq!(answered(&kept, now), 1);
    }

    #[test]
    fn requests_count_what_settled_before_their_mark_and_nothing_after() {
        let now = Timestamp::now();
        let (kept, _dir) = kept_ready(now);
        let prices = BTreeMap::new();
        let query = crate::browse::Query::default();
        let since = now - crate::time::SignedDuration::from_hours(1);
        kept.add(&settled(now, "a"));
        while_held(&kept, || kept.add(&settled(now, "b")));
        let (tally, lengths) = kept
            .requests(&query, since, now, &prices, |start| {
                // What settled before the mark is caught up under it.
                start();
                // What settles after, while the count runs, waits pending.
                std::thread::scope(|scope| {
                    scope.spawn(|| kept.add(&settled(now, "late")));
                });
                vec![(PathBuf::from("ledger.jsonl"), 42)]
            })
            .unwrap();
        assert_eq!(tally.matched, 2);
        assert_eq!(lengths, vec![(PathBuf::from("ledger.jsonl"), 42)]);
        assert_eq!(kept.pending.lock().unwrap().len(), 1);
        let (tally, _) = kept
            .requests(&query, since, now, &prices, |start| {
                start();
                Vec::new()
            })
            .unwrap();
        assert_eq!(tally.matched, 3, "and the next count has it, once");
    }

    /// A daemon handed the proxy keeps an index while the one it took
    /// over from still records the answers it finishes: those went
    /// uncounted for as long as the index was kept. The ledger tells what
    /// another process wrote from what this one did, and the index,
    /// forgotten then, reads it.
    #[test]
    fn what_another_daemon_wrote_is_counted() {
        let now = Timestamp::now();
        let dir = crate::testkit::temp_dir("kept-forget");
        let usage = dir.join("usage");
        let (ours, theirs) = (
            crate::ledger::Ledger::at(usage.clone()),
            crate::ledger::Ledger::at(usage.clone()),
        );
        let kept = Kept::default();
        let build = || {
            kept.build(&usage, &dir.join("windows"), now, |start| ours.mark(start));
        };
        assert!(!ours.written_elsewhere(), "nothing known before a mark");
        theirs.record(&settled(now, "a"));
        build();
        assert_eq!(answered(&kept, now), 1);
        ours.record_then(&settled(now, "b"), |entry| kept.add(entry));
        assert!(!ours.written_elsewhere(), "its own answer");
        assert_eq!(answered(&kept, now), 2);
        theirs.record(&settled(now, "c"));
        assert_eq!(answered(&kept, now), 2, "not in the index");
        // A requests page marks the ledger too; that tells nothing away.
        ours.mark(&mut || {});
        kept.forget_if(|| ours.written_elsewhere());
        assert!(!kept.is_ready(), "the other daemon's answer");
        assert!(!ours.written_elsewhere(), "told once");
        build();
        assert_eq!(answered(&kept, now), 3);
    }

    #[test]
    fn requests_ask_for_a_build_before_the_index_is_kept() {
        let kept = Kept::default();
        let now = Timestamp::now();
        let mut marked = false;
        let counted = kept.requests(
            &crate::browse::Query::default(),
            now,
            now,
            &BTreeMap::new(),
            |_| {
                marked = true;
                Vec::new()
            },
        );
        assert!(counted.is_none());
        assert!(!marked, "the ledger is not marked for nothing");
    }

    #[test]
    fn usage_counted_here_is_the_ledgers_summary() {
        let now = Timestamp::now();
        let models = [
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "gpt-6-sol",
            "compat-model",
            "custom-model",
        ];
        // A month of answers, failures and housekeeping: from three
        // machines, to several accounts and models, some with prompts long
        // enough for the long-prompt prices.
        let entries: Vec<Entry> = (0..2_000i64)
            .map(|i| {
                let failed = i % 9 == 0;
                let chores = i % 23 == 0;
                Entry {
                    at: now - crate::time::SignedDuration::from_mins(i * 21 + i % 7),
                    account: match i % 6 {
                        0 if failed => String::new(),
                        0 | 1 => "claude-1".into(),
                        2 | 3 => "claude-2".into(),
                        _ => "codex-1".into(),
                    },
                    provider: match i % 6 {
                        0..=3 => ProviderId::Claude,
                        _ => ProviderId::Codex,
                    },
                    model: (i % 17 != 0).then(|| models[i as usize % models.len()].into()),
                    status: if failed { 429 } else { 200 },
                    input: if chores { 0 } else { 100 + i as u64 * 37 },
                    output: if chores { 0 } else { 300 + i as u64 % 1_000 },
                    cache_read: match (chores, i % 5) {
                        (true, _) => 0,
                        (_, 0) => 150_000,
                        _ => 1_000 * (i as u64 % 13),
                    },
                    cache_write: if chores { 0 } else { 10 },
                    ms: 9_000,
                    first_byte_ms: Some(400),
                    attempts: 1 + (i % 3) as u32,
                    agent: Some("claude".into()),
                    session: Some(format!("s{}", i % 40)),
                    end: None,
                    machine: match i % 4 {
                        1 => Some("mac".into()),
                        2 => Some("ci".into()),
                        _ => None,
                    },
                }
            })
            .collect();
        let prices = BTreeMap::from([(
            "custom-model".to_owned(),
            pricing::Custom {
                input: 1.5,
                output: 7.0,
                cache_read: None,
                cache_write: Some(2.0),
            },
        )]);
        let names = HashMap::from([("claude-1".to_owned(), "work".to_owned())]);
        let index = Index::of(&entries);
        for range in ["today", "7d", "30d"] {
            let since = summary::since(range, now).unwrap();
            let mut read = entries.clone();
            read.retain(|e| e.at >= since);
            read.sort_by_key(|e| e.at);
            for by in ["day", "model", "account", "machine"] {
                for here in [summary::HERE_LOCAL, summary::HERE_HUB] {
                    let counted = index.summary(since, by, &prices, &names, here);
                    let summed = summary::summarize(&read, since, by, &prices, &names, here);
                    let what = format!("{range} by {by} for {here}");
                    assert_eq!(counted.since, summed.since, "{what}");
                    assert_eq!(counted.by, summed.by, "{what}");
                    let keys = |s: &summary::Summary| s.rows.keys().cloned().collect::<Vec<_>>();
                    assert_eq!(keys(&counted), keys(&summed), "{what}");
                    let rows = counted.rows.values().zip(summed.rows.values());
                    for (a, b) in rows.chain([(&counted.total, &summed.total)]) {
                        let whole = |t: &Totals| {
                            let n = (t.requests, t.input, t.output, t.cache_read);
                            (n, t.cache_write, t.unpriced, t.failed)
                        };
                        assert_eq!(whole(a), whole(b), "{what}");
                        // Summed in another order: the same to far below a
                        // micro-dollar, the most an answer shows.
                        assert!((a.cost - b.cost).abs() < 1e-9, "{what}: {a:?} {b:?}");
                    }
                    assert!(summed.total.requests > 0 || range == "today", "{what}");
                }
            }
        }
    }

    /// Answers for the last `days` days, a few each, as a ledger holds them.
    fn long_ledger(now: Timestamp, days: i64) -> Vec<Entry> {
        (0..days * 3)
            .map(|i| Entry {
                at: now - crate::time::SignedDuration::from_mins(i * 8 * 60 + i % 50),
                account: format!("claude-{}", i % 2),
                provider: ProviderId::Claude,
                model: Some(["claude-opus-5-5", "claude-haiku-5-5"][i as usize % 2].into()),
                status: if i % 11 == 0 { 500 } else { 200 },
                input: 1_000 + i as u64,
                output: 300,
                cache_read: 50_000,
                cache_write: 10,
                ms: 9_000 + i as u64 * 7,
                first_byte_ms: Some(400 + i as u64 * 3),
                attempts: 1,
                agent: Some("claude".into()),
                session: Some(format!("s{}", i / 4)),
                end: None,
                machine: (i % 5 == 0).then(|| "mac".into()),
            })
            .collect()
    }

    /// A home whose ledger holds `entries`, and an index kept of it.
    fn kept_of(entries: &[Entry], now: Timestamp) -> (Kept, crate::testkit::TempDir) {
        let dir = crate::testkit::temp_dir("kept-long");
        let ledger = crate::ledger::Ledger::at(dir.join("usage"));
        for entry in entries.iter().rev() {
            ledger.record(entry);
        }
        let kept = Kept::default();
        kept.build(&dir.join("usage"), &dir.join("windows"), now, |start| {
            ledger.mark(start)
        });
        (kept, dir)
    }

    /// `history` with its dollars to a micro-dollar: days are summed in
    /// another order here and there.
    fn comparable(history: &History) -> serde_json::Value {
        fn round(value: &mut serde_json::Value) {
            use serde_json::Value;
            match value {
                Value::Number(n) if n.is_f64() => {
                    let n = n.as_f64().unwrap();
                    *value = ((n * 1e6).round() / 1e6).into();
                }
                Value::Array(all) => all.iter_mut().for_each(round),
                Value::Object(all) => all.values_mut().for_each(round),
                _ => {}
            }
        }
        let mut value = serde_json::to_value(history).unwrap();
        round(&mut value);
        value
    }

    #[test]
    fn long_ranges_read_the_same_across_the_kept_month_and_the_ledger() {
        let now = Timestamp::now();
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        let names = HashMap::new();
        // By day, by week, and by month.
        for days in [50, 200, 800] {
            let entries = long_ledger(now, days);
            let (kept, dir) = kept_of(&entries, now);
            let (usage, windows) = (dir.join("usage"), dir.join("windows"));
            for range in Range::ALL {
                let read = || {
                    kept.history(&usage, &windows, range, now, &prices, &names)
                        .unwrap()
                };
                let whole = Index::of(&entries).history(range, now, &prices, &names);
                let first = read();
                let mut fresh = comparable(&whole);
                // Only the kept index looks at the span before.
                fresh["previous"] = comparable(&first)["previous"].clone();
                assert_eq!(comparable(&first), fresh, "{days} days, {range:?}");
                assert_eq!(comparable(&read()), fresh, "{days} days, {range:?}, again");
            }
            for range in ["90d", "all"] {
                let since = summary::since(range, now).unwrap();
                for by in ["day", "model", "account", "machine"] {
                    let here = summary::HERE_LOCAL;
                    let counted = kept
                        .summary(&usage, &windows, since, now, by, &models, &names, here)
                        .unwrap();
                    let summed = summary::build(&usage, since, by, &models, &names, here);
                    let rows = |s: &summary::Summary| {
                        s.rows
                            .iter()
                            .map(|(k, t)| (k.clone(), t.requests, t.failed, tokens(t)))
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(rows(&counted), rows(&summed), "{range} by {by}");
                    assert!((counted.total.cost - summed.total.cost).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn a_day_that_leaves_the_kept_month_is_still_counted_once() {
        let now = Timestamp::now();
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        let entries = long_ledger(now, 60);
        let (kept, dir) = kept_of(&entries, now);
        let requests = |now| {
            let (usage, windows) = (dir.join("usage"), dir.join("windows"));
            let h = kept
                .history(&usage, &windows, Range::All, now, &prices, &HashMap::new())
                .unwrap();
            (
                h.total.requests + h.total.failed,
                h.daily.unwrap().days.len(),
            )
        };
        let (all, days) = requests(now);
        assert_eq!(all, entries.len() as u64);
        for later in [1, 2, 9, 40] {
            let now = now + crate::time::SignedDuration::from_hours(24 * later);
            let (counted, listed) = requests(now);
            assert_eq!(counted, all, "{later} days on");
            assert!(
                listed.abs_diff(days + later as usize) <= 1,
                "{listed} {later}"
            );
        }
    }

    #[test]
    fn windows_that_reset_before_the_kept_month_count_in_all_time() {
        let now = Timestamp::now();
        let (kept, dir) = kept_of(&long_ledger(now, 60), now);
        let ledger = crate::ledger::Ledger::at(dir.join("usage"));
        let window = |days: i64| crate::waste::Record {
            ended_at: now - crate::time::SignedDuration::from_hours(24 * days),
            account: "claude-1".into(),
            provider: ProviderId::Claude,
            plan: Some("max".into()),
            span: "7d".into(),
            model: None,
            used: 40.0,
        };
        let (old, new) = (window(45), window(3));
        ledger.record_windows(&[old.clone(), old]);
        kept.lapsed(&[new]);
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        let windows = |range| {
            let (usage, windows) = (dir.join("usage"), dir.join("windows"));
            kept.history(&usage, &windows, range, now, &prices, &HashMap::new())
                .unwrap()
                .left
                .windows
        };
        assert_eq!(windows(Range::Month), 1);
        assert_eq!(windows(Range::Quarter), 2);
        assert_eq!(windows(Range::All), 2);
    }

    #[test]
    fn nothing_is_read_before_the_index_is_kept() {
        let now = Timestamp::now();
        let none = Path::new("/nonexistent");
        let cold = Kept::default();
        let (prices, names) = (BTreeMap::new(), HashMap::new());
        for range in ["today", "all"] {
            let since = summary::since(range, now).unwrap();
            let here = summary::HERE_LOCAL;
            let counted = cold.summary(none, none, since, now, "day", &prices, &names, here);
            assert!(counted.is_none(), "a build is due first");
        }
    }

    #[test]
    #[ignore = "measures; run by hand"]
    fn a_heavy_month_reads_in_well_under_a_millisecond_a_day() {
        let now = Timestamp::now();
        let mut index = Index::default();
        let started = std::time::Instant::now();
        let mut n = 0u64;
        for minute in 0..(30 * 24 * 60) {
            let at = now - crate::time::SignedDuration::from_mins(minute);
            for k in 0..30 {
                n += 1;
                let entry = Entry {
                    at,
                    account: format!("acct-{}", k % 8),
                    provider: ProviderId::Claude,
                    model: Some(format!("claude-opus-5-{}", k % 4)),
                    status: 200,
                    input: 100,
                    output: 300 + k,
                    cache_read: 10_000,
                    cache_write: 50,
                    ms: 9_000 + k * 13,
                    first_byte_ms: Some(400 + (minute % 977) as u64),
                    attempts: 1,
                    agent: Some("claude".into()),
                    session: Some(format!("s-{}", (minute / 30) * 30 + k as i64)),
                    end: None,
                    machine: None,
                };
                index.add(&entry);
            }
        }
        eprintln!("{n} entries indexed in {:?}", started.elapsed());
        let (models, plans) = (BTreeMap::new(), BTreeMap::new());
        let prices = Prices {
            models: &models,
            plans: &plans,
            accounts: &[],
        };
        // The first read rolls the days up; the next are what a dashboard
        // waits for.
        for pass in ["first", "again"] {
            for range in Range::ALL {
                let started = std::time::Instant::now();
                let history = index.history(range, now, &prices, &HashMap::new());
                eprintln!(
                    "{pass} {range:?}: {:?} for {} requests",
                    started.elapsed(),
                    history.total.requests
                );
            }
        }
    }
}
