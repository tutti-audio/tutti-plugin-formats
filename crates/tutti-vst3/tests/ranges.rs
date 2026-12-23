//! The range-checked values of the crate keep the repository's range contract: `new` never clamps, `get`,
//! `From` and `TryFrom` agree, and the error carries the number it refused.

use tutti_test_support::range_contract::{RangeContract, check_range_contract};
use tutti_vst3::tutti_param::ParamId;
use tutti_vst3::tutti_units::Normalized;
use tutti_vst3::{
    ChordMask, CtrlNumber, DataQueueId, ExpressionPan, ExpressionTuning, ExpressionVolume,
    Midi2Controller, NoteExpressionTypeId, NoteId, ParamInfo, ProgramListId, SignatureNumber,
    Tuning, UnitId,
};

#[test]
fn the_ids_refuse_what_vst3_reserves() {
    check_range_contract(&RangeContract {
        new: UnitId::new,
        get: UnitId::get,
        valid: &[0, 1, i32::MAX],
        invalid: &[-1, i32::MIN],
    });
    check_range_contract(&RangeContract {
        new: ProgramListId::new,
        get: ProgramListId::get,
        valid: &[0, 7, i32::MAX],
        invalid: &[-1, i32::MIN],
    });
    check_range_contract(&RangeContract {
        new: NoteId::new,
        get: NoteId::get,
        valid: &[0, -2, -1000, i32::MIN, i32::MAX],
        invalid: &[-1],
    });
    check_range_contract(&RangeContract {
        new: NoteExpressionTypeId::new,
        get: NoteExpressionTypeId::get,
        valid: &[0, 100_000, u32::MAX - 1],
        invalid: &[u32::MAX],
    });
    check_range_contract(&RangeContract {
        new: DataQueueId::new,
        get: DataQueueId::get,
        valid: &[0, 4, u32::MAX - 1],
        invalid: &[u32::MAX],
    });
}

#[test]
fn the_midi_mapping_numbers_keep_the_contract() {
    check_range_contract(&RangeContract {
        new: CtrlNumber::new,
        get: CtrlNumber::get,
        valid: &[0, 1, 129],
        invalid: &[-1, 130, 300],
    });
    check_range_contract(&RangeContract {
        new: Midi2Controller::new,
        get: Midi2Controller::get,
        valid: &[0, 0x7FFF],
        invalid: &[0x8000, u16::MAX],
    });
}

#[test]
fn the_ids_print_their_number() {
    assert_eq!(UnitId::new(3).unwrap().to_string(), "3");
    assert_eq!(ProgramListId::new(4).unwrap().to_string(), "4");
    assert_eq!(NoteId::new(-1000).unwrap().to_string(), "-1000");
    assert_eq!(NoteExpressionTypeId::new(9).unwrap().to_string(), "9");
}

#[test]
fn the_event_values_refuse_what_the_header_cannot_carry() {
    check_range_contract(&RangeContract {
        new: Tuning::new,
        get: Tuning::get,
        valid: &[0.0, -12.5, 500.0, f64::from(f32::MAX)],
        invalid: &[f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0e300],
    });
}

#[test]
fn the_note_expression_values_are_the_wires_unit_interval() {
    let valid = &[0.0, 0.25, 0.5, 1.0];
    let invalid = &[-0.0001, 1.0001, f64::NAN, f64::INFINITY];
    check_range_contract(&RangeContract {
        new: ExpressionVolume::new,
        get: ExpressionVolume::get,
        valid,
        invalid,
    });
    check_range_contract(&RangeContract {
        new: ExpressionPan::new,
        get: ExpressionPan::get,
        valid,
        invalid,
    });
    check_range_contract(&RangeContract {
        new: ExpressionTuning::new,
        get: ExpressionTuning::get,
        valid,
        invalid,
    });
}

#[test]
fn a_chord_mask_is_twelve_bits() {
    check_range_contract(&RangeContract {
        new: ChordMask::new,
        get: ChordMask::get,
        valid: &[0, 0x91, 0x0FFF],
        invalid: &[0x1000, u16::MAX],
    });
}

#[test]
fn a_time_signature_number_is_a_positive_int32() {
    check_range_contract(&RangeContract {
        new: SignatureNumber::new,
        get: SignatureNumber::get,
        valid: &[1, 4, 8, i32::MAX],
        invalid: &[0, -1, i32::MIN],
    });
}

/// `futils.h`: the values of `n` steps divide 0 to 1 into `n + 1` equal parts, and a step's own value is `step / n`.
#[test]
fn a_parameters_steps_are_the_sdks() {
    let steps =
        |count| ParamInfo::new(ParamId::new(1), "Program", Normalized::MIN).with_step_count(count);
    let value = |raw| Normalized::new(raw).unwrap();

    let four = steps(3);
    for (raw, step) in [
        (0.0, 0),
        (0.249, 0),
        (0.25, 1),
        (0.5, 2),
        (0.749, 2),
        (0.75, 3),
        (1.0, 3),
    ] {
        assert_eq!(four.step(value(raw)), step, "{raw}");
    }
    assert_eq!(four.step_value(0), value(0.0));
    assert_eq!(four.step_value(3), value(1.0));
    assert_eq!(four.step_value(9), value(1.0));

    for count in [1, 3, 127, 16_383] {
        let info = steps(count);
        for step in 0..=count {
            assert_eq!(info.step(info.step_value(step)), step, "{step} of {count}");
        }
    }

    let continuous = steps(0);
    assert_eq!(continuous.step(value(1.0)), 0);
    assert_eq!(continuous.step_value(5), value(0.0));
}
