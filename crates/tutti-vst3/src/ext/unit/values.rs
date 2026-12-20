//! Generated from `vstpresetkeys.h` (`PresetAttributes`, `MusicalInstrument`, `MusicalStyle`, `MusicalCharacter`).

/// The attributes of a preset or program (`PresetAttributes`, `vstpresetkeys.h`): the `attributeId` of
/// [`program_info`](super::PluginUnits::program_info) and the keys of a stream's attribute list.
pub mod attributes {
    /// `"PlugInName"` (`kPlugInName`).
    pub const PLUG_IN_NAME: &str = "PlugInName";
    /// `"PlugInCategory"` (`kPlugInCategory`).
    pub const PLUG_IN_CATEGORY: &str = "PlugInCategory";
    /// `"MusicalInstrument"` (`kInstrument`).
    pub const INSTRUMENT: &str = "MusicalInstrument";
    /// `"MusicalStyle"` (`kStyle`).
    pub const STYLE: &str = "MusicalStyle";
    /// `"MusicalCharacter"` (`kCharacter`).
    pub const CHARACTER: &str = "MusicalCharacter";
    /// `"StateType"` (`kStateType`).
    pub const STATE_TYPE: &str = "StateType";
    /// `"FilePathString"` (`kFilePathStringType`).
    pub const FILE_PATH_STRING_TYPE: &str = "FilePathString";
    /// `"Name"` (`kName`).
    pub const NAME: &str = "Name";
    /// `"FileName"` (`kFileName`).
    pub const FILE_NAME: &str = "FileName";
}

/// The values of the attribute [`INSTRUMENT`](super::attributes::INSTRUMENT) (`MusicalInstrument`), strings the plugin may
/// give; the binding does not validate them.
pub mod musical_instrument {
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
}

/// The values of the attribute [`STYLE`](super::attributes::STYLE) (`MusicalStyle`); not validated.
pub mod musical_style {
    /// `"Alternative/Indie"` (`kAlternativeIndie`).
    pub const ALTERNATIVE_INDIE: &str = "Alternative/Indie";
    /// `"Alternative/Indie|Goth Rock"` (`kAlternativeIndieGothRock`).
    pub const ALTERNATIVE_INDIE_GOTH_ROCK: &str = "Alternative/Indie|Goth Rock";
    /// `"Alternative/Indie|Grunge"` (`kAlternativeIndieGrunge`).
    pub const ALTERNATIVE_INDIE_GRUNGE: &str = "Alternative/Indie|Grunge";
    /// `"Alternative/Indie|New Wave"` (`kAlternativeIndieNewWave`).
    pub const ALTERNATIVE_INDIE_NEW_WAVE: &str = "Alternative/Indie|New Wave";
    /// `"Alternative/Indie|Punk"` (`kAlternativeIndiePunk`).
    pub const ALTERNATIVE_INDIE_PUNK: &str = "Alternative/Indie|Punk";
    /// `"Alternative/Indie|College Rock"` (`kAlternativeIndieCollegeRock`).
    pub const ALTERNATIVE_INDIE_COLLEGE_ROCK: &str = "Alternative/Indie|College Rock";
    /// `"Alternative/Indie|Dark Wave"` (`kAlternativeIndieDarkWave`).
    pub const ALTERNATIVE_INDIE_DARK_WAVE: &str = "Alternative/Indie|Dark Wave";
    /// `"Alternative/Indie|Hardcore"` (`kAlternativeIndieHardcore`).
    pub const ALTERNATIVE_INDIE_HARDCORE: &str = "Alternative/Indie|Hardcore";
    /// `"Ambient/ChillOut"` (`kAmbientChillOut`).
    pub const AMBIENT_CHILL_OUT: &str = "Ambient/ChillOut";
    /// `"Ambient/ChillOut|New Age/Meditation"` (`kAmbientChillOutNewAgeMeditation`).
    pub const AMBIENT_CHILL_OUT_NEW_AGE_MEDITATION: &str = "Ambient/ChillOut|New Age/Meditation";
    /// `"Ambient/ChillOut|Dark Ambient"` (`kAmbientChillOutDarkAmbient`).
    pub const AMBIENT_CHILL_OUT_DARK_AMBIENT: &str = "Ambient/ChillOut|Dark Ambient";
    /// `"Ambient/ChillOut|Downtempo"` (`kAmbientChillOutDowntempo`).
    pub const AMBIENT_CHILL_OUT_DOWNTEMPO: &str = "Ambient/ChillOut|Downtempo";
    /// `"Ambient/ChillOut|Lounge"` (`kAmbientChillOutLounge`).
    pub const AMBIENT_CHILL_OUT_LOUNGE: &str = "Ambient/ChillOut|Lounge";
    /// `"Blues"` (`kBlues`).
    pub const BLUES: &str = "Blues";
    /// `"Blues|Acoustic Blues"` (`kBluesAcousticBlues`).
    pub const BLUES_ACOUSTIC_BLUES: &str = "Blues|Acoustic Blues";
    /// `"Blues|Country Blues"` (`kBluesCountryBlues`).
    pub const BLUES_COUNTRY_BLUES: &str = "Blues|Country Blues";
    /// `"Blues|Electric Blues"` (`kBluesElectricBlues`).
    pub const BLUES_ELECTRIC_BLUES: &str = "Blues|Electric Blues";
    /// `"Blues|Chicago Blues"` (`kBluesChicagoBlues`).
    pub const BLUES_CHICAGO_BLUES: &str = "Blues|Chicago Blues";
    /// `"Classical"` (`kClassical`).
    pub const CLASSICAL: &str = "Classical";
    /// `"Classical|Baroque"` (`kClassicalBaroque`).
    pub const CLASSICAL_BAROQUE: &str = "Classical|Baroque";
    /// `"Classical|Chamber Music"` (`kClassicalChamberMusic`).
    pub const CLASSICAL_CHAMBER_MUSIC: &str = "Classical|Chamber Music";
    /// `"Classical|Medieval"` (`kClassicalMedieval`).
    pub const CLASSICAL_MEDIEVAL: &str = "Classical|Medieval";
    /// `"Classical|Modern Composition"` (`kClassicalModernComposition`).
    pub const CLASSICAL_MODERN_COMPOSITION: &str = "Classical|Modern Composition";
    /// `"Classical|Opera"` (`kClassicalOpera`).
    pub const CLASSICAL_OPERA: &str = "Classical|Opera";
    /// `"Classical|Gregorian"` (`kClassicalGregorian`).
    pub const CLASSICAL_GREGORIAN: &str = "Classical|Gregorian";
    /// `"Classical|Renaissance"` (`kClassicalRenaissance`).
    pub const CLASSICAL_RENAISSANCE: &str = "Classical|Renaissance";
    /// `"Classical|Classic"` (`kClassicalClassic`).
    pub const CLASSICAL_CLASSIC: &str = "Classical|Classic";
    /// `"Classical|Romantic"` (`kClassicalRomantic`).
    pub const CLASSICAL_ROMANTIC: &str = "Classical|Romantic";
    /// `"Classical|Soundtrack"` (`kClassicalSoundtrack`).
    pub const CLASSICAL_SOUNDTRACK: &str = "Classical|Soundtrack";
    /// `"Country"` (`kCountry`).
    pub const COUNTRY: &str = "Country";
    /// `"Country|Country/Western"` (`kCountryCountryWestern`).
    pub const COUNTRY_COUNTRY_WESTERN: &str = "Country|Country/Western";
    /// `"Country|Honky Tonk"` (`kCountryHonkyTonk`).
    pub const COUNTRY_HONKY_TONK: &str = "Country|Honky Tonk";
    /// `"Country|Urban Cowboy"` (`kCountryUrbanCowboy`).
    pub const COUNTRY_URBAN_COWBOY: &str = "Country|Urban Cowboy";
    /// `"Country|Bluegrass"` (`kCountryBluegrass`).
    pub const COUNTRY_BLUEGRASS: &str = "Country|Bluegrass";
    /// `"Country|Americana"` (`kCountryAmericana`).
    pub const COUNTRY_AMERICANA: &str = "Country|Americana";
    /// `"Country|Squaredance"` (`kCountrySquaredance`).
    pub const COUNTRY_SQUAREDANCE: &str = "Country|Squaredance";
    /// `"Country|North American Folk"` (`kCountryNorthAmericanFolk`).
    pub const COUNTRY_NORTH_AMERICAN_FOLK: &str = "Country|North American Folk";
    /// `"Electronica/Dance"` (`kElectronicaDance`).
    pub const ELECTRONICA_DANCE: &str = "Electronica/Dance";
    /// `"Electronica/Dance|Minimal"` (`kElectronicaDanceMinimal`).
    pub const ELECTRONICA_DANCE_MINIMAL: &str = "Electronica/Dance|Minimal";
    /// `"Electronica/Dance|Classic House"` (`kElectronicaDanceClassicHouse`).
    pub const ELECTRONICA_DANCE_CLASSIC_HOUSE: &str = "Electronica/Dance|Classic House";
    /// `"Electronica/Dance|Elektro House"` (`kElectronicaDanceElektroHouse`).
    pub const ELECTRONICA_DANCE_ELEKTRO_HOUSE: &str = "Electronica/Dance|Elektro House";
    /// `"Electronica/Dance|Funky House"` (`kElectronicaDanceFunkyHouse`).
    pub const ELECTRONICA_DANCE_FUNKY_HOUSE: &str = "Electronica/Dance|Funky House";
    /// `"Electronica/Dance|Industrial"` (`kElectronicaDanceIndustrial`).
    pub const ELECTRONICA_DANCE_INDUSTRIAL: &str = "Electronica/Dance|Industrial";
    /// `"Electronica/Dance|Electronic Body Music"` (`kElectronicaDanceElectronicBodyMusic`).
    pub const ELECTRONICA_DANCE_ELECTRONIC_BODY_MUSIC: &str =
        "Electronica/Dance|Electronic Body Music";
    /// `"Electronica/Dance|Trip Hop"` (`kElectronicaDanceTripHop`).
    pub const ELECTRONICA_DANCE_TRIP_HOP: &str = "Electronica/Dance|Trip Hop";
    /// `"Electronica/Dance|Techno"` (`kElectronicaDanceTechno`).
    pub const ELECTRONICA_DANCE_TECHNO: &str = "Electronica/Dance|Techno";
    /// `"Electronica/Dance|Drum'n'Bass/Jungle"` (`kElectronicaDanceDrumNBassJungle`).
    pub const ELECTRONICA_DANCE_DRUM_N_BASS_JUNGLE: &str = "Electronica/Dance|Drum'n'Bass/Jungle";
    /// `"Electronica/Dance|Elektro"` (`kElectronicaDanceElektro`).
    pub const ELECTRONICA_DANCE_ELEKTRO: &str = "Electronica/Dance|Elektro";
    /// `"Electronica/Dance|Trance"` (`kElectronicaDanceTrance`).
    pub const ELECTRONICA_DANCE_TRANCE: &str = "Electronica/Dance|Trance";
    /// `"Electronica/Dance|Dub"` (`kElectronicaDanceDub`).
    pub const ELECTRONICA_DANCE_DUB: &str = "Electronica/Dance|Dub";
    /// `"Electronica/Dance|Big Beats"` (`kElectronicaDanceBigBeats`).
    pub const ELECTRONICA_DANCE_BIG_BEATS: &str = "Electronica/Dance|Big Beats";
    /// `"Experimental"` (`kExperimental`).
    pub const EXPERIMENTAL: &str = "Experimental";
    /// `"Experimental|New Music"` (`kExperimentalNewMusic`).
    pub const EXPERIMENTAL_NEW_MUSIC: &str = "Experimental|New Music";
    /// `"Experimental|Free Improvisation"` (`kExperimentalFreeImprovisation`).
    pub const EXPERIMENTAL_FREE_IMPROVISATION: &str = "Experimental|Free Improvisation";
    /// `"Experimental|Electronic Art Music"` (`kExperimentalElectronicArtMusic`).
    pub const EXPERIMENTAL_ELECTRONIC_ART_MUSIC: &str = "Experimental|Electronic Art Music";
    /// `"Experimental|Noise"` (`kExperimentalNoise`).
    pub const EXPERIMENTAL_NOISE: &str = "Experimental|Noise";
    /// `"Jazz"` (`kJazz`).
    pub const JAZZ: &str = "Jazz";
    /// `"Jazz|New Orleans Jazz"` (`kJazzNewOrleansJazz`).
    pub const JAZZ_NEW_ORLEANS_JAZZ: &str = "Jazz|New Orleans Jazz";
    /// `"Jazz|Traditional Jazz"` (`kJazzTraditionalJazz`).
    pub const JAZZ_TRADITIONAL_JAZZ: &str = "Jazz|Traditional Jazz";
    /// `"Jazz|Oldtime Jazz/Dixiland"` (`kJazzOldtimeJazzDixiland`).
    pub const JAZZ_OLDTIME_JAZZ_DIXILAND: &str = "Jazz|Oldtime Jazz/Dixiland";
    /// `"Jazz|Fusion"` (`kJazzFusion`).
    pub const JAZZ_FUSION: &str = "Jazz|Fusion";
    /// `"Jazz|Avantgarde"` (`kJazzAvantgarde`).
    pub const JAZZ_AVANTGARDE: &str = "Jazz|Avantgarde";
    /// `"Jazz|Latin Jazz"` (`kJazzLatinJazz`).
    pub const JAZZ_LATIN_JAZZ: &str = "Jazz|Latin Jazz";
    /// `"Jazz|Free Jazz"` (`kJazzFreeJazz`).
    pub const JAZZ_FREE_JAZZ: &str = "Jazz|Free Jazz";
    /// `"Jazz|Ragtime"` (`kJazzRagtime`).
    pub const JAZZ_RAGTIME: &str = "Jazz|Ragtime";
    /// `"Pop"` (`kPop`).
    pub const POP: &str = "Pop";
    /// `"Pop|Britpop"` (`kPopBritpop`).
    pub const POP_BRITPOP: &str = "Pop|Britpop";
    /// `"Pop|Pop/Rock"` (`kPopRock`).
    pub const POP_ROCK: &str = "Pop|Pop/Rock";
    /// `"Pop|Teen Pop"` (`kPopTeenPop`).
    pub const POP_TEEN_POP: &str = "Pop|Teen Pop";
    /// `"Pop|Chart Dance"` (`kPopChartDance`).
    pub const POP_CHART_DANCE: &str = "Pop|Chart Dance";
    /// `"Pop|80's Pop"` (`kPop80sPop`).
    pub const POP80S_POP: &str = "Pop|80's Pop";
    /// `"Pop|Dancehall"` (`kPopDancehall`).
    pub const POP_DANCEHALL: &str = "Pop|Dancehall";
    /// `"Pop|Disco"` (`kPopDisco`).
    pub const POP_DISCO: &str = "Pop|Disco";
    /// `"Rock/Metal"` (`kRockMetal`).
    pub const ROCK_METAL: &str = "Rock/Metal";
    /// `"Rock/Metal|Blues Rock"` (`kRockMetalBluesRock`).
    pub const ROCK_METAL_BLUES_ROCK: &str = "Rock/Metal|Blues Rock";
    /// `"Rock/Metal|Classic Rock"` (`kRockMetalClassicRock`).
    pub const ROCK_METAL_CLASSIC_ROCK: &str = "Rock/Metal|Classic Rock";
    /// `"Rock/Metal|Hard Rock"` (`kRockMetalHardRock`).
    pub const ROCK_METAL_HARD_ROCK: &str = "Rock/Metal|Hard Rock";
    /// `"Rock/Metal|Rock &amp; Roll"` (`kRockMetalRockRoll`).
    pub const ROCK_METAL_ROCK_ROLL: &str = "Rock/Metal|Rock &amp; Roll";
    /// `"Rock/Metal|Singer/Songwriter"` (`kRockMetalSingerSongwriter`).
    pub const ROCK_METAL_SINGER_SONGWRITER: &str = "Rock/Metal|Singer/Songwriter";
    /// `"Rock/Metal|Heavy Metal"` (`kRockMetalHeavyMetal`).
    pub const ROCK_METAL_HEAVY_METAL: &str = "Rock/Metal|Heavy Metal";
    /// `"Rock/Metal|Death/Black Metal"` (`kRockMetalDeathBlackMetal`).
    pub const ROCK_METAL_DEATH_BLACK_METAL: &str = "Rock/Metal|Death/Black Metal";
    /// `"Rock/Metal|NuMetal"` (`kRockMetalNuMetal`).
    pub const ROCK_METAL_NU_METAL: &str = "Rock/Metal|NuMetal";
    /// `"Rock/Metal|Reggae"` (`kRockMetalReggae`).
    pub const ROCK_METAL_REGGAE: &str = "Rock/Metal|Reggae";
    /// `"Rock/Metal|Ballad"` (`kRockMetalBallad`).
    pub const ROCK_METAL_BALLAD: &str = "Rock/Metal|Ballad";
    /// `"Rock/Metal|Alternative Rock"` (`kRockMetalAlternativeRock`).
    pub const ROCK_METAL_ALTERNATIVE_ROCK: &str = "Rock/Metal|Alternative Rock";
    /// `"Rock/Metal|Rockabilly"` (`kRockMetalRockabilly`).
    pub const ROCK_METAL_ROCKABILLY: &str = "Rock/Metal|Rockabilly";
    /// `"Rock/Metal|Thrash Metal"` (`kRockMetalThrashMetal`).
    pub const ROCK_METAL_THRASH_METAL: &str = "Rock/Metal|Thrash Metal";
    /// `"Rock/Metal|Progressive Rock"` (`kRockMetalProgressiveRock`).
    pub const ROCK_METAL_PROGRESSIVE_ROCK: &str = "Rock/Metal|Progressive Rock";
    /// `"Urban (Hip-Hop / R&B)"` (`kUrbanHipHopRB`).
    pub const URBAN_HIP_HOP_RB: &str = "Urban (Hip-Hop / R&B)";
    /// `"Urban (Hip-Hop / R&B)|Classic R&B"` (`kUrbanHipHopRBClassic`).
    pub const URBAN_HIP_HOP_RB_CLASSIC: &str = "Urban (Hip-Hop / R&B)|Classic R&B";
    /// `"Urban (Hip-Hop / R&B)|Modern R&B"` (`kUrbanHipHopRBModern`).
    pub const URBAN_HIP_HOP_RB_MODERN: &str = "Urban (Hip-Hop / R&B)|Modern R&B";
    /// `"Urban (Hip-Hop / R&B)|R&B Pop"` (`kUrbanHipHopRBPop`).
    pub const URBAN_HIP_HOP_RB_POP: &str = "Urban (Hip-Hop / R&B)|R&B Pop";
    /// `"Urban (Hip-Hop / R&B)|WestCoast Hip-Hop"` (`kUrbanHipHopRBWestCoastHipHop`).
    pub const URBAN_HIP_HOP_RB_WEST_COAST_HIP_HOP: &str = "Urban (Hip-Hop / R&B)|WestCoast Hip-Hop";
    /// `"Urban (Hip-Hop / R&B)|EastCoast Hip-Hop"` (`kUrbanHipHopRBEastCoastHipHop`).
    pub const URBAN_HIP_HOP_RB_EAST_COAST_HIP_HOP: &str = "Urban (Hip-Hop / R&B)|EastCoast Hip-Hop";
    /// `"Urban (Hip-Hop / R&B)|Rap/Hip Hop"` (`kUrbanHipHopRBRapHipHop`).
    pub const URBAN_HIP_HOP_RB_RAP_HIP_HOP: &str = "Urban (Hip-Hop / R&B)|Rap/Hip Hop";
    /// `"Urban (Hip-Hop / R&B)|Soul"` (`kUrbanHipHopRBSoul`).
    pub const URBAN_HIP_HOP_RB_SOUL: &str = "Urban (Hip-Hop / R&B)|Soul";
    /// `"Urban (Hip-Hop / R&B)|Funk"` (`kUrbanHipHopRBFunk`).
    pub const URBAN_HIP_HOP_RB_FUNK: &str = "Urban (Hip-Hop / R&B)|Funk";
    /// `"World/Ethnic"` (`kWorldEthnic`).
    pub const WORLD_ETHNIC: &str = "World/Ethnic";
    /// `"World/Ethnic|Africa"` (`kWorldEthnicAfrica`).
    pub const WORLD_ETHNIC_AFRICA: &str = "World/Ethnic|Africa";
    /// `"World/Ethnic|Asia"` (`kWorldEthnicAsia`).
    pub const WORLD_ETHNIC_ASIA: &str = "World/Ethnic|Asia";
    /// `"World/Ethnic|Celtic"` (`kWorldEthnicCeltic`).
    pub const WORLD_ETHNIC_CELTIC: &str = "World/Ethnic|Celtic";
    /// `"World/Ethnic|Europe"` (`kWorldEthnicEurope`).
    pub const WORLD_ETHNIC_EUROPE: &str = "World/Ethnic|Europe";
    /// `"World/Ethnic|Klezmer"` (`kWorldEthnicKlezmer`).
    pub const WORLD_ETHNIC_KLEZMER: &str = "World/Ethnic|Klezmer";
    /// `"World/Ethnic|Scandinavia"` (`kWorldEthnicScandinavia`).
    pub const WORLD_ETHNIC_SCANDINAVIA: &str = "World/Ethnic|Scandinavia";
    /// `"World/Ethnic|Eastern Europe"` (`kWorldEthnicEasternEurope`).
    pub const WORLD_ETHNIC_EASTERN_EUROPE: &str = "World/Ethnic|Eastern Europe";
    /// `"World/Ethnic|India/Oriental"` (`kWorldEthnicIndiaOriental`).
    pub const WORLD_ETHNIC_INDIA_ORIENTAL: &str = "World/Ethnic|India/Oriental";
    /// `"World/Ethnic|North America"` (`kWorldEthnicNorthAmerica`).
    pub const WORLD_ETHNIC_NORTH_AMERICA: &str = "World/Ethnic|North America";
    /// `"World/Ethnic|South America"` (`kWorldEthnicSouthAmerica`).
    pub const WORLD_ETHNIC_SOUTH_AMERICA: &str = "World/Ethnic|South America";
    /// `"World/Ethnic|Australia"` (`kWorldEthnicAustralia`).
    pub const WORLD_ETHNIC_AUSTRALIA: &str = "World/Ethnic|Australia";
}

/// The values of the attribute [`CHARACTER`](super::attributes::CHARACTER) (`MusicalCharacter`); not validated.
pub mod musical_character {
    /// `"Mono"` (`kMono`).
    pub const MONO: &str = "Mono";
    /// `"Poly"` (`kPoly`).
    pub const POLY: &str = "Poly";
    /// `"Split"` (`kSplit`).
    pub const SPLIT: &str = "Split";
    /// `"Layer"` (`kLayer`).
    pub const LAYER: &str = "Layer";
    /// `"Glide"` (`kGlide`).
    pub const GLIDE: &str = "Glide";
    /// `"Glissando"` (`kGlissando`).
    pub const GLISSANDO: &str = "Glissando";
    /// `"Major"` (`kMajor`).
    pub const MAJOR: &str = "Major";
    /// `"Minor"` (`kMinor`).
    pub const MINOR: &str = "Minor";
    /// `"Single"` (`kSingle`).
    pub const SINGLE: &str = "Single";
    /// `"Ensemble"` (`kEnsemble`).
    pub const ENSEMBLE: &str = "Ensemble";
    /// `"Acoustic"` (`kAcoustic`).
    pub const ACOUSTIC: &str = "Acoustic";
    /// `"Electric"` (`kElectric`).
    pub const ELECTRIC: &str = "Electric";
    /// `"Analog"` (`kAnalog`).
    pub const ANALOG: &str = "Analog";
    /// `"Digital"` (`kDigital`).
    pub const DIGITAL: &str = "Digital";
    /// `"Vintage"` (`kVintage`).
    pub const VINTAGE: &str = "Vintage";
    /// `"Modern"` (`kModern`).
    pub const MODERN: &str = "Modern";
    /// `"Old"` (`kOld`).
    pub const OLD: &str = "Old";
    /// `"New"` (`kNew`).
    pub const NEW: &str = "New";
    /// `"Clean"` (`kClean`).
    pub const CLEAN: &str = "Clean";
    /// `"Distorted"` (`kDistorted`).
    pub const DISTORTED: &str = "Distorted";
    /// `"Dry"` (`kDry`).
    pub const DRY: &str = "Dry";
    /// `"Processed"` (`kProcessed`).
    pub const PROCESSED: &str = "Processed";
    /// `"Harmonic"` (`kHarmonic`).
    pub const HARMONIC: &str = "Harmonic";
    /// `"Dissonant"` (`kDissonant`).
    pub const DISSONANT: &str = "Dissonant";
    /// `"Clear"` (`kClear`).
    pub const CLEAR: &str = "Clear";
    /// `"Noisy"` (`kNoisy`).
    pub const NOISY: &str = "Noisy";
    /// `"Thin"` (`kThin`).
    pub const THIN: &str = "Thin";
    /// `"Rich"` (`kRich`).
    pub const RICH: &str = "Rich";
    /// `"Dark"` (`kDark`).
    pub const DARK: &str = "Dark";
    /// `"Bright"` (`kBright`).
    pub const BRIGHT: &str = "Bright";
    /// `"Cold"` (`kCold`).
    pub const COLD: &str = "Cold";
    /// `"Warm"` (`kWarm`).
    pub const WARM: &str = "Warm";
    /// `"Metallic"` (`kMetallic`).
    pub const METALLIC: &str = "Metallic";
    /// `"Wooden"` (`kWooden`).
    pub const WOODEN: &str = "Wooden";
    /// `"Glass"` (`kGlass`).
    pub const GLASS: &str = "Glass";
    /// `"Plastic"` (`kPlastic`).
    pub const PLASTIC: &str = "Plastic";
    /// `"Percussive"` (`kPercussive`).
    pub const PERCUSSIVE: &str = "Percussive";
    /// `"Soft"` (`kSoft`).
    pub const SOFT: &str = "Soft";
    /// `"Fast"` (`kFast`).
    pub const FAST: &str = "Fast";
    /// `"Slow"` (`kSlow`).
    pub const SLOW: &str = "Slow";
    /// `"Short"` (`kShort`).
    pub const SHORT: &str = "Short";
    /// `"Long"` (`kLong`).
    pub const LONG: &str = "Long";
    /// `"Attack"` (`kAttack`).
    pub const ATTACK: &str = "Attack";
    /// `"Release"` (`kRelease`).
    pub const RELEASE: &str = "Release";
    /// `"Decay"` (`kDecay`).
    pub const DECAY: &str = "Decay";
    /// `"Sustain"` (`kSustain`).
    pub const SUSTAIN: &str = "Sustain";
    /// `"Fast Attack"` (`kFastAttack`).
    pub const FAST_ATTACK: &str = "Fast Attack";
    /// `"Slow Attack"` (`kSlowAttack`).
    pub const SLOW_ATTACK: &str = "Slow Attack";
    /// `"Short Release"` (`kShortRelease`).
    pub const SHORT_RELEASE: &str = "Short Release";
    /// `"Long Release"` (`kLongRelease`).
    pub const LONG_RELEASE: &str = "Long Release";
    /// `"Static"` (`kStatic`).
    pub const STATIC: &str = "Static";
    /// `"Moving"` (`kMoving`).
    pub const MOVING: &str = "Moving";
    /// `"Loop"` (`kLoop`).
    pub const LOOP: &str = "Loop";
    /// `"One Shot"` (`kOneShot`).
    pub const ONE_SHOT: &str = "One Shot";
}
