//! Kani proofs of the date arithmetic every timestamp passes through
//! (`mise run kani`). Each holds for every input within its stated bounds,
//! not just for samples; arithmetic overflow and panics count as failures.

use crate::time::{
    Civil, SignedDuration, Timestamp, civil_from_days, days_from_civil, days_in_month,
};

/// A proleptic Gregorian date within `years` of year 0.
fn any_date(years: i64) -> (i64, u32, u32) {
    let year: i64 = kani::any();
    kani::assume(-years <= year && year <= years);
    let month: u32 = kani::any();
    kani::assume((1..=12).contains(&month));
    let day: u32 = kani::any();
    kani::assume(day >= 1 && day <= days_in_month(year, month));
    (year, month, day)
}

/// Dates turn into day numbers and back unchanged, without overflow, for
/// every date within a million years: the day numbers of every instant a
/// `Timestamp` holds (1677 to 2262) and far beyond.
#[kani::proof]
fn dates_round_trip_through_day_numbers() {
    let (year, month, day) = any_date(1_000_000);
    let days = days_from_civil(year, month, day);
    assert_eq!(civil_from_days(days), (year, month, day));
}

/// Consecutive day numbers are consecutive dates.
#[kani::proof]
fn day_numbers_step_one_date_at_a_time() {
    let days: i64 = kani::any();
    kani::assume((-400_000_000..400_000_000).contains(&days));
    let (y, m, d) = civil_from_days(days);
    let next = civil_from_days(days + 1);
    let expected = if d < days_in_month(y, m) {
        (y, m, d + 1)
    } else if m < 12 {
        (y, m + 1, 1)
    } else {
        (y + 1, 1, 1)
    };
    assert_eq!(next, expected);
}

/// Every instant a `Timestamp` can hold, `i64::MIN` and `i64::MAX`
/// included, reads as a valid date and time of day in years with four
/// digits (which `Display` and `FromStr` assume).
#[kani::proof]
fn every_instant_reads_as_a_valid_date_and_time() {
    let t = Timestamp(kani::any());
    let (c, nanos) = t.civil();
    assert!((1..=12).contains(&c.month));
    assert!(c.day >= 1 && c.day <= days_in_month(c.year, c.month));
    assert!(c.hour < 24 && c.minute < 60 && c.second < 60);
    assert!(nanos < 1_000_000_000);
    assert!((1677..=2262).contains(&c.year));
}

/// What the RFC 3339 parser builds from any fields it reads (a four-digit
/// year, two-digit fields, an offset within a day, up to nine fractional
/// digits) is an instant or `None`, without overflow. (That it reads back
/// as written is property-tested: `printed_timestamps_read_back`.)
#[kani::proof]
fn parsed_fields_never_overflow() {
    let year: i64 = kani::any();
    kani::assume((0..=9999).contains(&year));
    let field = || {
        let n: u32 = kani::any();
        kani::assume(n < 100);
        n
    };
    let civil = Civil {
        year,
        month: field(),
        day: field(),
        hour: field(),
        minute: field(),
        second: field(),
    };
    let offset: i64 = kani::any();
    kani::assume((-(23 * 3_600 + 59 * 60)..=23 * 3_600 + 59 * 60).contains(&offset));
    let nanos: u32 = kani::any();
    kani::assume(nanos < 1_000_000_000);
    let _ = civil.to_timestamp(offset, nanos);
}

/// Midnight of any date within a million years, at any offset within a
/// day, never overflows: it is an instant or `None`.
#[kani::proof]
fn midnight_never_overflows() {
    let (year, month, day) = any_date(1_000_000);
    let offset: i64 = kani::any();
    kani::assume((-86_400..=86_400).contains(&offset));
    let _ = Timestamp::midnight(year, month, day, SignedDuration::from_secs(offset));
}
