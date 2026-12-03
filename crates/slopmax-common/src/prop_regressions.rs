//! Time bugs fixed so far, restated as the general rule each broke and
//! checked over generated inputs. Each property names its fix's commit.

use proptest::prelude::*;

use crate::time::{SignedDuration, Timestamp};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

proptest! {
    /// 789ed0d: an HTTP date years out of range overflowed the arithmetic
    /// that read it. Any IMF-fixdate, whatever its numbers, reads as an
    /// instant inside the range timestamps hold, or as nothing; never a
    /// panic.
    #[test]
    fn http_dates_read_in_range_or_not_at_all(
        day in any::<u32>(),
        month in 0usize..12,
        year in prop_oneof![1900i64..2400, any::<i64>()],
        (h, m, s) in (any::<u32>(), any::<u32>(), any::<u32>()),
        small in any::<bool>(),
    ) {
        let (day, h, m, s) = if small { (day % 40, h % 30, m % 70, s % 70) } else { (day, h, m, s) };
        let text = format!("Sun, {day:02} {} {year} {h:02}:{m:02}:{s:02} GMT", MONTHS[month]);
        if let Some(at) = Timestamp::from_http_date(&text) {
            prop_assert!((1970..=2262).contains(&at.date(SignedDuration::ZERO).0), "{} read as {}", text, at);
        }
    }

    /// 789ed0d: the 7- and 30-day ranges started an hour off when they
    /// spanned a daylight saving change, as each day's midnight was taken
    /// at today's offset. A day's local midnight falls on that day at
    /// 00:00, at that day's own offset. (CI runs this in a zone with
    /// daylight saving too.)
    #[test]
    fn local_midnight_is_the_first_moment_of_its_day(days in 0i64..80_000) {
        let (year, month, day) = Timestamp::add_days((1971, 1, 1), days);
        let at = Timestamp::local_midnight(year, month, day).unwrap();
        let hour = SignedDuration::from_hours(2);
        // A change at midnight itself has no midnight to find; elsewhere
        // the day starts at 00:00 on its own clock.
        prop_assume!((at - hour).local_offset() == (at + hour).local_offset());
        let offset = at.local_offset();
        prop_assert_eq!(at.date(offset), (year, month, day));
        prop_assert_eq!(at.time_of_day(offset), (0, 0));
    }
}
