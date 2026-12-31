//! A long range, day by day: what each day came to beside what the plans cost
//! for it, the streaks of days worked, the averages, and where the recent
//! pace leads. The dashboard and the terminal UI draw it.

use std::collections::HashMap;
use std::sync::Arc;

use slopmax_api::ledger::{Daily, DailyRate, DayTotals, YearToDate};

use super::index::{day_of, hour_of};
use super::older::iso;
use super::{date_of, tokens};
use crate::account::Account;
use crate::provider::ProviderId;
use crate::summary::Totals;

/// Whole days the pace averages: enough to hold every weekday some four
/// times, so one heavy day does not make the year.
const PACE_DAYS: usize = 30;
/// Days in a year on average, to turn a monthly fee into a daily one.
const DAYS_A_YEAR: f64 = 365.25;

/// The days from `first` through today, as a history counts them.
pub(super) struct Days {
    first: i64,
    days: Vec<DayTotals>,
    worked: Vec<bool>,
    /// The current subscriptions, and the first day each answered on.
    subscriptions: HashMap<(String, ProviderId), Option<i64>>,
}

/// Since when an account's plan is counted, and what it has cost since.
pub(super) struct Joined {
    pub(super) since: String,
    pub(super) fees: Option<f64>,
}

impl Days {
    pub(super) fn over(first: i64, today: i64, accounts: &[Arc<Account>]) -> Self {
        let n = (today - first + 1).max(1) as usize;
        Self {
            first,
            days: vec![DayTotals::default(); n],
            worked: vec![false; n],
            subscriptions: accounts
                .iter()
                .filter(|a| a.provider.spec().is_subscription())
                .map(|a| ((a.id.clone(), a.provider), None))
                .collect(),
        }
    }

    fn at(&self, day: i64) -> usize {
        ((day - self.first).max(0) as usize).min(self.days.len() - 1)
    }

    /// An agent was answered on `day`.
    pub(super) fn worked(&mut self, day: i64) {
        let i = self.at(day);
        self.worked[i] = true;
    }

    /// Counts what `account` answered on `day`.
    pub(super) fn answered(
        &mut self,
        day: i64,
        account: &str,
        provider: ProviderId,
        answers: &Totals,
    ) {
        let i = self.at(day);
        let into = &mut self.days[i];
        into.tokens += tokens(answers);
        into.requests += answers.requests;
        into.cost += answers.cost;
        into.unpriced += answers.unpriced;
        if let Some(first) = self.subscriptions.get_mut(&(account.to_owned(), provider)) {
            into.covered += answers.cost;
            *first = Some(first.map_or(day, |f| f.min(day)));
        }
    }

    /// Counts `account`'s plan at `monthly` dollars for each day since it
    /// joined: the day it was added, or its first answer when that is
    /// earlier (it was added again), and not before the ledger begins.
    pub(super) fn pay(&mut self, account: &Account, monthly: Option<f64>) -> Joined {
        let added = day_of(hour_of(account.added_at));
        let answered = self
            .subscriptions
            .get(&(account.id.clone(), account.provider))
            .copied()
            .flatten();
        let from = self.at(answered.map_or(added, |day| day.min(added)));
        let daily = monthly.map(|fee| fee * 12.0 / DAYS_A_YEAR);
        let since = &mut self.days[from..];
        if let Some(daily) = daily {
            for day in &mut *since {
                day.fees += daily;
            }
        }
        let n = since.len() as f64;
        Joined {
            since: iso(self.first + from as i64),
            fees: daily.map(|daily| daily * n),
        }
    }

    /// What the days say together; of the year too when they are `all` there
    /// are.
    pub(super) fn finish(self, all: bool) -> Daily {
        let Self {
            first,
            mut days,
            worked,
            ..
        } = self;
        for day in &mut days {
            for dollars in [&mut day.cost, &mut day.covered, &mut day.fees] {
                *dollars = (*dollars * 1e6).round() / 1e6;
            }
        }
        let whole = &days[..days.len() - 1];
        let average = rate(whole);
        let pace = rate(&whole[whole.len().saturating_sub(PACE_DAYS)..]);
        let (streak, longest_streak) = streaks(&worked);
        Daily {
            since: iso(first),
            active_days: worked.iter().filter(|w| **w).count() as u64,
            streak,
            longest_streak,
            average,
            pace,
            year: all.then(|| year(first, &days, pace.as_ref())),
            days,
        }
    }
}

/// What a day of `days` comes to on average; `None` of none.
fn rate(days: &[DayTotals]) -> Option<DailyRate> {
    let n = days.len() as f64;
    (!days.is_empty()).then(|| DailyRate {
        days: days.len() as u64,
        tokens: days.iter().map(|d| d.tokens).sum::<u64>() as f64 / n,
        requests: days.iter().map(|d| d.requests).sum::<u64>() as f64 / n,
        cost: days.iter().map(|d| d.cost).sum::<f64>() / n,
        unpriced: days.iter().map(|d| d.unpriced).sum(),
    })
}

/// The worked days in a row up to today (or yesterday, while today has
/// none yet), and the most there ever were.
fn streaks(worked: &[bool]) -> (u64, u64) {
    let ends_with = |days: &[bool]| days.iter().rev().take_while(|w| **w).count() as u64;
    let longest = worked.split(|w| !w).map(<[bool]>::len).max().unwrap_or(0) as u64;
    let current = match worked {
        [before @ .., false] => ends_with(before),
        all => ends_with(all),
    };
    (current, longest)
}

/// The year today is in, `days` starting with local day `first`. Today
/// counts as a day at the pace, or as what it has come to when that is more.
fn year(first: i64, days: &[DayTotals], pace: Option<&DailyRate>) -> YearToDate {
    let today = first + days.len() as i64 - 1;
    let year = date_of(today).0;
    // Whole days left after today.
    let left = (1..=366)
        .find(|n| date_of(today + n).0 != year)
        .map_or(0, |n| n - 1) as f64;
    let mut to_date = YearToDate {
        year,
        ..YearToDate::default()
    };
    for (i, day) in days.iter().enumerate() {
        if date_of(first + i as i64).0 == year {
            to_date.tokens += day.tokens;
            to_date.cost += day.cost;
            to_date.unpriced += day.unpriced;
        }
    }
    let so_far = days.last().cloned().unwrap_or_default();
    let ahead = |total: f64, today: f64, pace: f64| total + (pace - today).max(0.0) + pace * left;
    let (tokens, cost) = pace.map_or((0.0, 0.0), |p| (p.tokens, p.cost));
    to_date.projected_tokens = ahead(to_date.tokens as f64, so_far.tokens as f64, tokens);
    to_date.projected_cost = ahead(to_date.cost, so_far.cost, cost);
    to_date
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::midnight_of;

    /// A local day by its date.
    fn day(y: i64, m: u32, d: u32) -> i64 {
        let noon = crate::time::SignedDuration::from_hours(12);
        day_of(hour_of(
            crate::time::Timestamp::local_midnight(y, m, d).unwrap() + noon,
        ))
    }

    fn cost(dollars: f64) -> DayTotals {
        DayTotals {
            tokens: (dollars * 1e3) as u64,
            requests: 1,
            cost: dollars,
            ..DayTotals::default()
        }
    }

    #[test]
    fn streaks_hold_through_a_today_without_work_yet() {
        assert_eq!(streaks(&[true, true, false, true, true, true]), (3, 3));
        assert_eq!(streaks(&[true, true, true, false, true, false]), (1, 3));
        assert_eq!(streaks(&[true, false, false]), (0, 1));
        assert_eq!(streaks(&[false]), (0, 0));
        assert_eq!(streaks(&[true]), (1, 1));
    }

    #[test]
    fn rates_leave_today_out_and_the_pace_is_the_last_thirty_days() {
        // Ten days at $40, thirty at $10, and a today of $1,000.
        let mut days = Days::over(day(2026, 3, 1), day(2026, 3, 1) + 40, &[]);
        for (i, d) in days.days.iter_mut().enumerate() {
            *d = cost(match i {
                0..10 => 40.0,
                10..40 => 10.0,
                _ => 1_000.0,
            });
        }
        let daily = days.finish(true);
        let (average, pace) = (daily.average.unwrap(), daily.pace.unwrap());
        assert_eq!((average.days, average.cost), (40, 17.5));
        assert_eq!((pace.days, pace.cost, pace.tokens), (30, 10.0, 10_000.0));
        assert_eq!(daily.since, "2026-03-01");
        assert!(Days::over(0, 0, &[]).finish(false).average.is_none());
    }

    #[test]
    fn a_year_ends_where_the_pace_takes_it() {
        // Two days of last year, then January 1st and 2nd; the 3rd is today.
        let first = day(2026, 12, 30);
        let days = [5.0, 5.0, 10.0, 20.0, 3.0].map(cost);
        let pace = DailyRate {
            cost: 10.0,
            tokens: 10_000.0,
            ..DailyRate::default()
        };
        let to_date = year(first, &days, Some(&pace));
        assert_eq!((to_date.year, to_date.cost), (2027, 33.0));
        // Today comes to a day at the pace, and 362 are left.
        assert!((to_date.projected_cost - (30.0 + 10.0 + 362.0 * 10.0)).abs() < 1e-9);
        // On the last day only today is left, already past the pace.
        let last = year(day(2026, 12, 31), &[cost(25.0)], Some(&pace));
        assert_eq!(last.projected_cost, 25.0);
        // Before any whole day, a year is what it has come to.
        assert_eq!(year(first, &days[..1], None).projected_cost, 5.0);
    }

    #[test]
    fn a_plan_is_paid_from_the_day_its_account_joined() {
        let account = |id: &str, provider, added: i64| {
            let mut a = Account::new(provider, Default::default());
            a.id = id.into();
            a.added_at = midnight_of(added) + crate::time::SignedDuration::from_hours(1);
            Arc::new(a)
        };
        let first = day(2026, 5, 1);
        let accounts = [
            account("early", ProviderId::Claude, first - 90),
            account("idle", ProviderId::Codex, first + 6),
            account("again", ProviderId::Claude, first + 8),
        ];
        let mut days = Days::over(first, first + 9, &accounts);
        let answers = Totals {
            requests: 1,
            input: 100,
            cost: 2.0,
            ..Totals::default()
        };
        days.answered(first + 4, "again", ProviderId::Claude, &answers);
        days.answered(first + 4, "removed", ProviderId::Claude, &answers);
        let daily = 30.0 * 12.0 / DAYS_A_YEAR;
        let joined = accounts.each_ref().map(|a| days.pay(a, Some(30.0)));
        let paid = joined.each_ref().map(|j| (j.fees.unwrap() / daily).round());
        assert_eq!(paid, [10.0, 4.0, 6.0]);
        assert_eq!(joined[0].since, "2026-05-01");
        assert_eq!(joined[2].since, "2026-05-05");
        let days = days.finish(false).days;
        assert_eq!((days[4].cost, days[4].covered), (4.0, 2.0));
        assert!((days[9].fees - 3.0 * daily).abs() < 1e-6);
    }
}
