//! The typed note-expression values against the figures of `ivstnoteexpression.h` (`NoteExpressionTypeIDs`):
//! volume `plain = 20 * log10(4 * norm)`, pan `0` left to `1` right, tuning `plain = 240 * (norm - 0.5)`.

use tutti_units::{Amplitude, Normalized, Pan, RoundFrom, Semitones, TryRoundFrom};
use tutti_vst3::{
    ExpressionOutOfRange, ExpressionPan, ExpressionTuning, ExpressionVolume, NoteExpression,
    NoteExpressionTypeId, NoteId,
};

fn amplitude(a: f64) -> Amplitude {
    Amplitude::new(a).unwrap()
}

fn volume_of(a: f64) -> f64 {
    ExpressionVolume::try_round_from(amplitude(a))
        .unwrap()
        .get()
}

fn db_of_volume(norm: f64) -> f64 {
    20.0 * (4.0 * norm).log10()
}

#[test]
fn the_volume_figures_of_the_header_hold() {
    assert_eq!(volume_of(0.0), 0.0, "0 is -oo dB");
    assert_eq!(volume_of(1.0), 0.25, "0.25 is 0 dB");
    assert_eq!(volume_of(2.0), 0.5, "0.5 is +6 dB");
    assert_eq!(volume_of(4.0), 1.0, "1 is +12 dB");
    assert!(db_of_volume(volume_of(1.0)).abs() < 1e-12);
    assert!((db_of_volume(volume_of(2.0)) - 6.020_599_913_279_624).abs() < 1e-12);
    assert!((db_of_volume(volume_of(4.0)) - 12.041_199_826_559_248).abs() < 1e-12);
}

#[test]
fn a_volume_above_twelve_db_is_refused_not_clamped() {
    let refused = ExpressionVolume::try_round_from(amplitude(4.000_001)).unwrap_err();
    assert_eq!(
        refused,
        ExpressionOutOfRange {
            expression: NoteExpressionTypeId::VOLUME,
            value: 4.000_001,
            limit: 4.0,
        }
    );
    assert!(refused.to_string().contains("4.000001"));
}

#[test]
fn a_volume_comes_back_as_the_amplitude_it_was() {
    for a in [0.0, 0.125, 1.0, 3.5, 4.0] {
        let back = Amplitude::round_from(ExpressionVolume::try_round_from(amplitude(a)).unwrap());
        assert_eq!(back.get(), a);
    }
}

#[test]
fn the_pan_figures_of_the_header_hold() {
    assert_eq!(ExpressionPan::round_from(Pan::LEFT).get(), 0.0);
    assert_eq!(ExpressionPan::round_from(Pan::default()).get(), 0.5);
    assert_eq!(ExpressionPan::round_from(Pan::RIGHT).get(), 1.0);
    assert_eq!(
        ExpressionPan::round_from(Pan::new(0.5).unwrap()).get(),
        0.75
    );
    for p in [-1.0, -0.25, 0.0, 0.8, 1.0] {
        let back = Pan::round_from(ExpressionPan::round_from(Pan::new(p).unwrap()));
        assert!((back.get() - p).abs() < 1e-15, "{p}");
    }
}

#[test]
fn the_tuning_figures_of_the_header_hold() {
    let t = |s: f64| ExpressionTuning::try_round_from(Semitones::new(s)).map(ExpressionTuning::get);
    assert_eq!(t(-120.0).unwrap(), 0.0, "ten octaves down");
    assert_eq!(t(0.0).unwrap(), 0.5, "none");
    assert_eq!(t(120.0).unwrap(), 1.0, "ten octaves up");
    assert_eq!(
        t(12.0).unwrap(),
        12.0 / 240.0 + 0.5,
        "oneOctave is 12 / 240"
    );
    assert_eq!(t(1.0).unwrap(), 1.0 / 240.0 + 0.5, "oneHalfTune is 1 / 240");
}

#[test]
fn a_tuning_beyond_ten_octaves_or_not_a_number_is_refused() {
    for s in [120.000_001, -120.000_001, f64::NAN, f64::INFINITY] {
        let refused = ExpressionTuning::try_round_from(Semitones::new(s)).unwrap_err();
        assert_eq!(refused.expression, NoteExpressionTypeId::TUNING);
        assert_eq!(refused.limit, 120.0);
    }
}

#[test]
fn a_tuning_comes_back_as_the_semitones_it_was() {
    for s in [-120.0, -12.0, 0.0, 7.0, 120.0] {
        let norm = ExpressionTuning::try_round_from(Semitones::new(s)).unwrap();
        assert!((Semitones::round_from(norm).get() - s).abs() < 1e-12, "{s}");
    }
}

#[test]
fn each_kind_is_carried_with_its_type_id_and_wire_value() {
    let note = Some(NoteId::new(3).unwrap());
    let half = Normalized::new(0.5).unwrap();
    let volume = NoteExpression::volume(note, ExpressionVolume::new(0.25).unwrap());
    assert_eq!(
        (volume.type_id, volume.value.get()),
        (NoteExpressionTypeId::VOLUME, 0.25)
    );
    let pan = NoteExpression::pan(note, ExpressionPan::new(1.0).unwrap());
    assert_eq!(
        (pan.type_id, pan.value.get()),
        (NoteExpressionTypeId::PAN, 1.0)
    );
    let tuning = NoteExpression::tuning(note, ExpressionTuning::new(0.55).unwrap());
    assert_eq!(
        (tuning.type_id, tuning.value.get()),
        (NoteExpressionTypeId::TUNING, 0.55)
    );
    // Vibrato, expression and brightness pass `Normalized` unchanged.
    for (made, id) in [
        (
            NoteExpression::vibrato(note, half),
            NoteExpressionTypeId::VIBRATO,
        ),
        (
            NoteExpression::expression(note, half),
            NoteExpressionTypeId::EXPRESSION,
        ),
        (
            NoteExpression::brightness(note, half),
            NoteExpressionTypeId::BRIGHTNESS,
        ),
    ] {
        assert_eq!((made.type_id, made.value, made.note), (id, half, note));
    }
}

#[test]
fn a_value_reads_back_only_as_its_own_kind() {
    let volume = NoteExpression::volume(None, ExpressionVolume::new(0.25).unwrap());
    assert_eq!(volume.volume_value().map(ExpressionVolume::get), Some(0.25));
    assert_eq!(volume.pan_value(), None);
    assert_eq!(volume.tuning_value(), None);
    let tuning = NoteExpression::tuning(None, ExpressionTuning::new(0.75).unwrap());
    assert_eq!(tuning.tuning_value().map(ExpressionTuning::get), Some(0.75));
    assert_eq!(tuning.volume_value(), None);
    let pan = NoteExpression::pan(None, ExpressionPan::new(0.0).unwrap());
    assert_eq!(pan.pan_value().map(ExpressionPan::get), Some(0.0));
}
