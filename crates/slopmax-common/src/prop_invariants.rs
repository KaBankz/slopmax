//! The invariants the rest of slopmax takes from this crate without
//! checking, held to property tests and exhaustive checks over small
//! domains. `kani_proofs.rs` proves the date arithmetic beneath them.

use proptest::prelude::*;

use crate::human;
use crate::ids;
use crate::time::{SignedDuration, Timestamp};

const HOUR: i64 = 3_600;

fn cases(default: u32) -> ProptestConfig {
    ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default),
    )
}

/// A zone with one change of UTC offset: `before` until `at`, `after` from
/// it on.
fn zone(before: i64, after: i64, at: Timestamp) -> impl Fn(Timestamp) -> SignedDuration {
    move |t| SignedDuration::from_secs(if t < at { before } else { after })
}

/// The instants where the zone's local date steps into `day`: a local
/// midnight under either offset, or the change itself.
fn starts_of(day: (i64, u32, u32), before: i64, after: i64, at: Timestamp) -> Vec<Timestamp> {
    let offset_at = zone(before, after, at);
    let date = |t: Timestamp| t.date(offset_at(t));
    let (y, m, d) = day;
    let mut starts: Vec<Timestamp> = [
        Timestamp::midnight(y, m, d, SignedDuration::from_secs(before)),
        Timestamp::midnight(y, m, d, SignedDuration::from_secs(after)),
        Some(at),
    ]
    .into_iter()
    .flatten()
    .filter(|&t| date(t) == day && date(Timestamp(t.0 - 1)) < day)
    .collect();
    starts.sort();
    starts.dedup();
    starts
}

/// Exhaustive over every day a `Timestamp` holds (1677 to 2262) and a
/// little beyond: each date turns into its day number and back, and the
/// next day number is the next date.
#[test]
fn every_day_a_timestamp_holds_round_trips_and_steps_by_one() {
    use crate::time::{civil_from_days, days_from_civil, days_in_month};
    let (first, last) = (
        Timestamp(i64::MIN).as_second().div_euclid(86_400) - 2,
        Timestamp(i64::MAX).as_second().div_euclid(86_400) + 2,
    );
    let mut date = civil_from_days(first);
    for days in first..=last {
        assert_eq!(civil_from_days(days), date, "day {days}");
        assert_eq!(days_from_civil(date.0, date.1, date.2), days);
        let (y, m, d) = date;
        date = if d < days_in_month(y, m) {
            (y, m, d + 1)
        } else if m < 12 {
            (y, m + 1, 1)
        } else {
            (y + 1, 1, 1)
        };
    }
    assert!(last - first > 213_000);
}

#[test]
fn every_timestamp_prints_as_text_that_reads_back_as_itself() {
    // The edges: the earliest instant printed with a seconds value whose
    // nanoseconds would not fit on their own, the latest, and the epoch.
    for nanos in [
        i64::MIN,
        i64::MIN + 1,
        -1_000_000_001,
        -1,
        0,
        1,
        i64::MAX - 1,
        i64::MAX,
    ] {
        let t = Timestamp(nanos);
        assert_eq!(t.to_string().parse::<Timestamp>(), Ok(t), "{nanos}: {t}");
    }
}

#[test]
fn seconds_read_as_written_but_a_leap_second() {
    for second in 0..=99u32 {
        let text = format!("2026-10-04T07:20:{second:02}Z");
        let parsed = text.parse::<Timestamp>();
        match second {
            0..=59 => assert_eq!(parsed.unwrap().to_string(), text),
            60 => assert_eq!(parsed.unwrap().to_string(), "2026-10-04T07:20:59Z"),
            _ => assert!(parsed.is_err(), "{text} is no time"),
        }
    }
}

/// The Azores spring forward at their own midnight (UTC-1 to UTC+0 at
/// 01:00 UTC on 29 March 2026): the day starts at 01:00 UTC. Two guesses
/// used to settle on 00:00 UTC, 23:00 of the day before.
#[test]
fn a_day_whose_midnight_is_skipped_starts_when_the_clocks_change() {
    let change = "2026-03-29T01:00:00Z".parse().unwrap();
    let azores = zone(-HOUR, 0, change);
    assert_eq!(Timestamp::midnight_in(2026, 3, 29, &azores), Some(change));
    // Chile, the other way round the world: UTC-4 to UTC-3 at 04:00 UTC
    // on 6 September 2026, its midnight.
    let change = "2026-09-06T04:00:00Z".parse().unwrap();
    let chile = zone(-4 * HOUR, -3 * HOUR, change);
    assert_eq!(Timestamp::midnight_in(2026, 9, 6, &chile), Some(change));
    // A zone an hour east of UTC falling back at 01:00 to 00:00, so the
    // day's first hour comes twice: it starts at the first, 23:00 UTC the
    // evening before, not the second.
    let change = "2026-10-25T00:00:00Z".parse().unwrap();
    let east = zone(HOUR, 0, change);
    assert_eq!(
        Timestamp::midnight_in(2026, 10, 25, &east),
        Some("2026-10-24T23:00:00Z".parse().unwrap())
    );
}

/// Exhaustive over every whole-hour change of an hour either way, at every
/// hour of the day, under every offset in quarter hours from UTC-12 to
/// UTC+14: the day starts where the local date first steps into it.
#[test]
fn every_day_starts_where_its_date_begins_across_every_hourly_change() {
    let base: Timestamp = "2026-03-29T00:00:00Z".parse().unwrap();
    let mut checked = 0;
    for quarter in -48..=56i64 {
        let before = quarter * 900;
        for delta in [-HOUR, -HOUR / 2, HOUR / 2, HOUR] {
            let after = before + delta;
            for hour in 0..24 {
                // The change at `hour`:00 local time, before it.
                let at = base + SignedDuration::from_secs(hour * HOUR - before);
                for shift in -1..=1 {
                    let day =
                        Timestamp::add_days(at.date(SignedDuration::from_secs(before)), shift);
                    let starts = starts_of(day, before, after, at);
                    // A day the clocks enter twice (falling back across
                    // midnight) has no single start.
                    let [start] = starts[..] else { continue };
                    let offset_at = zone(before, after, at);
                    assert_eq!(
                        Timestamp::midnight_in(day.0, day.1, day.2, &offset_at),
                        Some(start),
                        "offsets {before} then {after} at {at}, day {day:?}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 25_000, "{checked}");
}

#[test]
fn counts_never_show_a_thousand_of_a_unit() {
    let check = |n: u64| {
        let text = human::compact(n);
        let (number, scale) = match text.chars().last() {
            Some('k') => (&text[..text.len() - 1], 1e3),
            Some('M') => (&text[..text.len() - 1], 1e6),
            Some('B') => (&text[..text.len() - 1], 1e9),
            _ => (text.as_str(), 1.0),
        };
        let shown: f64 = number.parse().unwrap();
        // Billions are the last unit: they may run past a thousand.
        assert!(shown < 1000.0 || scale == 1e9, "{n} reads {text}");
        assert!(
            (shown * scale - n as f64).abs() <= 0.05 * scale + 1e-6 * n as f64,
            "{n} reads {text}"
        );
    };
    for edge in [1_000u64, 1_000_000, 1_000_000_000] {
        for n in edge - edge / 10_000 - 100..=edge + 100 {
            check(n);
        }
    }
    check(999_950);
    check(u64::MAX);
    let mut runner = proptest::test_runner::TestRunner::new(cases(256));
    runner
        .run(&any::<u64>(), |n| {
            check(n);
            Ok(())
        })
        .unwrap();
}

proptest! {
    #![proptest_config(cases(256))]

    /// Every instant prints as RFC 3339 that parses back to it, so nothing
    /// slopmax writes to `state.toml` or the ledger fails to read back.
    #[test]
    fn printed_timestamps_read_back(nanos in any::<i64>()) {
        let t = Timestamp(nanos);
        prop_assert_eq!(t.to_string().parse::<Timestamp>(), Ok(t));
        prop_assert_eq!(t.display_millis().to_string().len(), 24);
    }

    /// Any text at all: an answer, never a panic.
    #[test]
    fn any_text_parses_or_is_refused(text in ".{0,40}") {
        let _ = text.parse::<Timestamp>();
        let _ = Timestamp::from_http_date(&text);
    }

    /// Text shaped like a timestamp, numbers out of range included.
    #[test]
    fn timestamp_shaped_text_parses_or_is_refused(
        text in "[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{0,12})?(Z|[+-][0-9]{2}:?[0-9]{2})",
    ) {
        if let Ok(t) = text.parse::<Timestamp>() {
            // What parses prints in range and reads back the same.
            prop_assert_eq!(t.to_string().parse::<Timestamp>(), Ok(t));
        }
    }

    /// HTTP dates (`Retry-After`), any numbers in the fields.
    #[test]
    fn http_dates_parse_or_are_refused(
        day in 0u32..40, month in 0usize..13, year in 0i64..100_000,
        h in 0u32..30, m in 0u32..70, s in 0u32..70,
    ) {
        const MONTHS: [&str; 13] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Foo"];
        let text = format!("Sun, {day:02} {} {year} {h:02}:{m:02}:{s:02} GMT", MONTHS[month]);
        if let Some(t) = Timestamp::from_http_date(&text) {
            prop_assert!(t >= Timestamp::UNIX_EPOCH);
            prop_assert_eq!(t.date(SignedDuration::ZERO), (year, month as u32 + 1, day));
        }
    }

    /// With one change of offset anywhere near the day, by up to two hours
    /// at any minute, the day starts at its first instant (unless the
    /// clocks enter it twice, or skip into it partway through an hour).
    #[test]
    fn a_day_starts_at_its_first_instant_with_one_change_of_offset(
        before in -14 * 60i64..=14 * 60,
        delta in -120i64..=120,
        at_minute in -3 * 24 * 60i64..3 * 24 * 60,
        days in 0i64..40_000,
    ) {
        let (before, after) = (before * 60, (before + delta) * 60);
        let base = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(days * 86_400);
        let at = base + SignedDuration::from_secs(at_minute * 60);
        for shift in -2..=2 {
            let day = Timestamp::add_days(base.date(SignedDuration::ZERO), shift);
            let starts = starts_of(day, before, after, at);
            let [start] = starts[..] else { continue };
            let offset_at = zone(before, after, at);
            let found = Timestamp::midnight_in(day.0, day.1, day.2, &offset_at).unwrap();
            // Never before the day, and never later than its start unless
            // the change itself starts it.
            prop_assert!(found >= start, "{found} before {start}");
            prop_assert!(found == start || start == at, "{found}, not {start}");
            prop_assert_eq!(found.date(offset_at(found)), day);
        }
    }

    /// A fixed offset: the day starts at its midnight there.
    #[test]
    fn a_fixed_offset_starts_each_day_at_midnight(
        offset in -14 * 3_600i64..=14 * 3_600,
        days in -100_000i64..100_000,
    ) {
        let day = Timestamp::add_days((1970, 1, 1), days);
        let fixed = |_| SignedDuration::from_secs(offset);
        prop_assert_eq!(
            Timestamp::midnight_in(day.0, day.1, day.2, fixed),
            Timestamp::midnight(day.0, day.1, day.2, SignedDuration::from_secs(offset))
        );
    }

    /// Dates step one day at a time, whatever the month or year.
    #[test]
    fn dates_step_one_day_at_a_time(days in -1_000_000i64..1_000_000, step in -1_000i64..1_000) {
        let day = Timestamp::add_days((1970, 1, 1), days);
        let there = Timestamp::add_days(day, step);
        prop_assert_eq!(Timestamp::add_days(there, -step), day);
        if step == 1 {
            prop_assert!(there > day);
        }
    }

    /// Ids: a UUID is always the hyphenated form `is_uuid` takes, and hex is
    /// two lowercase digits a byte.
    #[test]
    fn ids_have_their_shapes(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let hex = ids::hex(&bytes);
        prop_assert_eq!(hex.len(), bytes.len() * 2);
        prop_assert!(hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        let uuid = ids::uuid_v4();
        prop_assert!(ids::is_uuid(&uuid), "{}", uuid);
        prop_assert_eq!(&uuid[14..15], "4");
        prop_assert_eq!(ids::request_id(Some(&uuid)), uuid);
    }
}
