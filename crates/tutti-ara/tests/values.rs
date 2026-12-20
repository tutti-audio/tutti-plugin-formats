//! `Color`, the one range-checked value of this crate that the units crate has no type for, keeps the
//! range-checked contract (`new` never clamps, `TryFrom` agrees with it and carries the refused value).

use tutti_ara::Color;
use tutti_test_support::range_contract::{RangeContract, check_range_contract};

fn contract() -> RangeContract<'static, Color, [f32; 3]> {
    RangeContract {
        new: |[r, g, b]| Color::new(r, g, b),
        get: <[f32; 3]>::from,
        valid: &[[0.0, 0.0, 0.0], [0.25, 0.5, 1.0], [1.0, 1.0, 1.0]],
        invalid: &[
            [-0.1, 0.0, 0.0],
            [0.0, 1.1, 0.0],
            [0.0, 0.0, f32::NAN],
            [f32::INFINITY, 0.0, 0.0],
        ],
    }
}

#[test]
fn a_color_keeps_the_range_checked_contract() {
    check_range_contract(&contract());
}

#[test]
fn a_color_refused_says_which_components() {
    let error = Color::try_from([0.0, 2.0, 1.0]).unwrap_err();
    assert_eq!(error.components(), [0.0, 2.0, 1.0]);
}

#[cfg(feature = "serde")]
#[test]
fn a_color_serializes_as_its_components_and_refuses_what_new_refuses() {
    tutti_test_support::range_contract::check_range_serde(&contract());
}
