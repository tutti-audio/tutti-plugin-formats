//! The range-checked types and the fixed-point times, against their own contracts.

use tutti_clap::events::{NoteId, Pan, PortIndex};
use tutti_clap::fixedpoint::{BEATTIME_FACTOR, BeatTime, OutOfFixedRange, SECTIME_FACTOR, SecTime};
use tutti_clap::id::Id;
use tutti_test_support::range_contract::{RangeContract, check_range_contract};
use tutti_units::{Beat, RoundFrom, Seconds, TryRoundFrom};

#[test]
fn note_id_holds_the_non_negative_i32s() {
    check_range_contract(&RangeContract {
        new: NoteId::new,
        get: NoteId::get,
        valid: &[0, 1, i32::MAX],
        invalid: &[-1, i32::MIN],
    });
    assert_eq!(NoteId::new(-1), None);
}

#[test]
fn port_index_holds_the_non_negative_i16s() {
    check_range_contract(&RangeContract {
        new: PortIndex::new,
        get: PortIndex::get,
        valid: &[0, 1, i16::MAX],
        invalid: &[-1, i16::MIN],
    });
}

#[test]
fn id_holds_every_u32_but_the_invalid_id() {
    check_range_contract(&RangeContract {
        new: Id::new,
        get: Id::get,
        valid: &[0, 1, u32::MAX - 1],
        invalid: &[u32::MAX],
    });
}

#[test]
fn pan_holds_zero_to_one_and_converts_to_and_from_the_signed_pan() {
    check_range_contract(&RangeContract {
        new: Pan::new,
        get: Pan::get,
        valid: &[0.0, 0.5, 1.0],
        invalid: &[-0.1, 1.1, f64::NAN, f64::INFINITY],
    });
    assert_eq!(Pan::round_from(tutti_units::Pan::LEFT).get(), 0.0);
    assert_eq!(Pan::round_from(tutti_units::Pan::default()).get(), 0.5);
    assert_eq!(
        tutti_units::Pan::round_from(Pan::new(1.0).unwrap()),
        tutti_units::Pan::RIGHT
    );
}

#[test]
fn beat_time_is_clap_fixed_point_with_a_2_pow_31_factor() {
    assert_eq!(BEATTIME_FACTOR, 1 << 31);
    assert_eq!(SECTIME_FACTOR, 1 << 31);
    let two_and_a_half = BeatTime::try_round_from(Beat::new(2.5)).unwrap();
    assert_eq!(two_and_a_half.raw(), 5 * (1 << 30));
    assert_eq!(Beat::round_from(two_and_a_half), Beat::new(2.5));
    let half_second = SecTime::try_round_from(Seconds::new(0.5)).unwrap();
    assert_eq!(half_second.raw(), 1 << 30);
    assert_eq!(Seconds::round_from(half_second), Seconds::new(0.5));
}

#[test]
fn a_beat_count_outside_the_fixed_point_range_is_refused() {
    let too_far = Beat::new(2.0 * (i64::MAX as f64 / BEATTIME_FACTOR as f64));
    let error: OutOfFixedRange = BeatTime::try_round_from(too_far).unwrap_err();
    assert_eq!(error.value(), too_far.get());
    assert!(BeatTime::try_round_from(Beat::new(f64::NAN)).is_err());
}
