//! `clap_universal_plugin_id` (universal-plugin-id.h): a plugin's ABI and identifier.

/// A plugin ABI and identifier pair, owned.
///
/// `abi` is lowercase (`"clap"`, `"vst3"`, `"vst2"`, `"au"`). `id` follows the ABI: a CLAP plugin id, an AU
/// `"type:subt:manu"`, a VST2 id as a signed 32-bit integer, a VST3 UID as a standard UUID. The binding
/// carries both as the plugin wrote them.
///
/// # Examples
///
/// ```
/// use tutti_clap::universal_plugin_id::UniversalPluginId;
///
/// let id = UniversalPluginId { abi: "clap".into(), id: "com.u-he.diva".into() };
/// assert_eq!(id.abi, "clap");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UniversalPluginId {
    /// The plugin ABI name.
    pub abi: String,
    /// The plugin identifier, formatted as the ABI says.
    pub id: String,
}
