use std::fmt;
use std::str::FromStr;

/// Four characters in one 32-bit number (`OSType`): how Apple names a unit's type, subtype and manufacturer.
///
/// ```
/// use tutti_au::FourCc;
///
/// let effect = FourCc::new(*b"aufx");
/// assert_eq!(effect.get(), 0x6175_6678);
/// assert_eq!(effect.to_string(), "aufx");
/// assert_eq!("aufx".parse(), Ok(effect));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FourCc(u32);

impl FourCc {
    /// The code of four bytes, the first one highest.
    #[must_use]
    pub const fn new(characters: [u8; 4]) -> Self {
        Self(u32::from_be_bytes(characters))
    }

    /// The code as Apple's number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The code's four bytes.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }
}

impl From<u32> for FourCc {
    fn from(code: u32) -> Self {
        Self(code)
    }
}

/// The four characters; a byte that is not printable ASCII is escaped, as [`u8::escape_ascii`] writes it.
impl fmt::Display for FourCc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.to_bytes().escape_ascii().fmt(f)
    }
}

impl fmt::Debug for FourCc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FourCc({self})")
    }
}

/// A text that is not four ASCII characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseFourCcError;

impl fmt::Display for ParseFourCcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a four-character code is four ASCII characters")
    }
}

impl std::error::Error for ParseFourCcError {}

impl FromStr for FourCc {
    type Err = ParseFourCcError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match <[u8; 4]>::try_from(text.as_bytes()) {
            Ok(characters) if text.is_ascii() => Ok(Self::new(characters)),
            _ => Err(ParseFourCcError),
        }
    }
}
