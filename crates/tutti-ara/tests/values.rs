//! The range-checked values refuse what `new` refuses, however they are made.

use tutti_ara::{Color, Progress, SampleCount};

#[test]
fn try_from_agrees_with_new() {
    for r in [0.0, 0.5, 1.0, -0.1, 1.1, f32::NAN, f32::INFINITY] {
        assert_eq!(
            Color::try_from([r, 0.0, 0.0]).ok(),
            Color::new(r, 0.0, 0.0),
            "{r}"
        );
        assert_eq!(Progress::try_from(r).ok(), Progress::new(r), "{r}");
    }
    for frames in [0, 1, i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX] {
        assert_eq!(
            SampleCount::try_from(frames).ok(),
            SampleCount::new(frames),
            "{frames}"
        );
    }
    assert_eq!(f32::from(Progress::new(0.25).unwrap()), 0.25);
    assert_eq!(u64::from(SampleCount::new(9).unwrap()), 9);
    assert_eq!(
        <[f32; 3]>::from(Color::new(0.1, 0.2, 0.3).unwrap()),
        [0.1, 0.2, 0.3]
    );
}

#[cfg(feature = "serde")]
mod deserializing {
    use ::serde::Deserialize;
    use ::serde::de::value::{Error, F32Deserializer, SeqDeserializer, U64Deserializer};

    use super::*;

    fn progress(value: f32) -> Result<Progress, Error> {
        Progress::deserialize(F32Deserializer::<Error>::new(value))
    }

    fn count(value: u64) -> Result<SampleCount, Error> {
        SampleCount::deserialize(U64Deserializer::<Error>::new(value))
    }

    fn color(components: [f32; 3]) -> Result<Color, Error> {
        Color::deserialize(SeqDeserializer::<_, Error>::new(components.into_iter()))
    }

    #[test]
    fn deserializing_refuses_what_new_refuses() {
        assert_eq!(progress(0.5).unwrap(), Progress::new(0.5).unwrap());
        assert!(progress(7.0).is_err());
        assert!(progress(f32::NAN).is_err());
        assert_eq!(count(5).unwrap(), SampleCount::new(5).unwrap());
        assert!(count(u64::MAX).is_err());
        assert_eq!(
            color([0.0, 0.5, 1.0]).unwrap(),
            Color::new(0.0, 0.5, 1.0).unwrap()
        );
        assert!(color([0.0, 2.0, 1.0]).is_err());
        assert!(color([f32::NAN, 0.0, 0.0]).is_err());
    }
}
