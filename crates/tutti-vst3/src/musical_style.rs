//! The styles of music a preset can say it is for.
//!
//! These are the values of [`preset_attribute::STYLE`](crate::preset_attribute::STYLE). A style and
//! a sub-style are separated by `|`. A plugin may give other strings, and the binding does not
//! check them.
//!
//! # Examples
//!
//! ```
//! use tutti_vst3::musical_style;
//!
//! let (style, sub_style) = musical_style::BLUES_ELECTRIC_BLUES.split_once('|').unwrap();
//! assert_eq!((style, sub_style), (musical_style::BLUES, "Electric Blues"));
//! ```
//!
//! # Specification
//!
//! `MusicalStyle` (`vstpresetkeys.h`).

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
pub const ELECTRONICA_DANCE_ELECTRONIC_BODY_MUSIC: &str = "Electronica/Dance|Electronic Body Music";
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
