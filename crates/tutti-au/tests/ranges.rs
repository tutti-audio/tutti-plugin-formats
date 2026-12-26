//! The types with a range take exactly its values.
#![cfg(target_os = "macos")]

use tutti_au::RenderQuality;
use tutti_test_support::range_contract::{RangeContract, check_range_contract};

#[test]
fn a_render_quality_is_0_to_127() {
    check_range_contract(&RangeContract {
        new: RenderQuality::new,
        get: RenderQuality::get,
        valid: &[0, 1, 127],
        invalid: &[128, u8::MAX],
    });
}
