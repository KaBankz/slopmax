//! Kani proofs of the token arithmetic (`mise run kani`): every count an
//! upstream reports, however large, adds up without overflow and stays
//! within what `state.toml` can hold.

use crate::Usage;

fn any_usage() -> Usage {
    Usage {
        requests: kani::any(),
        input_tokens: kani::any(),
        output_tokens: kani::any(),
        cache_read_tokens: kani::any(),
        cache_write_tokens: kani::any(),
    }
}

/// Adding any usage to a total within [`Usage::MAX`] never overflows,
/// keeps every count within it, never lowers one, and is exact wherever
/// the exact sum fits.
#[kani::proof]
#[kani::unwind(6)]
fn usage_adds_up_within_its_bound() {
    let mut total = any_usage();
    let field = |u: &Usage| {
        [
            u.requests,
            u.input_tokens,
            u.output_tokens,
            u.cache_read_tokens,
            u.cache_write_tokens,
        ]
    };
    kani::assume(field(&total).iter().all(|n| *n <= Usage::MAX));
    let other = any_usage();
    let before = field(&total);
    total.add(&other);
    let after = field(&total);
    let added = field(&other);
    for i in 0..5 {
        assert!(after[i] <= Usage::MAX);
        assert!(after[i] >= before[i]);
        let exact = u128::from(before[i]) + u128::from(added[i]);
        if exact <= u128::from(Usage::MAX) {
            assert_eq!(u128::from(after[i]), exact);
        } else {
            assert_eq!(after[i], Usage::MAX);
        }
    }
    // The total of any counts never overflows either.
    let _ = total.total_tokens();
    let _ = other.total_tokens();
}
