//! `LegacyMIDICCOutEvent` read as a MIDI Channel Voice message (`ivstevents.h`, `ivstmidicontrollers.h`).

use tutti_midi1::channel_voice::{Message, NoteNumber};
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7, U14};
use tutti_vst3::LegacyMidiCcOut;

fn message(control: u8, value: u8, value2: u8) -> Option<Message> {
    let seven = |raw| U7::new(raw).unwrap();
    LegacyMidiCcOut::new(
        control,
        MidiChannel::new(3).unwrap(),
        seven(value),
        seven(value2),
    )
    .message()
}

#[test]
fn every_channel_voice_number_is_its_message() {
    let seven = |raw| U7::new(raw).unwrap();
    for control in 0..=127 {
        assert_eq!(
            message(control, 100, 0),
            Some(Message::control_change(
                ControllerNumber::new(control).unwrap(),
                seven(100)
            ))
        );
    }
    assert_eq!(
        message(128, 90, 0),
        Some(Message::ChannelPressure(seven(90)))
    );
    // The low seven bits come first: 0x40 << 7 | 1.
    assert_eq!(
        message(129, 1, 0x40),
        Some(Message::PitchBend(U14::new(0x2001).unwrap()))
    );
    assert_eq!(message(130, 5, 0), Some(Message::ProgramChange(seven(5))));
    assert_eq!(
        message(131, 60, 70),
        Some(Message::PolyphonicKeyPressure {
            note: NoteNumber::new(60).unwrap(),
            pressure: seven(70),
        })
    );
}

#[test]
fn a_system_message_or_an_unknown_number_is_none() {
    for control in 132..=255 {
        assert_eq!(message(control, 1, 1), None, "{control}");
    }
}
