use std::fmt;
use std::str::FromStr;

use tutti_buffers::ChannelCount;
use tutti_param::ParamId;
use tutti_units::Unit;
use tutti_vst3_sys::Steinberg::TUID;

/// The SDK's `INLINE_UID (a, b, c, d)`: a class id from the four 32-bit words of its declaration.
///
/// The byte order of the result is the platform's (the SDK's `COM_COMPATIBLE`), as in the SDK.
#[must_use]
pub const fn inline_uid(a: u32, b: u32, c: u32, d: u32) -> ClassId {
    ClassId::from_tuid(tutti_vst3_sys::uid(a, b, c, d))
}

/// Exchanges the in-memory and the printed (`FUID::toString`) order of a `TUID`'s bytes. On Windows the
/// `GUID`'s three leading fields are little-endian integers in memory and are printed as integers; elsewhere the
/// two orders are the same. It is its own inverse.
const fn swap_guid(b: [u8; 16]) -> [u8; 16] {
    if cfg!(windows) {
        [
            b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6], b[8], b[9], b[10], b[11], b[12], b[13],
            b[14], b[15],
        ]
    } else {
        b
    }
}

// `c_char` is `i8` on some targets and `u8` on others.
#[allow(clippy::unnecessary_cast)]
const fn tuid_bytes(tuid: TUID) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = tuid[i] as u8;
        i += 1;
    }
    out
}

/// The id of a class a factory creates: 16 bytes (a `TUID`) in the platform's byte order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(into = "String", try_from = "String"))]
pub struct ClassId([u8; 16]);

impl ClassId {
    /// A class id from the bytes of a `TUID`, as they are in memory on this platform.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub(crate) const fn from_tuid(tuid: TUID) -> Self {
        Self(tuid_bytes(tuid))
    }

    /// A class id from its 16 bytes in the order they are printed (`FUID::toString`, `moduleinfo.json`):
    /// the big-endian bytes of the four `u32`s [`inline_uid`] takes. The same bytes give the same id on
    /// every platform, as the same text does.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ClassId;
    ///
    /// let id = ClassId::from_be_bytes(0xE831FF31_F2D54301_928EBBEE_25697802_u128.to_be_bytes());
    /// assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
    /// ```
    #[must_use]
    pub const fn from_be_bytes(bytes: [u8; 16]) -> Self {
        Self(swap_guid(bytes))
    }

    /// The bytes of the `TUID`, as they are in memory on this platform.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }

    // `c_char` is `i8` on some targets and `u8` on others.
    #[allow(clippy::cast_possible_wrap, clippy::unnecessary_cast)]
    pub(crate) fn to_tuid(self) -> TUID {
        self.0.map(|b| b as std::ffi::c_char)
    }
}

impl fmt::Debug for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClassId({self})")
    }
}

impl fmt::Display for ClassId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in swap_guid(self.0) {
            write!(f, "{byte:02X}")?;
        }
        Ok(())
    }
}

impl From<[u8; 16]> for ClassId {
    /// As [`from_bytes`](ClassId::from_bytes).
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl From<ClassId> for [u8; 16] {
    /// As [`to_bytes`](ClassId::to_bytes).
    fn from(id: ClassId) -> Self {
        id.0
    }
}

/// The text is not 32 hexadecimal characters: the error of [`ClassId`]'s [`FromStr`] and of [`InterfaceId`]'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("an id is 32 hexadecimal characters")]
pub struct ParseIdError;

/// Reads `FUID::toString`'s text: exactly 32 hexadecimal digits, upper or lower case, and nothing else (no
/// sign, no separator, no whitespace). The same text gives the same id on every platform.
///
/// # Errors
///
/// [`ParseIdError`] for any other text.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ClassId;
///
/// let id: ClassId = "e831ff31f2d54301928ebbee25697802".parse()?;
/// assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
/// assert!("E831FF31-F2D5-4301-928E-BBEE25697802".parse::<ClassId>().is_err());
/// # Ok::<(), tutti_vst3::ParseIdError>(())
/// ```
impl FromStr for ClassId {
    type Err = ParseIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 32 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ParseIdError);
        }
        let mut printed = [0u8; 16];
        for (i, byte) in printed.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| ParseIdError)?;
        }
        Ok(Self::from_be_bytes(printed))
    }
}

#[cfg(feature = "serde")]
impl From<InterfaceId> for String {
    fn from(id: InterfaceId) -> String {
        id.to_string()
    }
}

#[cfg(feature = "serde")]
impl TryFrom<String> for InterfaceId {
    type Error = ParseIdError;

    fn try_from(text: String) -> Result<Self, ParseIdError> {
        text.parse()
    }
}

#[cfg(feature = "serde")]
impl From<ClassId> for String {
    fn from(id: ClassId) -> String {
        id.to_string()
    }
}

#[cfg(feature = "serde")]
impl TryFrom<String> for ClassId {
    type Error = ParseIdError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// The id of an interface: 16 bytes (a `TUID`) in the platform's byte order. The generated bindings carry
/// every interface's id; this type names one to ask a plugin for, as
/// [`Plugin::raw_component_interface`](crate::Plugin::raw_component_interface) does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(into = "String", try_from = "String"))]
pub struct InterfaceId([u8; 16]);

impl InterfaceId {
    /// An interface id from the bytes of a `TUID`, as they are in memory on this platform.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The SDK's `INLINE_UID (a, b, c, d)` for an interface: the same bytes [`inline_uid`] gives a class id.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{InterfaceId, inline_uid};
    ///
    /// let id = InterfaceId::from_inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
    /// assert_eq!(id.to_bytes(), inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802).to_bytes());
    /// ```
    #[must_use]
    pub const fn from_inline_uid(a: u32, b: u32, c: u32, d: u32) -> Self {
        Self(tuid_bytes(tutti_vst3_sys::uid(a, b, c, d)))
    }

    /// The interface id of the 16 bytes its text names, in the order of the text (as
    /// [`ClassId::from_be_bytes`]).
    ///
    /// ```
    /// use tutti_vst3::InterfaceId;
    ///
    /// let id = InterfaceId::from_be_bytes(0xE831FF31_F2D54301_928EBBEE_25697802_u128.to_be_bytes());
    /// assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
    /// ```
    #[must_use]
    pub const fn from_be_bytes(bytes: [u8; 16]) -> Self {
        Self(swap_guid(bytes))
    }

    /// The bytes of the `TUID`, as they are in memory on this platform.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0
    }
}

impl From<[u8; 16]> for InterfaceId {
    /// As [`from_bytes`](InterfaceId::from_bytes).
    fn from(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl From<InterfaceId> for [u8; 16] {
    /// As [`to_bytes`](InterfaceId::to_bytes).
    fn from(id: InterfaceId) -> Self {
        id.0
    }
}

impl fmt::Display for InterfaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&ClassId(self.0), f)
    }
}

/// Reads an interface id from the text [`ClassId`] reads (and `Display` writes): 32 hexadecimal digits.
///
/// # Errors
///
/// [`ParseIdError`] for any other text: a `TUID` has the same text form whatever it names.
impl FromStr for InterfaceId {
    type Err = ParseIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<ClassId>().map(|id| Self(id.0))
    }
}

impl fmt::Debug for InterfaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InterfaceId({})", ClassId(self.0))
    }
}

/// A speaker arrangement: one bit per speaker (`SpeakerArrangement`, `vstspeaker.h`).
///
/// The bits in ascending order are the channels in order. The binding names only [`EMPTY`](Self::EMPTY),
/// [`LEFT`](Self::LEFT), [`MONO`](Self::MONO) and [`STEREO`](Self::STEREO); any other arrangement is its bits,
/// from `from_bits`. A mask of 0 is no speaker. A mask and a
/// [`ChannelMap`](tutti_buffers::ChannelMap) convert into each other (`From` and `TryFrom`), which is how to read
/// which speaker each channel feeds.
///
/// # Examples
///
/// ```
/// use tutti_vst3::SpeakerMask;
///
/// // `k30Cine`: L, R and C are bits 0, 1 and 2.
/// let three = SpeakerMask::from_bits(0b111);
/// assert_eq!(three.channels().count(), 3);
/// assert_eq!(SpeakerMask::STEREO.channels(), tutti_vst3::tutti_buffers::ChannelCount::STEREO);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct SpeakerMask(u64);

impl fmt::Display for SpeakerMask {
    /// The speakers as a hexadecimal number, `0x3` for stereo.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}

impl SpeakerMask {
    /// No speaker.
    pub const EMPTY: Self = Self(0);
    /// One speaker, the left channel of a stereo pair: bit 0 (`kSpeakerL`).
    pub const LEFT: Self = Self(1);
    /// Mono: the one center speaker, bit 19 (`kSpeakerM`).
    pub const MONO: Self = Self(1 << 19);
    /// Stereo: left and right (`kStereo`).
    pub const STEREO: Self = Self(0b11);

    /// A mask from its bits (every `u64` is an arrangement).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// The bits.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// The channels the arrangement has: one per set bit (at most 64).
    #[must_use]
    pub const fn channels(self) -> ChannelCount {
        // `count_ones` of a `u64` is at most 64, which fits a `u16`.
        ChannelCount::from_count(self.0.count_ones() as u16)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_class_id_is_exactly_32_hexadecimal_digits() {
        // `u8::from_str_radix` takes a sign: `+1` pairs must not pass for hexadecimal digits.
        let signed = "+1".repeat(16);
        assert_eq!(signed.len(), 32);
        assert_eq!(signed.parse::<ClassId>(), Err(ParseIdError));
        assert!("-1".repeat(16).parse::<ClassId>().is_err());
        assert!(format!("{}é", "A".repeat(30)).parse::<ClassId>().is_err());
        assert!(" ".repeat(32).parse::<ClassId>().is_err());
        assert!(
            "e831ff31f2d54301928ebbee25697802"
                .parse::<ClassId>()
                .is_ok()
        );
    }

    use super::*;

    #[test]
    fn the_text_form_is_the_same_on_every_platform() {
        let id = inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
        assert_eq!(id.to_string(), "E831FF31F2D54301928EBBEE25697802");
        assert_eq!(id.to_string().parse::<ClassId>(), Ok(id));
    }

    #[test]
    fn printed_bytes_are_the_id_the_text_names() {
        let printed: [u8; 16] = [
            0xE8, 0x31, 0xFF, 0x31, 0xF2, 0xD5, 0x43, 0x01, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69,
            0x78, 0x02,
        ];
        assert_eq!(
            ClassId::from_be_bytes(printed),
            inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802)
        );
    }

    #[test]
    fn the_byte_order_is_the_platforms() {
        let id = inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
        let first = id.to_bytes()[0];
        assert_eq!(first, if cfg!(windows) { 0x31 } else { 0xE8 });
    }

    #[test]
    fn a_bad_text_is_refused() {
        assert_eq!("".parse::<ClassId>(), Err(ParseIdError));
        assert_eq!("ZZ".repeat(16).parse::<ClassId>(), Err(ParseIdError));
        assert_eq!("00".repeat(17).parse::<ClassId>(), Err(ParseIdError));
    }

    #[test]
    fn plugin_ids_refuse_what_the_host_reserves() {
        assert!(param_id(MAX_PARAM_ID).is_some());
        assert!(param_id(MAX_PARAM_ID + 1).is_none());
        assert!(param_id(u32::MAX).is_none(), "kNoParamId");
        assert_eq!(UnitId::new(-1), None);
        assert_eq!(UnitId::new(0), Some(UnitId::ROOT));
        assert_eq!(ProgramListId::new(-1), None);
    }

    #[test]
    fn speaker_masks_count_channels() {
        assert_eq!(SpeakerMask::STEREO.channels(), ChannelCount::STEREO);
        assert_eq!(SpeakerMask::MONO.channels(), ChannelCount::MONO);
        assert_eq!(SpeakerMask::EMPTY.channels(), ChannelCount::EMPTY);
        assert_eq!(SpeakerMask::from_bits(u64::MAX).channels().count(), 64);
    }
}

/// The largest parameter id a plugin may use: ids above it are reserved for the host (`vsttypes.h`).
pub(crate) const MAX_PARAM_ID: u32 = 0x7FFF_FFFF;

/// A plugin's parameter id as a [`ParamId`], or `None` for a value the plugin may not use (above
/// `0x7FFFFFFF`, which includes `kNoParamId`).
pub(crate) fn param_id(raw: u32) -> Option<ParamId> {
    (raw <= MAX_PARAM_ID).then(|| ParamId::new(raw))
}

/// The id of a unit (`UnitID`): `0` is the root unit, which every plugin with units has. `new` refuses a
/// negative number (`kNoParentUnitId` is `-1`, "no unit"), and so does deserializing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 0, max = 2147483647))]
#[unit(Serde(feature = "serde"))]
pub struct UnitId(i32);

impl UnitId {
    /// The root unit, the component itself (`kRootUnitId`).
    pub const ROOT: Self = Self(0);
}

impl fmt::Display for UnitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// The id of a program list (`ProgramListID`). `new` refuses a negative number (`kNoProgramListId` is `-1`, "no
/// list"), and so does deserializing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 0, max = 2147483647))]
#[unit(Serde(feature = "serde"))]
pub struct ProgramListId(i32);

impl fmt::Display for ProgramListId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
