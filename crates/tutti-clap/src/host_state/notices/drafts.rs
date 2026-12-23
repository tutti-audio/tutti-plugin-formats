//! The draft notice that is a value, not bits: the hovered parameter (`unstable-drafts`).

use tutti_param::ParamId;

use super::PendingNotices;
use crate::host::Hover;

/// The wide word that holds the last `param_hovered.update`.
const WIDE_HOVERED: usize = 1;
/// A hovered parameter is packed with this bit set so that the parameter 0 is not "none".
const HOVERED_PRESENT: u64 = 1 << 62;

impl PendingNotices {
    /// Replaces the last `param_hovered.update`; the caller must wake the app if this returns true (once per
    /// take).
    pub(crate) fn store_hovered(&self, hovered: Option<u32>) -> bool {
        // `u32::MAX` (CLAP's invalid id) in the low word is "nothing hovered".
        let packed = HOVERED_PRESENT | u64::from(hovered.unwrap_or(u32::MAX));
        self.notifier.store_wide(WIDE_HOVERED, packed);
        self.wake_due()
    }

    /// The last `param_hovered.update` since the last take.
    pub(super) fn take_hovered(&self) -> Option<Hover> {
        let packed = self.notifier.take_wide(WIDE_HOVERED);
        (packed & HOVERED_PRESENT != 0).then(|| {
            // The low word is a `clap_id`; CLAP's invalid id is "nothing hovered".
            match (packed & u64::from(u32::MAX)) as u32 {
                u32::MAX => Hover::Nothing,
                id => Hover::Param(ParamId::new(id)),
            }
        })
    }
}
