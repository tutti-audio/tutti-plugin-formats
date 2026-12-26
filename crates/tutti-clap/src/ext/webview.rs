use std::fmt;
use std::io::Write;
use std::marker::PhantomData;

use clap_sys::ext::draft::webview::{CLAP_EXT_WEBVIEW, clap_plugin_webview};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Main, PluginPtr};
use crate::stream::OutStream;

/// Shows a plugin's window as a web page inside the app, and passes messages between the two.
///
/// A *webview* is a browser view the app embeds. Ask for this with
/// [`Plugin::webview`](crate::Plugin::webview), which answers `None` when the plugin's window is
/// not a page. This is `clap_plugin_webview`, a draft. Every call is `[main-thread]`, in an
/// inactive or an active plugin.
///
/// # Examples
///
/// Finding the page, serving it and passing on what it says:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// let mut webview = plugin.webview().ok_or("no web page")?;
/// assert_eq!(webview.uri().as_deref(), Some("http://app.local/ui"));
///
/// let mut body = Vec::new();
/// let kind = webview.resource("/index.html", &mut body);
/// assert_eq!(kind.as_deref(), Some("text/html"));
///
/// webview.receive(b"ready")?;
/// # Ok(())
/// # }
/// ```
///
/// Moving messages both ways:
///
/// ```no_run
/// use tutti_clap::HostEvent;
/// use tutti_clap::{Inactive, Plugin};
///
/// // Move messages both ways between a plugin and the page the app shows; `from_page` is what the page
/// // sent since the last call and `to_page` takes what the plugin sent.
/// fn pump(
///     plugin: &mut Plugin<Inactive>,
///     from_page: &[Vec<u8>],
///     to_page: &mut Vec<Vec<u8>>,
/// ) -> Result<(), tutti_clap::Error> {
///     if let Some(mut webview) = plugin.webview() {
///         for message in from_page {
///             webview.receive(message)?;
///         }
///     }
///     for event in plugin.host_events() {
///         if let HostEvent::WebviewMessage(bytes) = event {
///             to_page.push(bytes);
///         }
///     }
///     Ok(())
/// }
/// # let _ = pump;
/// ```
///
/// # Using it
///
/// The plugin ships a page (HTML, scripts, assets) and the host embeds a web view that loads it.
/// The two sides talk by opaque messages: the binding carries bytes, and their meaning is the
/// plugin's.
///
/// 1. Offer the extension with [`HostExtensions::WEBVIEW`](crate::HostExtensions::WEBVIEW) in
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. Create the gui with [`WindowApi::Webview`](crate::WindowApi::Webview) and give it its parent
///    with [`PluginGui::set_parent_webview`](crate::PluginGui::set_parent_webview).
/// 3. Ask [`uri`](Self::uri) for the page to navigate to. A plugin that serves its own files is
///    asked for each with [`resource`](Self::resource), with the host's URL prefix removed from the
///    path.
/// 4. Forward each message the page sends with [`receive`](Self::receive).
///
/// # What the host must do
///
/// The app posts each [`HostEvent::WebviewMessage`](crate::HostEvent::WebviewMessage) from
/// [`Plugin::host_events`](crate::Plugin::host_events) to the page. While the web view is not open
/// and ready the plugin's `send` fails, so the app takes the events only while it can post them.
/// The event queue is bounded
/// ([`Host::with_command_capacity`](crate::Host::with_command_capacity)), and so is one message
/// ([`Host::with_max_command_bytes`](crate::Host::with_max_command_bytes)); what either refuses is
/// counted in [`Counts::host_events_lost`](crate::Counts::host_events_lost).
///
/// # Messages
///
/// The plugin sends a message to its page with `clap_host_webview::send`, which arrives as
/// [`HostEvent::WebviewMessage`](crate::HostEvent::WebviewMessage) for the app to post to the page.
/// The app forwards a message the page sent to the plugin with [`receive`](Self::receive).
///
/// The app's rule (webview.h): ask [`uri`](Self::uri) before any message, and forward messages only
/// while the webview is open and ready to receive replies; the plugin's `send` fails while it is
/// not. A webview gui is created with [`WindowApi::Webview`](crate::WindowApi::Webview) and given
/// its parent with [`set_parent_webview`](crate::PluginGui::set_parent_webview).
pub struct PluginWebview<'a, C> {
    view: View<'a, clap_plugin_webview>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginWebview<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginWebview")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginWebview<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_WEBVIEW])?,
            host_state,
            _context: PhantomData,
        })
    }

    /// The URI of the webview's first navigation (`get_uri`).
    ///
    /// The binding asks with capacity 0 first (webview.h): a result `<= 0` is `None`, and a
    /// positive result is the length with its NUL, so nothing is cut. `None` too when the plugin
    /// has no `get_uri`, when the text is not UTF-8 or when the plugin's second answer is not
    /// positive or is longer than the first.
    #[must_use]
    pub fn uri(&mut self) -> Option<String> {
        let get = self.view.ext().get_uri?;
        // SAFETY: capacity 0 lets `uri` be null (webview.h).
        let needed = unsafe { get(self.view.plugin(), std::ptr::null_mut(), 0) };
        let needed = usize::try_from(needed).ok().filter(|&n| n > 0)?;
        let mut buffer = vec![0u8; needed];
        let capacity = u32::try_from(needed).ok()?;
        // SAFETY: `buffer` is writable for `capacity` bytes.
        let written = unsafe { get(self.view.plugin(), buffer.as_mut_ptr().cast(), capacity) };
        let written = usize::try_from(written)
            .ok()
            .filter(|&n| n > 0 && n <= needed)?;
        let text = &buffer[..written];
        let end = text.iter().position(|&b| b == 0).unwrap_or(written);
        String::from_utf8(text[..end].to_vec()).ok()
    }

    /// Reads the resource at `path` (`get_resource`): its bytes are written to `data` and its media
    /// type is returned.
    ///
    /// `path` must be absolute (start with `/`), with the host's prefix removed. The result is
    /// `None`, with no error to tell why: when `path` is not absolute or holds a NUL (the plugin is
    /// not called), when the plugin has no `get_resource` or cannot provide the whole resource,
    /// when `data` failed or panicked (what it took before is the caller's to discard), or when the
    /// media type is empty, is not UTF-8 or is longer than a media type can be (255 bytes, RFC
    /// 6838).
    ///
    /// # Examples
    ///
    /// See [`PluginWebview`] for an example.
    pub fn resource(&mut self, path: &str, mut data: impl Write) -> Option<String> {
        self.resource_to(path, &mut data)
    }

    fn resource_to(&mut self, path: &str, data: &mut dyn Write) -> Option<String> {
        if !path.starts_with('/') {
            return None;
        }
        let c_path = std::ffi::CString::new(path).ok()?;
        let get = self.view.ext().get_resource?;
        // Two names of 127 bytes, the slash and the NUL.
        let mut mime = [0u8; 256];
        let capacity = 256;
        let stream = OutStream::new(data, self.host_state);
        let raw = stream.c_stream();
        // SAFETY: the plugin's own function; the path is NUL-terminated, `mime` is writable for `capacity`
        // bytes and the stream outlives the call.
        let accepted = unsafe {
            get(
                self.view.plugin(),
                c_path.as_ptr(),
                mime.as_mut_ptr().cast(),
                capacity,
                &raw const raw,
            )
        };
        stream.finish("read a webview resource", accepted).ok()?;
        let end = mime.iter().position(|&b| b == 0).filter(|&end| end > 0)?;
        std::str::from_utf8(&mime[..end]).ok().map(str::to_owned)
    }

    /// Forwards one message the page sent to the plugin (`receive`); the webview must be open and
    /// ready to receive replies.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for a message over `u32::MAX`
    /// bytes; [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when
    /// it has no `receive`.
    ///
    /// # Examples
    ///
    /// See [`PluginWebview`] for an example.
    pub fn receive(&mut self, message: &[u8]) -> Result<(), Error> {
        const CALL: &str = "send a message to the plugin";
        let size = u32::try_from(message.len())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, CALL, "the message is too long"))?;
        let refused = || Error::new(ErrorKind::Refused, CALL, "the plugin refused the message");
        let receive =
            self.view.ext().receive.ok_or_else(|| {
                Error::new(ErrorKind::Malformed, CALL, "the plugin has no receive")
            })?;
        // SAFETY: the plugin's own function; `message` is readable for `size` bytes.
        if unsafe { receive(self.view.plugin(), message.as_ptr().cast(), size) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}
