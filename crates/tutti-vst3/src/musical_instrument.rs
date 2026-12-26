//! The instruments a preset can say it sounds like.
//!
//! These are the values of [`preset_attribute::INSTRUMENT`](crate::preset_attribute::INSTRUMENT). A
//! group and a kind are separated by `|`. A plugin may give other strings, and the binding does not
//! check them.
//!
//! # Examples
//!
//! Split a value into its group and kind:
//!
//! ```
//! use tutti_vst3::musical_instrument;
//!
//! let (group, kind) = musical_instrument::BASS_SYNTH_BASS.split_once('|').unwrap();
//! assert_eq!((group, kind), (musical_instrument::BASS, "Synth Bass"));
//! ```
//!
//! # Specification
//!
//! `MusicalInstrument` (`vstpresetkeys.h`).

/// `"Accordion"` (`kAccordion`).
pub const ACCORDION: &str = "Accordion";
/// `"Accordion|Accordion"` (`kAccordionAccordion`).
pub const ACCORDION_ACCORDION: &str = "Accordion|Accordion";
/// `"Accordion|Harmonica"` (`kAccordionHarmonica`).
pub const ACCORDION_HARMONICA: &str = "Accordion|Harmonica";
/// `"Accordion|Other"` (`kAccordionOther`).
pub const ACCORDION_OTHER: &str = "Accordion|Other";
/// `"Bass"` (`kBass`).
pub const BASS: &str = "Bass";
/// `"Bass|A. Bass"` (`kBassABass`).
pub const BASS_A_BASS: &str = "Bass|A. Bass";
/// `"Bass|E. Bass"` (`kBassEBass`).
pub const BASS_E_BASS: &str = "Bass|E. Bass";
/// `"Bass|Synth Bass"` (`kBassSynthBass`).
pub const BASS_SYNTH_BASS: &str = "Bass|Synth Bass";
/// `"Bass|Other"` (`kBassOther`).
pub const BASS_OTHER: &str = "Bass|Other";
/// `"Brass"` (`kBrass`).
pub const BRASS: &str = "Brass";
/// `"Brass|French Horn"` (`kBrassFrenchHorn`).
pub const BRASS_FRENCH_HORN: &str = "Brass|French Horn";
/// `"Brass|Trumpet"` (`kBrassTrumpet`).
pub const BRASS_TRUMPET: &str = "Brass|Trumpet";
/// `"Brass|Trombone"` (`kBrassTrombone`).
pub const BRASS_TROMBONE: &str = "Brass|Trombone";
/// `"Brass|Tuba"` (`kBrassTuba`).
pub const BRASS_TUBA: &str = "Brass|Tuba";
/// `"Brass|Section"` (`kBrassSection`).
pub const BRASS_SECTION: &str = "Brass|Section";
/// `"Brass|Synth"` (`kBrassSynth`).
pub const BRASS_SYNTH: &str = "Brass|Synth";
/// `"Brass|Other"` (`kBrassOther`).
pub const BRASS_OTHER: &str = "Brass|Other";
/// `"Chromatic Perc"` (`kChromaticPerc`).
pub const CHROMATIC_PERC: &str = "Chromatic Perc";
/// `"Chromatic Perc|Bell"` (`kChromaticPercBell`).
pub const CHROMATIC_PERC_BELL: &str = "Chromatic Perc|Bell";
/// `"Chromatic Perc|Mallett"` (`kChromaticPercMallett`).
pub const CHROMATIC_PERC_MALLETT: &str = "Chromatic Perc|Mallett";
/// `"Chromatic Perc|Wood"` (`kChromaticPercWood`).
pub const CHROMATIC_PERC_WOOD: &str = "Chromatic Perc|Wood";
/// `"Chromatic Perc|Percussion"` (`kChromaticPercPercussion`).
pub const CHROMATIC_PERC_PERCUSSION: &str = "Chromatic Perc|Percussion";
/// `"Chromatic Perc|Timpani"` (`kChromaticPercTimpani`).
pub const CHROMATIC_PERC_TIMPANI: &str = "Chromatic Perc|Timpani";
/// `"Chromatic Perc|Other"` (`kChromaticPercOther`).
pub const CHROMATIC_PERC_OTHER: &str = "Chromatic Perc|Other";
/// `"Drum&Perc"` (`kDrumPerc`).
pub const DRUM_PERC: &str = "Drum&Perc";
/// `"Drum&Perc|Drumset GM"` (`kDrumPercDrumsetGM`).
pub const DRUM_PERC_DRUMSET_GM: &str = "Drum&Perc|Drumset GM";
/// `"Drum&Perc|Drumset"` (`kDrumPercDrumset`).
pub const DRUM_PERC_DRUMSET: &str = "Drum&Perc|Drumset";
/// `"Drum&Perc|Drum Menues"` (`kDrumPercDrumMenues`).
pub const DRUM_PERC_DRUM_MENUES: &str = "Drum&Perc|Drum Menues";
/// `"Drum&Perc|Beats"` (`kDrumPercBeats`).
pub const DRUM_PERC_BEATS: &str = "Drum&Perc|Beats";
/// `"Drum&Perc|Percussion"` (`kDrumPercPercussion`).
pub const DRUM_PERC_PERCUSSION: &str = "Drum&Perc|Percussion";
/// `"Drum&Perc|Kick Drum"` (`kDrumPercKickDrum`).
pub const DRUM_PERC_KICK_DRUM: &str = "Drum&Perc|Kick Drum";
/// `"Drum&Perc|Snare Drum"` (`kDrumPercSnareDrum`).
pub const DRUM_PERC_SNARE_DRUM: &str = "Drum&Perc|Snare Drum";
/// `"Drum&Perc|Toms"` (`kDrumPercToms`).
pub const DRUM_PERC_TOMS: &str = "Drum&Perc|Toms";
/// `"Drum&Perc|HiHats"` (`kDrumPercHiHats`).
pub const DRUM_PERC_HI_HATS: &str = "Drum&Perc|HiHats";
/// `"Drum&Perc|Cymbals"` (`kDrumPercCymbals`).
pub const DRUM_PERC_CYMBALS: &str = "Drum&Perc|Cymbals";
/// `"Drum&Perc|Other"` (`kDrumPercOther`).
pub const DRUM_PERC_OTHER: &str = "Drum&Perc|Other";
/// `"Ethnic"` (`kEthnic`).
pub const ETHNIC: &str = "Ethnic";
/// `"Ethnic|Asian"` (`kEthnicAsian`).
pub const ETHNIC_ASIAN: &str = "Ethnic|Asian";
/// `"Ethnic|African"` (`kEthnicAfrican`).
pub const ETHNIC_AFRICAN: &str = "Ethnic|African";
/// `"Ethnic|European"` (`kEthnicEuropean`).
pub const ETHNIC_EUROPEAN: &str = "Ethnic|European";
/// `"Ethnic|Latin"` (`kEthnicLatin`).
pub const ETHNIC_LATIN: &str = "Ethnic|Latin";
/// `"Ethnic|American"` (`kEthnicAmerican`).
pub const ETHNIC_AMERICAN: &str = "Ethnic|American";
/// `"Ethnic|Alien"` (`kEthnicAlien`).
pub const ETHNIC_ALIEN: &str = "Ethnic|Alien";
/// `"Ethnic|Other"` (`kEthnicOther`).
pub const ETHNIC_OTHER: &str = "Ethnic|Other";
/// `"Guitar/Plucked"` (`kGuitar`).
pub const GUITAR: &str = "Guitar/Plucked";
/// `"Guitar/Plucked|A. Guitar"` (`kGuitarAGuitar`).
pub const GUITAR_A_GUITAR: &str = "Guitar/Plucked|A. Guitar";
/// `"Guitar/Plucked|E. Guitar"` (`kGuitarEGuitar`).
pub const GUITAR_E_GUITAR: &str = "Guitar/Plucked|E. Guitar";
/// `"Guitar/Plucked|Harp"` (`kGuitarHarp`).
pub const GUITAR_HARP: &str = "Guitar/Plucked|Harp";
/// `"Guitar/Plucked|Ethnic"` (`kGuitarEthnic`).
pub const GUITAR_ETHNIC: &str = "Guitar/Plucked|Ethnic";
/// `"Guitar/Plucked|Other"` (`kGuitarOther`).
pub const GUITAR_OTHER: &str = "Guitar/Plucked|Other";
/// `"Keyboard"` (`kKeyboard`).
pub const KEYBOARD: &str = "Keyboard";
/// `"Keyboard|Clavi"` (`kKeyboardClavi`).
pub const KEYBOARD_CLAVI: &str = "Keyboard|Clavi";
/// `"Keyboard|E. Piano"` (`kKeyboardEPiano`).
pub const KEYBOARD_E_PIANO: &str = "Keyboard|E. Piano";
/// `"Keyboard|Harpsichord"` (`kKeyboardHarpsichord`).
pub const KEYBOARD_HARPSICHORD: &str = "Keyboard|Harpsichord";
/// `"Keyboard|Other"` (`kKeyboardOther`).
pub const KEYBOARD_OTHER: &str = "Keyboard|Other";
/// `"Musical FX"` (`kMusicalFX`).
pub const MUSICAL_FX: &str = "Musical FX";
/// `"Musical FX|Hits&Stabs"` (`kMusicalFXHitsStabs`).
pub const MUSICAL_FX_HITS_STABS: &str = "Musical FX|Hits&Stabs";
/// `"Musical FX|Motion"` (`kMusicalFXMotion`).
pub const MUSICAL_FX_MOTION: &str = "Musical FX|Motion";
/// `"Musical FX|Sweeps"` (`kMusicalFXSweeps`).
pub const MUSICAL_FX_SWEEPS: &str = "Musical FX|Sweeps";
/// `"Musical FX|Beeps&Blips"` (`kMusicalFXBeepsBlips`).
pub const MUSICAL_FX_BEEPS_BLIPS: &str = "Musical FX|Beeps&Blips";
/// `"Musical FX|Scratches"` (`kMusicalFXScratches`).
pub const MUSICAL_FX_SCRATCHES: &str = "Musical FX|Scratches";
/// `"Musical FX|Other"` (`kMusicalFXOther`).
pub const MUSICAL_FX_OTHER: &str = "Musical FX|Other";
/// `"Organ"` (`kOrgan`).
pub const ORGAN: &str = "Organ";
/// `"Organ|Electric"` (`kOrganElectric`).
pub const ORGAN_ELECTRIC: &str = "Organ|Electric";
/// `"Organ|Pipe"` (`kOrganPipe`).
pub const ORGAN_PIPE: &str = "Organ|Pipe";
/// `"Organ|Other"` (`kOrganOther`).
pub const ORGAN_OTHER: &str = "Organ|Other";
/// `"Piano"` (`kPiano`).
pub const PIANO: &str = "Piano";
/// `"Piano|A. Piano"` (`kPianoAPiano`).
pub const PIANO_A_PIANO: &str = "Piano|A. Piano";
/// `"Piano|E. Grand"` (`kPianoEGrand`).
pub const PIANO_E_GRAND: &str = "Piano|E. Grand";
/// `"Piano|Other"` (`kPianoOther`).
pub const PIANO_OTHER: &str = "Piano|Other";
/// `"Sound FX"` (`kSoundFX`).
pub const SOUND_FX: &str = "Sound FX";
/// `"Sound FX|Nature"` (`kSoundFXNature`).
pub const SOUND_FX_NATURE: &str = "Sound FX|Nature";
/// `"Sound FX|Mechanical"` (`kSoundFXMechanical`).
pub const SOUND_FX_MECHANICAL: &str = "Sound FX|Mechanical";
/// `"Sound FX|Synthetic"` (`kSoundFXSynthetic`).
pub const SOUND_FX_SYNTHETIC: &str = "Sound FX|Synthetic";
/// `"Sound FX|Other"` (`kSoundFXOther`).
pub const SOUND_FX_OTHER: &str = "Sound FX|Other";
/// `"Strings"` (`kStrings`).
pub const STRINGS: &str = "Strings";
/// `"Strings|Violin"` (`kStringsViolin`).
pub const STRINGS_VIOLIN: &str = "Strings|Violin";
/// `"Strings|Viola"` (`kStringsViola`).
pub const STRINGS_VIOLA: &str = "Strings|Viola";
/// `"Strings|Cello"` (`kStringsCello`).
pub const STRINGS_CELLO: &str = "Strings|Cello";
/// `"Strings|Bass"` (`kStringsBass`).
pub const STRINGS_BASS: &str = "Strings|Bass";
/// `"Strings|Section"` (`kStringsSection`).
pub const STRINGS_SECTION: &str = "Strings|Section";
/// `"Strings|Synth"` (`kStringsSynth`).
pub const STRINGS_SYNTH: &str = "Strings|Synth";
/// `"Strings|Other"` (`kStringsOther`).
pub const STRINGS_OTHER: &str = "Strings|Other";
/// `"Synth Lead"` (`kSynthLead`).
pub const SYNTH_LEAD: &str = "Synth Lead";
/// `"Synth Lead|Analog"` (`kSynthLeadAnalog`).
pub const SYNTH_LEAD_ANALOG: &str = "Synth Lead|Analog";
/// `"Synth Lead|Digital"` (`kSynthLeadDigital`).
pub const SYNTH_LEAD_DIGITAL: &str = "Synth Lead|Digital";
/// `"Synth Lead|Arpeggio"` (`kSynthLeadArpeggio`).
pub const SYNTH_LEAD_ARPEGGIO: &str = "Synth Lead|Arpeggio";
/// `"Synth Lead|Other"` (`kSynthLeadOther`).
pub const SYNTH_LEAD_OTHER: &str = "Synth Lead|Other";
/// `"Synth Pad"` (`kSynthPad`).
pub const SYNTH_PAD: &str = "Synth Pad";
/// `"Synth Pad|Synth Choir"` (`kSynthPadSynthChoir`).
pub const SYNTH_PAD_SYNTH_CHOIR: &str = "Synth Pad|Synth Choir";
/// `"Synth Pad|Analog"` (`kSynthPadAnalog`).
pub const SYNTH_PAD_ANALOG: &str = "Synth Pad|Analog";
/// `"Synth Pad|Digital"` (`kSynthPadDigital`).
pub const SYNTH_PAD_DIGITAL: &str = "Synth Pad|Digital";
/// `"Synth Pad|Motion"` (`kSynthPadMotion`).
pub const SYNTH_PAD_MOTION: &str = "Synth Pad|Motion";
/// `"Synth Pad|Other"` (`kSynthPadOther`).
pub const SYNTH_PAD_OTHER: &str = "Synth Pad|Other";
/// `"Synth Comp"` (`kSynthComp`).
pub const SYNTH_COMP: &str = "Synth Comp";
/// `"Synth Comp|Analog"` (`kSynthCompAnalog`).
pub const SYNTH_COMP_ANALOG: &str = "Synth Comp|Analog";
/// `"Synth Comp|Digital"` (`kSynthCompDigital`).
pub const SYNTH_COMP_DIGITAL: &str = "Synth Comp|Digital";
/// `"Synth Comp|Other"` (`kSynthCompOther`).
pub const SYNTH_COMP_OTHER: &str = "Synth Comp|Other";
/// `"Vocal"` (`kVocal`).
pub const VOCAL: &str = "Vocal";
/// `"Vocal|Lead Vocal"` (`kVocalLeadVocal`).
pub const VOCAL_LEAD_VOCAL: &str = "Vocal|Lead Vocal";
/// `"Vocal|Adlibs"` (`kVocalAdlibs`).
pub const VOCAL_ADLIBS: &str = "Vocal|Adlibs";
/// `"Vocal|Choir"` (`kVocalChoir`).
pub const VOCAL_CHOIR: &str = "Vocal|Choir";
/// `"Vocal|Solo"` (`kVocalSolo`).
pub const VOCAL_SOLO: &str = "Vocal|Solo";
/// `"Vocal|FX"` (`kVocalFX`).
pub const VOCAL_FX: &str = "Vocal|FX";
/// `"Vocal|Spoken"` (`kVocalSpoken`).
pub const VOCAL_SPOKEN: &str = "Vocal|Spoken";
/// `"Vocal|Other"` (`kVocalOther`).
pub const VOCAL_OTHER: &str = "Vocal|Other";
/// `"Woodwinds"` (`kWoodwinds`).
pub const WOODWINDS: &str = "Woodwinds";
/// `"Woodwinds|Ethnic"` (`kWoodwindsEthnic`).
pub const WOODWINDS_ETHNIC: &str = "Woodwinds|Ethnic";
/// `"Woodwinds|Flute"` (`kWoodwindsFlute`).
pub const WOODWINDS_FLUTE: &str = "Woodwinds|Flute";
/// `"Woodwinds|Oboe"` (`kWoodwindsOboe`).
pub const WOODWINDS_OBOE: &str = "Woodwinds|Oboe";
/// `"Woodwinds|Engl. Horn"` (`kWoodwindsEnglHorn`).
pub const WOODWINDS_ENGL_HORN: &str = "Woodwinds|Engl. Horn";
/// `"Woodwinds|Clarinet"` (`kWoodwindsClarinet`).
pub const WOODWINDS_CLARINET: &str = "Woodwinds|Clarinet";
/// `"Woodwinds|Saxophone"` (`kWoodwindsSaxophone`).
pub const WOODWINDS_SAXOPHONE: &str = "Woodwinds|Saxophone";
/// `"Woodwinds|Bassoon"` (`kWoodwindsBassoon`).
pub const WOODWINDS_BASSOON: &str = "Woodwinds|Bassoon";
/// `"Woodwinds|Other"` (`kWoodwindsOther`).
pub const WOODWINDS_OTHER: &str = "Woodwinds|Other";
