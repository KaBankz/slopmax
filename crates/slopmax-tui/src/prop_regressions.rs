//! Terminal UI bugs fixed so far, restated as the general rule each broke
//! and checked over generated inputs. Each property names its fix's commit.

use proptest::prelude::*;
use slopmax_common::clock::Clock;
use slopmax_common::time::SignedDuration;

use crate::format::Now;

proptest! {
    /// dc3397f: a notice's time was retimed wherever a time stood in
    /// brackets, so an account named `Work (08:00)` was renamed on the
    /// viewer's clock. Only the time the daemon gives, after `in <wait>`
    /// or `until`, is written on this clock; every other part of the
    /// message stays as it was.
    #[test]
    fn only_the_daemons_own_time_is_retimed(
        name in "[A-Z][a-z]{0,8}",
        named_at in (0u32..24, 0u32..60),
        wait in prop_oneof!["[1-9][0-9]?h[0-5][0-9]m", "[1-9][0-9]?m", Just("now".to_owned())],
        daemon_at in (0u32..24, 0u32..60),
        offset_mins in -720i64..=840,
        twelve in any::<bool>(),
        until_form in any::<bool>(),
    ) {
        let clock = if twelve { Clock::H12 } else { Clock::H24 };
        let now = Now {
            at: "2026-11-01T09:30:00Z".parse().unwrap(),
            offset: SignedDuration::from_mins(offset_mins),
            clock,
            local: false,
        };
        let until = now.at + SignedDuration::from_mins(37);
        let name = format!("{name} ({:02}:{:02})", named_at.0, named_at.1);
        let daemon = format!("{:02}:{:02}", daemon_at.0, daemon_at.1);
        let (message, expected) = if until_form {
            (
                format!("{name} hit a usage limit; held until {daemon}."),
                format!("{name} hit a usage limit; held until {}.", now.hm(until)),
            )
        } else {
            (
                format!("{name} hit a usage limit; back in {wait} ({daemon})."),
                format!("{name} hit a usage limit; back in {wait} ({}).", now.hm(until)),
            )
        };
        prop_assert_eq!(now.retimed(&message, Some(until)), expected);
        prop_assert_eq!(now.retimed(&message, None), message);
    }
}
