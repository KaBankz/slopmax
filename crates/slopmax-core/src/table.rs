//! Usage as a table: the ledger between two instants, filtered, and grouped
//! by any of its fields together. `slopmax usage` prints it, and gives it to
//! scripts and agents as JSON.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use slopmax_api::ledger::{UsageField, UsageRow, UsageTable};

use crate::ledger::{self, Entry};
use crate::pricing::Custom;
use crate::summary::{NO_ACCOUNT, Totals};
use crate::time::Timestamp;

/// The agent of a request whose client slopmax does not know.
const OTHER: &str = "other";

/// A stretch of the ledger, whole local days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub since: Timestamp,
    /// Not included; None for up to now.
    pub until: Option<Timestamp>,
}

type Date = (i64, u32, u32);

fn start_of(date: Date) -> Option<Timestamp> {
    Timestamp::local_midnight(date.0, date.1, date.2)
}

/// `2026-12-31`, as a day that exists.
fn date(text: &str) -> Option<Date> {
    let mut parts = text.trim().splitn(3, '-');
    let year = parts.next().filter(|y| y.len() == 4)?.parse().ok()?;
    let month = parts.next().filter(|m| m.len() <= 2)?.parse().ok()?;
    let day = parts.next().filter(|d| d.len() <= 2)?.parse().ok()?;
    let read = (year, month, day);
    let in_range = (1..=12).contains(&month) && (1..=31).contains(&day);
    // The 30th of February comes back as a day in March.
    (in_range && Timestamp::add_days(read, 0) == read).then_some(read)
}

impl Span {
    /// The days `range` names (`today`, `yesterday`, `7d`, `30d`, `90d`, `all`), or
    /// those from `since` to `until`, both included, each `YYYY-MM-DD`.
    /// With none of them, the last 7 days.
    pub fn of(
        range: Option<&str>,
        since: Option<&str>,
        until: Option<&str>,
        now: Timestamp,
    ) -> Result<Self, String> {
        let today = now.date(now.local_offset());
        let back = |days: i64| start_of(Timestamp::add_days(today, -days)).unwrap_or(now);
        if since.is_none() && until.is_none() {
            let since = match range.unwrap_or("7d") {
                "today" => back(0),
                "yesterday" => {
                    return Ok(Self {
                        since: back(1),
                        until: Some(back(0)),
                    });
                }
                "7d" => back(6),
                "30d" => back(29),
                "90d" => back(89),
                "all" => Timestamp::UNIX_EPOCH,
                other => {
                    return Err(format!(
                        "unknown range {other:?}; use today, yesterday, 7d, 30d, 90d, or all"
                    ));
                }
            };
            return Ok(Self { since, until: None });
        }
        if let Some(range) = range {
            return Err(format!(
                "{range:?} and --since/--until both say which days; give one or the other"
            ));
        }
        let read = |name: &str, text: &str| {
            date(text).ok_or_else(|| {
                format!("--{name} takes a day as YYYY-MM-DD, such as 2026-12-31, got {text:?}")
            })
        };
        let first = since.map(|s| read("since", s)).transpose()?;
        let last = until.map(|u| read("until", u)).transpose()?;
        if let (Some(first), Some(last)) = (first, last)
            && first > last
        {
            return Err("--since is after --until".into());
        }
        Ok(Self {
            since: first
                .map_or(Some(Timestamp::UNIX_EPOCH), start_of)
                .unwrap_or(now),
            until: last.and_then(|day| start_of(Timestamp::add_days(day, 1))),
        })
    }
}

/// Which requests to count, and how to group them.
#[derive(Debug, Clone)]
pub struct Query {
    pub span: Span,
    pub by: Vec<UsageField>,
    /// Only those this account served, by its id.
    pub account: Option<String>,
    /// Only models whose name contains this, in any case.
    pub model: Option<String>,
    /// Only those this agent sent: `claude`, `codex`, `grok`.
    pub agent: Option<String>,
}

impl Query {
    fn takes(&self, entry: &Entry) -> bool {
        (entry.answered() || entry.failed())
            && self.span.until.is_none_or(|until| entry.at < until)
            && self.account.as_ref().is_none_or(|id| *id == entry.account)
            && self.model.as_ref().is_none_or(|wanted| {
                let model = entry.model.as_deref().unwrap_or_default();
                model.to_lowercase().contains(&wanted.to_lowercase())
            })
            && self
                .agent
                .as_deref()
                .is_none_or(|agent| agent == entry.agent.as_deref().unwrap_or(OTHER))
    }
}

/// Reads the ledger in `dir` and tables it. `names` gives accounts their
/// display names; `here` names the machine of requests sent with the owner
/// key.
pub fn build(
    dir: &Path,
    query: &Query,
    prices: &BTreeMap<String, Custom>,
    names: &HashMap<String, String>,
    here: &str,
) -> UsageTable {
    tabulate(
        &ledger::read(dir, query.span.since),
        query,
        prices,
        names,
        here,
    )
}

fn tabulate(
    entries: &[Entry],
    query: &Query,
    prices: &BTreeMap<String, Custom>,
    names: &HashMap<String, String>,
    here: &str,
) -> UsageTable {
    let field = |entry: &Entry, field: UsageField| -> String {
        let offset = entry.at.local_offset();
        let (y, m, d) = entry.at.date(offset);
        match field {
            UsageField::Day => format!("{y:04}-{m:02}-{d:02}"),
            UsageField::Hour => {
                let (hour, _) = entry.at.time_of_day(offset);
                format!("{y:04}-{m:02}-{d:02} {hour:02}:00")
            }
            UsageField::Provider => entry.provider.as_str().to_owned(),
            UsageField::Model => entry.model.clone().unwrap_or_else(|| "-".into()),
            UsageField::Account if entry.account.is_empty() => NO_ACCOUNT.to_owned(),
            UsageField::Account => names
                .get(&entry.account)
                .cloned()
                .unwrap_or_else(|| entry.account.clone()),
            UsageField::Agent => entry.agent.clone().unwrap_or_else(|| OTHER.into()),
            UsageField::Machine => entry.machine.clone().unwrap_or_else(|| here.to_owned()),
        }
    };
    let mut groups: BTreeMap<Vec<String>, Totals> = BTreeMap::new();
    let mut total = Totals::default();
    for entry in entries.iter().filter(|e| query.takes(e)) {
        let key = query.by.iter().map(|f| field(entry, *f)).collect();
        groups.entry(key).or_default().add(entry, prices);
        total.add(entry, prices);
    }
    let mut rows: Vec<UsageRow> = groups
        .into_iter()
        .map(|(key, totals)| {
            let mut row = row(&totals);
            for (field, value) in query.by.iter().zip(key) {
                *slot(&mut row, *field) = Some(value);
            }
            row
        })
        .collect();
    // Stable, so equal rows stay in the order of their names.
    rows.sort_by(|a, b| {
        (&a.day, &a.hour)
            .cmp(&(&b.day, &b.hour))
            .then(b.tokens.cmp(&a.tokens))
    });
    UsageTable {
        since: query.span.since,
        until: query.span.until,
        by: query.by.clone(),
        rows,
        total: row(&total),
    }
}

fn row(t: &Totals) -> UsageRow {
    UsageRow {
        requests: t.requests,
        failed: t.failed,
        tokens: t.input + t.output + t.cache_read + t.cache_write,
        input: t.input,
        output: t.output,
        cache_read: t.cache_read,
        cache_write: t.cache_write,
        // Without float noise such as 0.22701000000000002.
        cost: (t.cost * 1e6).round() / 1e6,
        unpriced: t.unpriced,
        ..UsageRow::default()
    }
}

/// Where `row` keeps `field`.
fn slot(row: &mut UsageRow, field: UsageField) -> &mut Option<String> {
    match field {
        UsageField::Day => &mut row.day,
        UsageField::Hour => &mut row.hour,
        UsageField::Provider => &mut row.provider,
        UsageField::Model => &mut row.model,
        UsageField::Account => &mut row.account,
        UsageField::Agent => &mut row.agent,
        UsageField::Machine => &mut row.machine,
    }
}

/// What `row` says for `field`, for a table's column.
pub fn cell(row: &UsageRow, field: UsageField) -> &str {
    match field {
        UsageField::Day => &row.day,
        UsageField::Hour => &row.hour,
        UsageField::Provider => &row.provider,
        UsageField::Model => &row.model,
        UsageField::Account => &row.account,
        UsageField::Agent => &row.agent,
        UsageField::Machine => &row.machine,
    }
    .as_deref()
    .unwrap_or("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ProviderId;
    use crate::time::SignedDuration;

    fn entry(at: Timestamp, model: &str, output: u64) -> Entry {
        Entry {
            at,
            account: "a".into(),
            provider: ProviderId::Claude,
            model: Some(model.into()),
            status: 200,
            input: 1,
            output,
            cache_read: 10,
            cache_write: 100,
            ms: 1,
            first_byte_ms: None,
            attempts: 1,
            agent: Some("claude".into()),
            session: None,
            end: None,
            machine: None,
        }
    }

    fn table(entries: &[Entry], query: &Query) -> UsageTable {
        let names = HashMap::from([("a".to_owned(), "me@x.dev".to_owned())]);
        tabulate(entries, query, &BTreeMap::new(), &names, "this machine")
    }

    fn all(by: &[UsageField]) -> Query {
        Query {
            span: Span::of(Some("all"), None, None, Timestamp::now()).unwrap(),
            by: by.to_vec(),
            account: None,
            model: None,
            agent: None,
        }
    }

    #[test]
    fn spans_are_whole_local_days() {
        let now = Timestamp::now();
        let today = Span::of(Some("today"), None, None, now).unwrap();
        let yesterday = Span::of(Some("yesterday"), None, None, now).unwrap();
        assert_eq!(yesterday.until, Some(today.since));
        assert!(yesterday.since < today.since && today.since <= now);
        assert_eq!(today.until, None);

        // Both days count, so one day alone is that day.
        let day = Span::of(None, Some("2026-02-28"), Some("2026-02-28"), now).unwrap();
        assert_eq!(Some(day.since), start_of((2026, 2, 28)));
        assert_eq!(day.until, start_of((2026, 3, 1)));
        let open = Span::of(None, None, Some("2026-02-28"), now).unwrap();
        assert_eq!(open.since, Timestamp::UNIX_EPOCH);

        for bad in [
            "2026-02-30",
            "2026-13-01",
            "26-01-01",
            "last week",
            "2026-01",
            "",
        ] {
            let error = Span::of(None, Some(bad), None, now).unwrap_err();
            assert!(error.contains("YYYY-MM-DD"), "{bad}: {error}");
        }
        assert!(Span::of(None, Some("2026-02-02"), Some("2026-02-01"), now).is_err());
        assert!(Span::of(Some("7d"), Some("2026-02-02"), None, now).is_err());
        assert!(Span::of(Some("fortnight"), None, None, now).is_err());
        for range in crate::summary::RANGES {
            let span = Span::of(Some(range), None, None, now).unwrap();
            assert_eq!(Some(span.since), crate::summary::since(range, now));
        }
    }

    #[test]
    fn rows_group_by_several_fields_and_carry_every_token() {
        let day = start_of((2026, 5, 4)).unwrap() + SignedDuration::from_hours(14);
        let next = day + SignedDuration::from_hours(24);
        let entries = [
            entry(day, "claude-haiku-5-5", 5),
            entry(day, "claude-opus-5-5", 50),
            entry(day, "claude-opus-5-5", 50),
            entry(next, "claude-haiku-5-5", 5),
        ];
        let made = table(&entries, &all(&[UsageField::Day, UsageField::Model]));
        let shown: Vec<_> = made
            .rows
            .iter()
            .map(|r| {
                (
                    r.day.as_deref().unwrap(),
                    r.model.as_deref().unwrap(),
                    r.tokens,
                )
            })
            .collect();
        // In time order, the most tokens first within a day.
        assert_eq!(
            shown,
            [
                ("2026-05-04", "claude-opus-5-5", 322),
                ("2026-05-04", "claude-haiku-5-5", 116),
                ("2026-05-05", "claude-haiku-5-5", 116),
            ]
        );
        assert_eq!((made.total.requests, made.total.tokens), (4, 554));
        assert_eq!(made.total.model, None);

        let hours = table(&entries, &all(&[UsageField::Hour]));
        assert_eq!(hours.rows[0].hour.as_deref(), Some("2026-05-04 14:00"));
        let accounts = table(&entries, &all(&[UsageField::Account]));
        assert_eq!(cell(&accounts.rows[0], UsageField::Account), "me@x.dev");
    }

    #[test]
    fn filters_and_the_end_of_the_span_leave_the_rest_out() {
        let day = start_of((2026, 5, 4)).unwrap();
        let midnight = start_of((2026, 5, 5)).unwrap();
        let failed = Entry {
            status: 529,
            ..entry(day, "claude-opus-5-5", 0)
        };
        let codex = Entry {
            agent: Some("codex".into()),
            ..entry(day, "gpt-6-sol", 5)
        };
        let entries = [
            entry(day, "claude-opus-5-5", 5),
            entry(midnight, "x", 5),
            failed,
            codex,
        ];

        let mut query = all(&[UsageField::Agent]);
        query.span = Span::of(None, Some("2026-05-04"), Some("2026-05-04"), day).unwrap();
        let made = table(&entries, &query);
        assert_eq!((made.total.requests, made.total.failed), (2, 1));

        query.model = Some("OPUS".into());
        assert_eq!(table(&entries, &query).total.requests, 1);
        query.model = None;
        query.agent = Some("codex".into());
        assert_eq!(table(&entries, &query).total.requests, 1);
        query.agent = None;
        query.account = Some("b".into());
        assert_eq!(table(&entries, &query).total.requests, 0);
    }
}
