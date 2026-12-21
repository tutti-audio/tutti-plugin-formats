//! Generated from `vstpresetkeys.h` (`PresetAttributes`, `MusicalInstrument`, `MusicalStyle`, `MusicalCharacter`).

// The attributes of a preset or program (`PresetAttributes`, `vstpresetkeys.h`): the `attributeId` of
// [`program_info`](super::PluginUnits::program_info) and the keys of a stream's attribute list.
/// `"PlugInName"` (`kPlugInName`).
pub const PRESET_ATTRIBUTE_PLUG_IN_NAME: &str = "PlugInName";
/// `"PlugInCategory"` (`kPlugInCategory`).
pub const PRESET_ATTRIBUTE_PLUG_IN_CATEGORY: &str = "PlugInCategory";
/// `"MusicalInstrument"` (`kInstrument`).
pub const PRESET_ATTRIBUTE_INSTRUMENT: &str = "MusicalInstrument";
/// `"MusicalStyle"` (`kStyle`).
pub const PRESET_ATTRIBUTE_STYLE: &str = "MusicalStyle";
/// `"MusicalCharacter"` (`kCharacter`).
pub const PRESET_ATTRIBUTE_CHARACTER: &str = "MusicalCharacter";
/// `"StateType"` (`kStateType`).
pub const PRESET_ATTRIBUTE_STATE_TYPE: &str = "StateType";
/// `"FilePathString"` (`kFilePathStringType`).
pub const PRESET_ATTRIBUTE_FILE_PATH_STRING_TYPE: &str = "FilePathString";
/// `"Name"` (`kName`).
pub const PRESET_ATTRIBUTE_NAME: &str = "Name";
/// `"FileName"` (`kFileName`).
pub const PRESET_ATTRIBUTE_FILE_NAME: &str = "FileName";

// The values of the attribute [`INSTRUMENT`](super::attributes::INSTRUMENT) (`MusicalInstrument`), strings the plugin may
// give; the binding does not validate them.
/// `"Accordion"` (`kAccordion`).
pub const MUSICAL_INSTRUMENT_ACCORDION: &str = "Accordion";
/// `"Accordion|Accordion"` (`kAccordionAccordion`).
pub const MUSICAL_INSTRUMENT_ACCORDION_ACCORDION: &str = "Accordion|Accordion";
/// `"Accordion|Harmonica"` (`kAccordionHarmonica`).
pub const MUSICAL_INSTRUMENT_ACCORDION_HARMONICA: &str = "Accordion|Harmonica";
/// `"Accordion|Other"` (`kAccordionOther`).
pub const MUSICAL_INSTRUMENT_ACCORDION_OTHER: &str = "Accordion|Other";
/// `"Bass"` (`kBass`).
pub const MUSICAL_INSTRUMENT_BASS: &str = "Bass";
/// `"Bass|A. Bass"` (`kBassABass`).
pub const MUSICAL_INSTRUMENT_BASS_A_BASS: &str = "Bass|A. Bass";
/// `"Bass|E. Bass"` (`kBassEBass`).
pub const MUSICAL_INSTRUMENT_BASS_E_BASS: &str = "Bass|E. Bass";
/// `"Bass|Synth Bass"` (`kBassSynthBass`).
pub const MUSICAL_INSTRUMENT_BASS_SYNTH_BASS: &str = "Bass|Synth Bass";
/// `"Bass|Other"` (`kBassOther`).
pub const MUSICAL_INSTRUMENT_BASS_OTHER: &str = "Bass|Other";
/// `"Brass"` (`kBrass`).
pub const MUSICAL_INSTRUMENT_BRASS: &str = "Brass";
/// `"Brass|French Horn"` (`kBrassFrenchHorn`).
pub const MUSICAL_INSTRUMENT_BRASS_FRENCH_HORN: &str = "Brass|French Horn";
/// `"Brass|Trumpet"` (`kBrassTrumpet`).
pub const MUSICAL_INSTRUMENT_BRASS_TRUMPET: &str = "Brass|Trumpet";
/// `"Brass|Trombone"` (`kBrassTrombone`).
pub const MUSICAL_INSTRUMENT_BRASS_TROMBONE: &str = "Brass|Trombone";
/// `"Brass|Tuba"` (`kBrassTuba`).
pub const MUSICAL_INSTRUMENT_BRASS_TUBA: &str = "Brass|Tuba";
/// `"Brass|Section"` (`kBrassSection`).
pub const MUSICAL_INSTRUMENT_BRASS_SECTION: &str = "Brass|Section";
/// `"Brass|Synth"` (`kBrassSynth`).
pub const MUSICAL_INSTRUMENT_BRASS_SYNTH: &str = "Brass|Synth";
/// `"Brass|Other"` (`kBrassOther`).
pub const MUSICAL_INSTRUMENT_BRASS_OTHER: &str = "Brass|Other";
/// `"Chromatic Perc"` (`kChromaticPerc`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC: &str = "Chromatic Perc";
/// `"Chromatic Perc|Bell"` (`kChromaticPercBell`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_BELL: &str = "Chromatic Perc|Bell";
/// `"Chromatic Perc|Mallett"` (`kChromaticPercMallett`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_MALLETT: &str = "Chromatic Perc|Mallett";
/// `"Chromatic Perc|Wood"` (`kChromaticPercWood`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_WOOD: &str = "Chromatic Perc|Wood";
/// `"Chromatic Perc|Percussion"` (`kChromaticPercPercussion`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_PERCUSSION: &str = "Chromatic Perc|Percussion";
/// `"Chromatic Perc|Timpani"` (`kChromaticPercTimpani`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_TIMPANI: &str = "Chromatic Perc|Timpani";
/// `"Chromatic Perc|Other"` (`kChromaticPercOther`).
pub const MUSICAL_INSTRUMENT_CHROMATIC_PERC_OTHER: &str = "Chromatic Perc|Other";
/// `"Drum&Perc"` (`kDrumPerc`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC: &str = "Drum&Perc";
/// `"Drum&Perc|Drumset GM"` (`kDrumPercDrumsetGM`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_DRUMSET_GM: &str = "Drum&Perc|Drumset GM";
/// `"Drum&Perc|Drumset"` (`kDrumPercDrumset`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_DRUMSET: &str = "Drum&Perc|Drumset";
/// `"Drum&Perc|Drum Menues"` (`kDrumPercDrumMenues`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_DRUM_MENUES: &str = "Drum&Perc|Drum Menues";
/// `"Drum&Perc|Beats"` (`kDrumPercBeats`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_BEATS: &str = "Drum&Perc|Beats";
/// `"Drum&Perc|Percussion"` (`kDrumPercPercussion`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_PERCUSSION: &str = "Drum&Perc|Percussion";
/// `"Drum&Perc|Kick Drum"` (`kDrumPercKickDrum`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_KICK_DRUM: &str = "Drum&Perc|Kick Drum";
/// `"Drum&Perc|Snare Drum"` (`kDrumPercSnareDrum`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_SNARE_DRUM: &str = "Drum&Perc|Snare Drum";
/// `"Drum&Perc|Toms"` (`kDrumPercToms`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_TOMS: &str = "Drum&Perc|Toms";
/// `"Drum&Perc|HiHats"` (`kDrumPercHiHats`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_HI_HATS: &str = "Drum&Perc|HiHats";
/// `"Drum&Perc|Cymbals"` (`kDrumPercCymbals`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_CYMBALS: &str = "Drum&Perc|Cymbals";
/// `"Drum&Perc|Other"` (`kDrumPercOther`).
pub const MUSICAL_INSTRUMENT_DRUM_PERC_OTHER: &str = "Drum&Perc|Other";
/// `"Ethnic"` (`kEthnic`).
pub const MUSICAL_INSTRUMENT_ETHNIC: &str = "Ethnic";
/// `"Ethnic|Asian"` (`kEthnicAsian`).
pub const MUSICAL_INSTRUMENT_ETHNIC_ASIAN: &str = "Ethnic|Asian";
/// `"Ethnic|African"` (`kEthnicAfrican`).
pub const MUSICAL_INSTRUMENT_ETHNIC_AFRICAN: &str = "Ethnic|African";
/// `"Ethnic|European"` (`kEthnicEuropean`).
pub const MUSICAL_INSTRUMENT_ETHNIC_EUROPEAN: &str = "Ethnic|European";
/// `"Ethnic|Latin"` (`kEthnicLatin`).
pub const MUSICAL_INSTRUMENT_ETHNIC_LATIN: &str = "Ethnic|Latin";
/// `"Ethnic|American"` (`kEthnicAmerican`).
pub const MUSICAL_INSTRUMENT_ETHNIC_AMERICAN: &str = "Ethnic|American";
/// `"Ethnic|Alien"` (`kEthnicAlien`).
pub const MUSICAL_INSTRUMENT_ETHNIC_ALIEN: &str = "Ethnic|Alien";
/// `"Ethnic|Other"` (`kEthnicOther`).
pub const MUSICAL_INSTRUMENT_ETHNIC_OTHER: &str = "Ethnic|Other";
/// `"Guitar/Plucked"` (`kGuitar`).
pub const MUSICAL_INSTRUMENT_GUITAR: &str = "Guitar/Plucked";
/// `"Guitar/Plucked|A. Guitar"` (`kGuitarAGuitar`).
pub const MUSICAL_INSTRUMENT_GUITAR_A_GUITAR: &str = "Guitar/Plucked|A. Guitar";
/// `"Guitar/Plucked|E. Guitar"` (`kGuitarEGuitar`).
pub const MUSICAL_INSTRUMENT_GUITAR_E_GUITAR: &str = "Guitar/Plucked|E. Guitar";
/// `"Guitar/Plucked|Harp"` (`kGuitarHarp`).
pub const MUSICAL_INSTRUMENT_GUITAR_HARP: &str = "Guitar/Plucked|Harp";
/// `"Guitar/Plucked|Ethnic"` (`kGuitarEthnic`).
pub const MUSICAL_INSTRUMENT_GUITAR_ETHNIC: &str = "Guitar/Plucked|Ethnic";
/// `"Guitar/Plucked|Other"` (`kGuitarOther`).
pub const MUSICAL_INSTRUMENT_GUITAR_OTHER: &str = "Guitar/Plucked|Other";
/// `"Keyboard"` (`kKeyboard`).
pub const MUSICAL_INSTRUMENT_KEYBOARD: &str = "Keyboard";
/// `"Keyboard|Clavi"` (`kKeyboardClavi`).
pub const MUSICAL_INSTRUMENT_KEYBOARD_CLAVI: &str = "Keyboard|Clavi";
/// `"Keyboard|E. Piano"` (`kKeyboardEPiano`).
pub const MUSICAL_INSTRUMENT_KEYBOARD_E_PIANO: &str = "Keyboard|E. Piano";
/// `"Keyboard|Harpsichord"` (`kKeyboardHarpsichord`).
pub const MUSICAL_INSTRUMENT_KEYBOARD_HARPSICHORD: &str = "Keyboard|Harpsichord";
/// `"Keyboard|Other"` (`kKeyboardOther`).
pub const MUSICAL_INSTRUMENT_KEYBOARD_OTHER: &str = "Keyboard|Other";
/// `"Musical FX"` (`kMusicalFX`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX: &str = "Musical FX";
/// `"Musical FX|Hits&Stabs"` (`kMusicalFXHitsStabs`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_HITS_STABS: &str = "Musical FX|Hits&Stabs";
/// `"Musical FX|Motion"` (`kMusicalFXMotion`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_MOTION: &str = "Musical FX|Motion";
/// `"Musical FX|Sweeps"` (`kMusicalFXSweeps`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_SWEEPS: &str = "Musical FX|Sweeps";
/// `"Musical FX|Beeps&Blips"` (`kMusicalFXBeepsBlips`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_BEEPS_BLIPS: &str = "Musical FX|Beeps&Blips";
/// `"Musical FX|Scratches"` (`kMusicalFXScratches`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_SCRATCHES: &str = "Musical FX|Scratches";
/// `"Musical FX|Other"` (`kMusicalFXOther`).
pub const MUSICAL_INSTRUMENT_MUSICAL_FX_OTHER: &str = "Musical FX|Other";
/// `"Organ"` (`kOrgan`).
pub const MUSICAL_INSTRUMENT_ORGAN: &str = "Organ";
/// `"Organ|Electric"` (`kOrganElectric`).
pub const MUSICAL_INSTRUMENT_ORGAN_ELECTRIC: &str = "Organ|Electric";
/// `"Organ|Pipe"` (`kOrganPipe`).
pub const MUSICAL_INSTRUMENT_ORGAN_PIPE: &str = "Organ|Pipe";
/// `"Organ|Other"` (`kOrganOther`).
pub const MUSICAL_INSTRUMENT_ORGAN_OTHER: &str = "Organ|Other";
/// `"Piano"` (`kPiano`).
pub const MUSICAL_INSTRUMENT_PIANO: &str = "Piano";
/// `"Piano|A. Piano"` (`kPianoAPiano`).
pub const MUSICAL_INSTRUMENT_PIANO_A_PIANO: &str = "Piano|A. Piano";
/// `"Piano|E. Grand"` (`kPianoEGrand`).
pub const MUSICAL_INSTRUMENT_PIANO_E_GRAND: &str = "Piano|E. Grand";
/// `"Piano|Other"` (`kPianoOther`).
pub const MUSICAL_INSTRUMENT_PIANO_OTHER: &str = "Piano|Other";
/// `"Sound FX"` (`kSoundFX`).
pub const MUSICAL_INSTRUMENT_SOUND_FX: &str = "Sound FX";
/// `"Sound FX|Nature"` (`kSoundFXNature`).
pub const MUSICAL_INSTRUMENT_SOUND_FX_NATURE: &str = "Sound FX|Nature";
/// `"Sound FX|Mechanical"` (`kSoundFXMechanical`).
pub const MUSICAL_INSTRUMENT_SOUND_FX_MECHANICAL: &str = "Sound FX|Mechanical";
/// `"Sound FX|Synthetic"` (`kSoundFXSynthetic`).
pub const MUSICAL_INSTRUMENT_SOUND_FX_SYNTHETIC: &str = "Sound FX|Synthetic";
/// `"Sound FX|Other"` (`kSoundFXOther`).
pub const MUSICAL_INSTRUMENT_SOUND_FX_OTHER: &str = "Sound FX|Other";
/// `"Strings"` (`kStrings`).
pub const MUSICAL_INSTRUMENT_STRINGS: &str = "Strings";
/// `"Strings|Violin"` (`kStringsViolin`).
pub const MUSICAL_INSTRUMENT_STRINGS_VIOLIN: &str = "Strings|Violin";
/// `"Strings|Viola"` (`kStringsViola`).
pub const MUSICAL_INSTRUMENT_STRINGS_VIOLA: &str = "Strings|Viola";
/// `"Strings|Cello"` (`kStringsCello`).
pub const MUSICAL_INSTRUMENT_STRINGS_CELLO: &str = "Strings|Cello";
/// `"Strings|Bass"` (`kStringsBass`).
pub const MUSICAL_INSTRUMENT_STRINGS_BASS: &str = "Strings|Bass";
/// `"Strings|Section"` (`kStringsSection`).
pub const MUSICAL_INSTRUMENT_STRINGS_SECTION: &str = "Strings|Section";
/// `"Strings|Synth"` (`kStringsSynth`).
pub const MUSICAL_INSTRUMENT_STRINGS_SYNTH: &str = "Strings|Synth";
/// `"Strings|Other"` (`kStringsOther`).
pub const MUSICAL_INSTRUMENT_STRINGS_OTHER: &str = "Strings|Other";
/// `"Synth Lead"` (`kSynthLead`).
pub const MUSICAL_INSTRUMENT_SYNTH_LEAD: &str = "Synth Lead";
/// `"Synth Lead|Analog"` (`kSynthLeadAnalog`).
pub const MUSICAL_INSTRUMENT_SYNTH_LEAD_ANALOG: &str = "Synth Lead|Analog";
/// `"Synth Lead|Digital"` (`kSynthLeadDigital`).
pub const MUSICAL_INSTRUMENT_SYNTH_LEAD_DIGITAL: &str = "Synth Lead|Digital";
/// `"Synth Lead|Arpeggio"` (`kSynthLeadArpeggio`).
pub const MUSICAL_INSTRUMENT_SYNTH_LEAD_ARPEGGIO: &str = "Synth Lead|Arpeggio";
/// `"Synth Lead|Other"` (`kSynthLeadOther`).
pub const MUSICAL_INSTRUMENT_SYNTH_LEAD_OTHER: &str = "Synth Lead|Other";
/// `"Synth Pad"` (`kSynthPad`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD: &str = "Synth Pad";
/// `"Synth Pad|Synth Choir"` (`kSynthPadSynthChoir`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD_SYNTH_CHOIR: &str = "Synth Pad|Synth Choir";
/// `"Synth Pad|Analog"` (`kSynthPadAnalog`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD_ANALOG: &str = "Synth Pad|Analog";
/// `"Synth Pad|Digital"` (`kSynthPadDigital`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD_DIGITAL: &str = "Synth Pad|Digital";
/// `"Synth Pad|Motion"` (`kSynthPadMotion`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD_MOTION: &str = "Synth Pad|Motion";
/// `"Synth Pad|Other"` (`kSynthPadOther`).
pub const MUSICAL_INSTRUMENT_SYNTH_PAD_OTHER: &str = "Synth Pad|Other";
/// `"Synth Comp"` (`kSynthComp`).
pub const MUSICAL_INSTRUMENT_SYNTH_COMP: &str = "Synth Comp";
/// `"Synth Comp|Analog"` (`kSynthCompAnalog`).
pub const MUSICAL_INSTRUMENT_SYNTH_COMP_ANALOG: &str = "Synth Comp|Analog";
/// `"Synth Comp|Digital"` (`kSynthCompDigital`).
pub const MUSICAL_INSTRUMENT_SYNTH_COMP_DIGITAL: &str = "Synth Comp|Digital";
/// `"Synth Comp|Other"` (`kSynthCompOther`).
pub const MUSICAL_INSTRUMENT_SYNTH_COMP_OTHER: &str = "Synth Comp|Other";
/// `"Vocal"` (`kVocal`).
pub const MUSICAL_INSTRUMENT_VOCAL: &str = "Vocal";
/// `"Vocal|Lead Vocal"` (`kVocalLeadVocal`).
pub const MUSICAL_INSTRUMENT_VOCAL_LEAD_VOCAL: &str = "Vocal|Lead Vocal";
/// `"Vocal|Adlibs"` (`kVocalAdlibs`).
pub const MUSICAL_INSTRUMENT_VOCAL_ADLIBS: &str = "Vocal|Adlibs";
/// `"Vocal|Choir"` (`kVocalChoir`).
pub const MUSICAL_INSTRUMENT_VOCAL_CHOIR: &str = "Vocal|Choir";
/// `"Vocal|Solo"` (`kVocalSolo`).
pub const MUSICAL_INSTRUMENT_VOCAL_SOLO: &str = "Vocal|Solo";
/// `"Vocal|FX"` (`kVocalFX`).
pub const MUSICAL_INSTRUMENT_VOCAL_FX: &str = "Vocal|FX";
/// `"Vocal|Spoken"` (`kVocalSpoken`).
pub const MUSICAL_INSTRUMENT_VOCAL_SPOKEN: &str = "Vocal|Spoken";
/// `"Vocal|Other"` (`kVocalOther`).
pub const MUSICAL_INSTRUMENT_VOCAL_OTHER: &str = "Vocal|Other";
/// `"Woodwinds"` (`kWoodwinds`).
pub const MUSICAL_INSTRUMENT_WOODWINDS: &str = "Woodwinds";
/// `"Woodwinds|Ethnic"` (`kWoodwindsEthnic`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_ETHNIC: &str = "Woodwinds|Ethnic";
/// `"Woodwinds|Flute"` (`kWoodwindsFlute`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_FLUTE: &str = "Woodwinds|Flute";
/// `"Woodwinds|Oboe"` (`kWoodwindsOboe`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_OBOE: &str = "Woodwinds|Oboe";
/// `"Woodwinds|Engl. Horn"` (`kWoodwindsEnglHorn`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_ENGL_HORN: &str = "Woodwinds|Engl. Horn";
/// `"Woodwinds|Clarinet"` (`kWoodwindsClarinet`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_CLARINET: &str = "Woodwinds|Clarinet";
/// `"Woodwinds|Saxophone"` (`kWoodwindsSaxophone`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_SAXOPHONE: &str = "Woodwinds|Saxophone";
/// `"Woodwinds|Bassoon"` (`kWoodwindsBassoon`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_BASSOON: &str = "Woodwinds|Bassoon";
/// `"Woodwinds|Other"` (`kWoodwindsOther`).
pub const MUSICAL_INSTRUMENT_WOODWINDS_OTHER: &str = "Woodwinds|Other";

// The values of the attribute [`STYLE`](super::attributes::STYLE) (`MusicalStyle`); not validated.
/// `"Alternative/Indie"` (`kAlternativeIndie`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE: &str = "Alternative/Indie";
/// `"Alternative/Indie|Goth Rock"` (`kAlternativeIndieGothRock`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_GOTH_ROCK: &str = "Alternative/Indie|Goth Rock";
/// `"Alternative/Indie|Grunge"` (`kAlternativeIndieGrunge`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_GRUNGE: &str = "Alternative/Indie|Grunge";
/// `"Alternative/Indie|New Wave"` (`kAlternativeIndieNewWave`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_NEW_WAVE: &str = "Alternative/Indie|New Wave";
/// `"Alternative/Indie|Punk"` (`kAlternativeIndiePunk`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_PUNK: &str = "Alternative/Indie|Punk";
/// `"Alternative/Indie|College Rock"` (`kAlternativeIndieCollegeRock`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_COLLEGE_ROCK: &str = "Alternative/Indie|College Rock";
/// `"Alternative/Indie|Dark Wave"` (`kAlternativeIndieDarkWave`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_DARK_WAVE: &str = "Alternative/Indie|Dark Wave";
/// `"Alternative/Indie|Hardcore"` (`kAlternativeIndieHardcore`).
pub const MUSICAL_STYLE_ALTERNATIVE_INDIE_HARDCORE: &str = "Alternative/Indie|Hardcore";
/// `"Ambient/ChillOut"` (`kAmbientChillOut`).
pub const MUSICAL_STYLE_AMBIENT_CHILL_OUT: &str = "Ambient/ChillOut";
/// `"Ambient/ChillOut|New Age/Meditation"` (`kAmbientChillOutNewAgeMeditation`).
pub const MUSICAL_STYLE_AMBIENT_CHILL_OUT_NEW_AGE_MEDITATION: &str =
    "Ambient/ChillOut|New Age/Meditation";
/// `"Ambient/ChillOut|Dark Ambient"` (`kAmbientChillOutDarkAmbient`).
pub const MUSICAL_STYLE_AMBIENT_CHILL_OUT_DARK_AMBIENT: &str = "Ambient/ChillOut|Dark Ambient";
/// `"Ambient/ChillOut|Downtempo"` (`kAmbientChillOutDowntempo`).
pub const MUSICAL_STYLE_AMBIENT_CHILL_OUT_DOWNTEMPO: &str = "Ambient/ChillOut|Downtempo";
/// `"Ambient/ChillOut|Lounge"` (`kAmbientChillOutLounge`).
pub const MUSICAL_STYLE_AMBIENT_CHILL_OUT_LOUNGE: &str = "Ambient/ChillOut|Lounge";
/// `"Blues"` (`kBlues`).
pub const MUSICAL_STYLE_BLUES: &str = "Blues";
/// `"Blues|Acoustic Blues"` (`kBluesAcousticBlues`).
pub const MUSICAL_STYLE_BLUES_ACOUSTIC_BLUES: &str = "Blues|Acoustic Blues";
/// `"Blues|Country Blues"` (`kBluesCountryBlues`).
pub const MUSICAL_STYLE_BLUES_COUNTRY_BLUES: &str = "Blues|Country Blues";
/// `"Blues|Electric Blues"` (`kBluesElectricBlues`).
pub const MUSICAL_STYLE_BLUES_ELECTRIC_BLUES: &str = "Blues|Electric Blues";
/// `"Blues|Chicago Blues"` (`kBluesChicagoBlues`).
pub const MUSICAL_STYLE_BLUES_CHICAGO_BLUES: &str = "Blues|Chicago Blues";
/// `"Classical"` (`kClassical`).
pub const MUSICAL_STYLE_CLASSICAL: &str = "Classical";
/// `"Classical|Baroque"` (`kClassicalBaroque`).
pub const MUSICAL_STYLE_CLASSICAL_BAROQUE: &str = "Classical|Baroque";
/// `"Classical|Chamber Music"` (`kClassicalChamberMusic`).
pub const MUSICAL_STYLE_CLASSICAL_CHAMBER_MUSIC: &str = "Classical|Chamber Music";
/// `"Classical|Medieval"` (`kClassicalMedieval`).
pub const MUSICAL_STYLE_CLASSICAL_MEDIEVAL: &str = "Classical|Medieval";
/// `"Classical|Modern Composition"` (`kClassicalModernComposition`).
pub const MUSICAL_STYLE_CLASSICAL_MODERN_COMPOSITION: &str = "Classical|Modern Composition";
/// `"Classical|Opera"` (`kClassicalOpera`).
pub const MUSICAL_STYLE_CLASSICAL_OPERA: &str = "Classical|Opera";
/// `"Classical|Gregorian"` (`kClassicalGregorian`).
pub const MUSICAL_STYLE_CLASSICAL_GREGORIAN: &str = "Classical|Gregorian";
/// `"Classical|Renaissance"` (`kClassicalRenaissance`).
pub const MUSICAL_STYLE_CLASSICAL_RENAISSANCE: &str = "Classical|Renaissance";
/// `"Classical|Classic"` (`kClassicalClassic`).
pub const MUSICAL_STYLE_CLASSICAL_CLASSIC: &str = "Classical|Classic";
/// `"Classical|Romantic"` (`kClassicalRomantic`).
pub const MUSICAL_STYLE_CLASSICAL_ROMANTIC: &str = "Classical|Romantic";
/// `"Classical|Soundtrack"` (`kClassicalSoundtrack`).
pub const MUSICAL_STYLE_CLASSICAL_SOUNDTRACK: &str = "Classical|Soundtrack";
/// `"Country"` (`kCountry`).
pub const MUSICAL_STYLE_COUNTRY: &str = "Country";
/// `"Country|Country/Western"` (`kCountryCountryWestern`).
pub const MUSICAL_STYLE_COUNTRY_COUNTRY_WESTERN: &str = "Country|Country/Western";
/// `"Country|Honky Tonk"` (`kCountryHonkyTonk`).
pub const MUSICAL_STYLE_COUNTRY_HONKY_TONK: &str = "Country|Honky Tonk";
/// `"Country|Urban Cowboy"` (`kCountryUrbanCowboy`).
pub const MUSICAL_STYLE_COUNTRY_URBAN_COWBOY: &str = "Country|Urban Cowboy";
/// `"Country|Bluegrass"` (`kCountryBluegrass`).
pub const MUSICAL_STYLE_COUNTRY_BLUEGRASS: &str = "Country|Bluegrass";
/// `"Country|Americana"` (`kCountryAmericana`).
pub const MUSICAL_STYLE_COUNTRY_AMERICANA: &str = "Country|Americana";
/// `"Country|Squaredance"` (`kCountrySquaredance`).
pub const MUSICAL_STYLE_COUNTRY_SQUAREDANCE: &str = "Country|Squaredance";
/// `"Country|North American Folk"` (`kCountryNorthAmericanFolk`).
pub const MUSICAL_STYLE_COUNTRY_NORTH_AMERICAN_FOLK: &str = "Country|North American Folk";
/// `"Electronica/Dance"` (`kElectronicaDance`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE: &str = "Electronica/Dance";
/// `"Electronica/Dance|Minimal"` (`kElectronicaDanceMinimal`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_MINIMAL: &str = "Electronica/Dance|Minimal";
/// `"Electronica/Dance|Classic House"` (`kElectronicaDanceClassicHouse`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_CLASSIC_HOUSE: &str = "Electronica/Dance|Classic House";
/// `"Electronica/Dance|Elektro House"` (`kElectronicaDanceElektroHouse`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_ELEKTRO_HOUSE: &str = "Electronica/Dance|Elektro House";
/// `"Electronica/Dance|Funky House"` (`kElectronicaDanceFunkyHouse`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_FUNKY_HOUSE: &str = "Electronica/Dance|Funky House";
/// `"Electronica/Dance|Industrial"` (`kElectronicaDanceIndustrial`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_INDUSTRIAL: &str = "Electronica/Dance|Industrial";
/// `"Electronica/Dance|Electronic Body Music"` (`kElectronicaDanceElectronicBodyMusic`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_ELECTRONIC_BODY_MUSIC: &str =
    "Electronica/Dance|Electronic Body Music";
/// `"Electronica/Dance|Trip Hop"` (`kElectronicaDanceTripHop`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_TRIP_HOP: &str = "Electronica/Dance|Trip Hop";
/// `"Electronica/Dance|Techno"` (`kElectronicaDanceTechno`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_TECHNO: &str = "Electronica/Dance|Techno";
/// `"Electronica/Dance|Drum'n'Bass/Jungle"` (`kElectronicaDanceDrumNBassJungle`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_DRUM_N_BASS_JUNGLE: &str =
    "Electronica/Dance|Drum'n'Bass/Jungle";
/// `"Electronica/Dance|Elektro"` (`kElectronicaDanceElektro`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_ELEKTRO: &str = "Electronica/Dance|Elektro";
/// `"Electronica/Dance|Trance"` (`kElectronicaDanceTrance`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_TRANCE: &str = "Electronica/Dance|Trance";
/// `"Electronica/Dance|Dub"` (`kElectronicaDanceDub`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_DUB: &str = "Electronica/Dance|Dub";
/// `"Electronica/Dance|Big Beats"` (`kElectronicaDanceBigBeats`).
pub const MUSICAL_STYLE_ELECTRONICA_DANCE_BIG_BEATS: &str = "Electronica/Dance|Big Beats";
/// `"Experimental"` (`kExperimental`).
pub const MUSICAL_STYLE_EXPERIMENTAL: &str = "Experimental";
/// `"Experimental|New Music"` (`kExperimentalNewMusic`).
pub const MUSICAL_STYLE_EXPERIMENTAL_NEW_MUSIC: &str = "Experimental|New Music";
/// `"Experimental|Free Improvisation"` (`kExperimentalFreeImprovisation`).
pub const MUSICAL_STYLE_EXPERIMENTAL_FREE_IMPROVISATION: &str = "Experimental|Free Improvisation";
/// `"Experimental|Electronic Art Music"` (`kExperimentalElectronicArtMusic`).
pub const MUSICAL_STYLE_EXPERIMENTAL_ELECTRONIC_ART_MUSIC: &str =
    "Experimental|Electronic Art Music";
/// `"Experimental|Noise"` (`kExperimentalNoise`).
pub const MUSICAL_STYLE_EXPERIMENTAL_NOISE: &str = "Experimental|Noise";
/// `"Jazz"` (`kJazz`).
pub const MUSICAL_STYLE_JAZZ: &str = "Jazz";
/// `"Jazz|New Orleans Jazz"` (`kJazzNewOrleansJazz`).
pub const MUSICAL_STYLE_JAZZ_NEW_ORLEANS_JAZZ: &str = "Jazz|New Orleans Jazz";
/// `"Jazz|Traditional Jazz"` (`kJazzTraditionalJazz`).
pub const MUSICAL_STYLE_JAZZ_TRADITIONAL_JAZZ: &str = "Jazz|Traditional Jazz";
/// `"Jazz|Oldtime Jazz/Dixiland"` (`kJazzOldtimeJazzDixiland`).
pub const MUSICAL_STYLE_JAZZ_OLDTIME_JAZZ_DIXILAND: &str = "Jazz|Oldtime Jazz/Dixiland";
/// `"Jazz|Fusion"` (`kJazzFusion`).
pub const MUSICAL_STYLE_JAZZ_FUSION: &str = "Jazz|Fusion";
/// `"Jazz|Avantgarde"` (`kJazzAvantgarde`).
pub const MUSICAL_STYLE_JAZZ_AVANTGARDE: &str = "Jazz|Avantgarde";
/// `"Jazz|Latin Jazz"` (`kJazzLatinJazz`).
pub const MUSICAL_STYLE_JAZZ_LATIN_JAZZ: &str = "Jazz|Latin Jazz";
/// `"Jazz|Free Jazz"` (`kJazzFreeJazz`).
pub const MUSICAL_STYLE_JAZZ_FREE_JAZZ: &str = "Jazz|Free Jazz";
/// `"Jazz|Ragtime"` (`kJazzRagtime`).
pub const MUSICAL_STYLE_JAZZ_RAGTIME: &str = "Jazz|Ragtime";
/// `"Pop"` (`kPop`).
pub const MUSICAL_STYLE_POP: &str = "Pop";
/// `"Pop|Britpop"` (`kPopBritpop`).
pub const MUSICAL_STYLE_POP_BRITPOP: &str = "Pop|Britpop";
/// `"Pop|Pop/Rock"` (`kPopRock`).
pub const MUSICAL_STYLE_POP_ROCK: &str = "Pop|Pop/Rock";
/// `"Pop|Teen Pop"` (`kPopTeenPop`).
pub const MUSICAL_STYLE_POP_TEEN_POP: &str = "Pop|Teen Pop";
/// `"Pop|Chart Dance"` (`kPopChartDance`).
pub const MUSICAL_STYLE_POP_CHART_DANCE: &str = "Pop|Chart Dance";
/// `"Pop|80's Pop"` (`kPop80sPop`).
pub const MUSICAL_STYLE_POP80S_POP: &str = "Pop|80's Pop";
/// `"Pop|Dancehall"` (`kPopDancehall`).
pub const MUSICAL_STYLE_POP_DANCEHALL: &str = "Pop|Dancehall";
/// `"Pop|Disco"` (`kPopDisco`).
pub const MUSICAL_STYLE_POP_DISCO: &str = "Pop|Disco";
/// `"Rock/Metal"` (`kRockMetal`).
pub const MUSICAL_STYLE_ROCK_METAL: &str = "Rock/Metal";
/// `"Rock/Metal|Blues Rock"` (`kRockMetalBluesRock`).
pub const MUSICAL_STYLE_ROCK_METAL_BLUES_ROCK: &str = "Rock/Metal|Blues Rock";
/// `"Rock/Metal|Classic Rock"` (`kRockMetalClassicRock`).
pub const MUSICAL_STYLE_ROCK_METAL_CLASSIC_ROCK: &str = "Rock/Metal|Classic Rock";
/// `"Rock/Metal|Hard Rock"` (`kRockMetalHardRock`).
pub const MUSICAL_STYLE_ROCK_METAL_HARD_ROCK: &str = "Rock/Metal|Hard Rock";
/// `"Rock/Metal|Rock &amp; Roll"` (`kRockMetalRockRoll`).
pub const MUSICAL_STYLE_ROCK_METAL_ROCK_ROLL: &str = "Rock/Metal|Rock &amp; Roll";
/// `"Rock/Metal|Singer/Songwriter"` (`kRockMetalSingerSongwriter`).
pub const MUSICAL_STYLE_ROCK_METAL_SINGER_SONGWRITER: &str = "Rock/Metal|Singer/Songwriter";
/// `"Rock/Metal|Heavy Metal"` (`kRockMetalHeavyMetal`).
pub const MUSICAL_STYLE_ROCK_METAL_HEAVY_METAL: &str = "Rock/Metal|Heavy Metal";
/// `"Rock/Metal|Death/Black Metal"` (`kRockMetalDeathBlackMetal`).
pub const MUSICAL_STYLE_ROCK_METAL_DEATH_BLACK_METAL: &str = "Rock/Metal|Death/Black Metal";
/// `"Rock/Metal|NuMetal"` (`kRockMetalNuMetal`).
pub const MUSICAL_STYLE_ROCK_METAL_NU_METAL: &str = "Rock/Metal|NuMetal";
/// `"Rock/Metal|Reggae"` (`kRockMetalReggae`).
pub const MUSICAL_STYLE_ROCK_METAL_REGGAE: &str = "Rock/Metal|Reggae";
/// `"Rock/Metal|Ballad"` (`kRockMetalBallad`).
pub const MUSICAL_STYLE_ROCK_METAL_BALLAD: &str = "Rock/Metal|Ballad";
/// `"Rock/Metal|Alternative Rock"` (`kRockMetalAlternativeRock`).
pub const MUSICAL_STYLE_ROCK_METAL_ALTERNATIVE_ROCK: &str = "Rock/Metal|Alternative Rock";
/// `"Rock/Metal|Rockabilly"` (`kRockMetalRockabilly`).
pub const MUSICAL_STYLE_ROCK_METAL_ROCKABILLY: &str = "Rock/Metal|Rockabilly";
/// `"Rock/Metal|Thrash Metal"` (`kRockMetalThrashMetal`).
pub const MUSICAL_STYLE_ROCK_METAL_THRASH_METAL: &str = "Rock/Metal|Thrash Metal";
/// `"Rock/Metal|Progressive Rock"` (`kRockMetalProgressiveRock`).
pub const MUSICAL_STYLE_ROCK_METAL_PROGRESSIVE_ROCK: &str = "Rock/Metal|Progressive Rock";
/// `"Urban (Hip-Hop / R&B)"` (`kUrbanHipHopRB`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB: &str = "Urban (Hip-Hop / R&B)";
/// `"Urban (Hip-Hop / R&B)|Classic R&B"` (`kUrbanHipHopRBClassic`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_CLASSIC: &str = "Urban (Hip-Hop / R&B)|Classic R&B";
/// `"Urban (Hip-Hop / R&B)|Modern R&B"` (`kUrbanHipHopRBModern`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_MODERN: &str = "Urban (Hip-Hop / R&B)|Modern R&B";
/// `"Urban (Hip-Hop / R&B)|R&B Pop"` (`kUrbanHipHopRBPop`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_POP: &str = "Urban (Hip-Hop / R&B)|R&B Pop";
/// `"Urban (Hip-Hop / R&B)|WestCoast Hip-Hop"` (`kUrbanHipHopRBWestCoastHipHop`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_WEST_COAST_HIP_HOP: &str =
    "Urban (Hip-Hop / R&B)|WestCoast Hip-Hop";
/// `"Urban (Hip-Hop / R&B)|EastCoast Hip-Hop"` (`kUrbanHipHopRBEastCoastHipHop`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_EAST_COAST_HIP_HOP: &str =
    "Urban (Hip-Hop / R&B)|EastCoast Hip-Hop";
/// `"Urban (Hip-Hop / R&B)|Rap/Hip Hop"` (`kUrbanHipHopRBRapHipHop`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_RAP_HIP_HOP: &str = "Urban (Hip-Hop / R&B)|Rap/Hip Hop";
/// `"Urban (Hip-Hop / R&B)|Soul"` (`kUrbanHipHopRBSoul`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_SOUL: &str = "Urban (Hip-Hop / R&B)|Soul";
/// `"Urban (Hip-Hop / R&B)|Funk"` (`kUrbanHipHopRBFunk`).
pub const MUSICAL_STYLE_URBAN_HIP_HOP_RB_FUNK: &str = "Urban (Hip-Hop / R&B)|Funk";
/// `"World/Ethnic"` (`kWorldEthnic`).
pub const MUSICAL_STYLE_WORLD_ETHNIC: &str = "World/Ethnic";
/// `"World/Ethnic|Africa"` (`kWorldEthnicAfrica`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_AFRICA: &str = "World/Ethnic|Africa";
/// `"World/Ethnic|Asia"` (`kWorldEthnicAsia`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_ASIA: &str = "World/Ethnic|Asia";
/// `"World/Ethnic|Celtic"` (`kWorldEthnicCeltic`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_CELTIC: &str = "World/Ethnic|Celtic";
/// `"World/Ethnic|Europe"` (`kWorldEthnicEurope`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_EUROPE: &str = "World/Ethnic|Europe";
/// `"World/Ethnic|Klezmer"` (`kWorldEthnicKlezmer`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_KLEZMER: &str = "World/Ethnic|Klezmer";
/// `"World/Ethnic|Scandinavia"` (`kWorldEthnicScandinavia`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_SCANDINAVIA: &str = "World/Ethnic|Scandinavia";
/// `"World/Ethnic|Eastern Europe"` (`kWorldEthnicEasternEurope`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_EASTERN_EUROPE: &str = "World/Ethnic|Eastern Europe";
/// `"World/Ethnic|India/Oriental"` (`kWorldEthnicIndiaOriental`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_INDIA_ORIENTAL: &str = "World/Ethnic|India/Oriental";
/// `"World/Ethnic|North America"` (`kWorldEthnicNorthAmerica`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_NORTH_AMERICA: &str = "World/Ethnic|North America";
/// `"World/Ethnic|South America"` (`kWorldEthnicSouthAmerica`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_SOUTH_AMERICA: &str = "World/Ethnic|South America";
/// `"World/Ethnic|Australia"` (`kWorldEthnicAustralia`).
pub const MUSICAL_STYLE_WORLD_ETHNIC_AUSTRALIA: &str = "World/Ethnic|Australia";

// The values of the attribute [`CHARACTER`](super::attributes::CHARACTER) (`MusicalCharacter`); not validated.
/// `"Mono"` (`kMono`).
pub const MUSICAL_CHARACTER_MONO: &str = "Mono";
/// `"Poly"` (`kPoly`).
pub const MUSICAL_CHARACTER_POLY: &str = "Poly";
/// `"Split"` (`kSplit`).
pub const MUSICAL_CHARACTER_SPLIT: &str = "Split";
/// `"Layer"` (`kLayer`).
pub const MUSICAL_CHARACTER_LAYER: &str = "Layer";
/// `"Glide"` (`kGlide`).
pub const MUSICAL_CHARACTER_GLIDE: &str = "Glide";
/// `"Glissando"` (`kGlissando`).
pub const MUSICAL_CHARACTER_GLISSANDO: &str = "Glissando";
/// `"Major"` (`kMajor`).
pub const MUSICAL_CHARACTER_MAJOR: &str = "Major";
/// `"Minor"` (`kMinor`).
pub const MUSICAL_CHARACTER_MINOR: &str = "Minor";
/// `"Single"` (`kSingle`).
pub const MUSICAL_CHARACTER_SINGLE: &str = "Single";
/// `"Ensemble"` (`kEnsemble`).
pub const MUSICAL_CHARACTER_ENSEMBLE: &str = "Ensemble";
/// `"Acoustic"` (`kAcoustic`).
pub const MUSICAL_CHARACTER_ACOUSTIC: &str = "Acoustic";
/// `"Electric"` (`kElectric`).
pub const MUSICAL_CHARACTER_ELECTRIC: &str = "Electric";
/// `"Analog"` (`kAnalog`).
pub const MUSICAL_CHARACTER_ANALOG: &str = "Analog";
/// `"Digital"` (`kDigital`).
pub const MUSICAL_CHARACTER_DIGITAL: &str = "Digital";
/// `"Vintage"` (`kVintage`).
pub const MUSICAL_CHARACTER_VINTAGE: &str = "Vintage";
/// `"Modern"` (`kModern`).
pub const MUSICAL_CHARACTER_MODERN: &str = "Modern";
/// `"Old"` (`kOld`).
pub const MUSICAL_CHARACTER_OLD: &str = "Old";
/// `"New"` (`kNew`).
pub const MUSICAL_CHARACTER_NEW: &str = "New";
/// `"Clean"` (`kClean`).
pub const MUSICAL_CHARACTER_CLEAN: &str = "Clean";
/// `"Distorted"` (`kDistorted`).
pub const MUSICAL_CHARACTER_DISTORTED: &str = "Distorted";
/// `"Dry"` (`kDry`).
pub const MUSICAL_CHARACTER_DRY: &str = "Dry";
/// `"Processed"` (`kProcessed`).
pub const MUSICAL_CHARACTER_PROCESSED: &str = "Processed";
/// `"Harmonic"` (`kHarmonic`).
pub const MUSICAL_CHARACTER_HARMONIC: &str = "Harmonic";
/// `"Dissonant"` (`kDissonant`).
pub const MUSICAL_CHARACTER_DISSONANT: &str = "Dissonant";
/// `"Clear"` (`kClear`).
pub const MUSICAL_CHARACTER_CLEAR: &str = "Clear";
/// `"Noisy"` (`kNoisy`).
pub const MUSICAL_CHARACTER_NOISY: &str = "Noisy";
/// `"Thin"` (`kThin`).
pub const MUSICAL_CHARACTER_THIN: &str = "Thin";
/// `"Rich"` (`kRich`).
pub const MUSICAL_CHARACTER_RICH: &str = "Rich";
/// `"Dark"` (`kDark`).
pub const MUSICAL_CHARACTER_DARK: &str = "Dark";
/// `"Bright"` (`kBright`).
pub const MUSICAL_CHARACTER_BRIGHT: &str = "Bright";
/// `"Cold"` (`kCold`).
pub const MUSICAL_CHARACTER_COLD: &str = "Cold";
/// `"Warm"` (`kWarm`).
pub const MUSICAL_CHARACTER_WARM: &str = "Warm";
/// `"Metallic"` (`kMetallic`).
pub const MUSICAL_CHARACTER_METALLIC: &str = "Metallic";
/// `"Wooden"` (`kWooden`).
pub const MUSICAL_CHARACTER_WOODEN: &str = "Wooden";
/// `"Glass"` (`kGlass`).
pub const MUSICAL_CHARACTER_GLASS: &str = "Glass";
/// `"Plastic"` (`kPlastic`).
pub const MUSICAL_CHARACTER_PLASTIC: &str = "Plastic";
/// `"Percussive"` (`kPercussive`).
pub const MUSICAL_CHARACTER_PERCUSSIVE: &str = "Percussive";
/// `"Soft"` (`kSoft`).
pub const MUSICAL_CHARACTER_SOFT: &str = "Soft";
/// `"Fast"` (`kFast`).
pub const MUSICAL_CHARACTER_FAST: &str = "Fast";
/// `"Slow"` (`kSlow`).
pub const MUSICAL_CHARACTER_SLOW: &str = "Slow";
/// `"Short"` (`kShort`).
pub const MUSICAL_CHARACTER_SHORT: &str = "Short";
/// `"Long"` (`kLong`).
pub const MUSICAL_CHARACTER_LONG: &str = "Long";
/// `"Attack"` (`kAttack`).
pub const MUSICAL_CHARACTER_ATTACK: &str = "Attack";
/// `"Release"` (`kRelease`).
pub const MUSICAL_CHARACTER_RELEASE: &str = "Release";
/// `"Decay"` (`kDecay`).
pub const MUSICAL_CHARACTER_DECAY: &str = "Decay";
/// `"Sustain"` (`kSustain`).
pub const MUSICAL_CHARACTER_SUSTAIN: &str = "Sustain";
/// `"Fast Attack"` (`kFastAttack`).
pub const MUSICAL_CHARACTER_FAST_ATTACK: &str = "Fast Attack";
/// `"Slow Attack"` (`kSlowAttack`).
pub const MUSICAL_CHARACTER_SLOW_ATTACK: &str = "Slow Attack";
/// `"Short Release"` (`kShortRelease`).
pub const MUSICAL_CHARACTER_SHORT_RELEASE: &str = "Short Release";
/// `"Long Release"` (`kLongRelease`).
pub const MUSICAL_CHARACTER_LONG_RELEASE: &str = "Long Release";
/// `"Static"` (`kStatic`).
pub const MUSICAL_CHARACTER_STATIC: &str = "Static";
/// `"Moving"` (`kMoving`).
pub const MUSICAL_CHARACTER_MOVING: &str = "Moving";
/// `"Loop"` (`kLoop`).
pub const MUSICAL_CHARACTER_LOOP: &str = "Loop";
/// `"One Shot"` (`kOneShot`).
pub const MUSICAL_CHARACTER_ONE_SHOT: &str = "One Shot";
