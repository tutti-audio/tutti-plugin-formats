//! `webview.h` (draft, `clap.webview/3`): a plugin whose gui is a web page the host shows.
//!
//! The plugin ships a page (HTML, scripts, assets) and the host embeds a web view that loads it. The two
//! sides talk by opaque messages: the page's messages reach the plugin through the host, and the plugin
//! answers through the host. The binding carries bytes; their meaning is the plugin's. This is a draft: it
//! may change in any CLAP release.
//!
//! # Using it
//!
//! 1. Offer the extension with
//!    [`HostExtensions::WEBVIEW`](crate::host::HostExtensions::WEBVIEW) in
//!    [`Host::offer`](crate::host::Host::offer).
//! 2. Create the gui with [`WindowApi::Webview`](crate::ext::gui::WindowApi::Webview) and give it its parent
//!    with [`PluginGui::set_parent_webview`](crate::ext::gui::PluginGui::set_parent_webview).
//! 3. Take the view with [`Plugin::webview`](crate::plugin::Plugin::webview) on an inactive or an active
//!    plugin (`[main-thread]`; `None` when the plugin has no such extension).
//! 4. Ask [`uri`](PluginWebview::uri) for the page to navigate to, before any message. A plugin that serves
//!    its own files is asked for each with [`resource`](PluginWebview::resource), with the host's URL prefix
//!    removed from the path.
//! 5. Forward each message the page sends with [`receive`](PluginWebview::receive), while the web view is
//!    open and ready to take replies.
//!
//! # The host's duty
//!
//! A plugin sends a message to its page with `clap_host_webview::send`, which arrives as
//! [`HostEvent::WebviewMessage`](crate::host::HostEvent::WebviewMessage) from
//! [`Plugin::next_host_event`](crate::plugin::Plugin::next_host_event). The app posts the bytes to the page.
//! While the web view is not open and ready the plugin's `send` fails, so the app takes the events only
//! while it can post them. The event queue is bounded
//! ([`Host::with_command_capacity`](crate::host::Host::with_command_capacity)), and so is one message
//! ([`Host::with_max_message_bytes`](crate::host::Host::with_max_message_bytes)); what either refuses is
//! counted in [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost).
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::host::HostEvent;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Move messages both ways between a plugin and the page the app shows; `from_page` is what the page
//! // sent since the last call and `to_page` takes what the plugin sent.
//! fn pump(
//!     plugin: &mut Plugin<Inactive>,
//!     from_page: &[Vec<u8>],
//!     to_page: &mut Vec<Vec<u8>>,
//! ) -> Result<(), tutti_clap::Error> {
//!     if let Some(mut webview) = plugin.webview() {
//!         for message in from_page {
//!             webview.receive(message)?;
//!         }
//!     }
//!     while let Some(event) = plugin.next_host_event() {
//!         if let HostEvent::WebviewMessage(bytes) = event {
//!             to_page.push(bytes);
//!         }
//!     }
//!     Ok(())
//! }
//! # let _ = pump;
//! ```
use std::fmt;
use std::io::Write;
use std::marker::PhantomData;

use clap_sys::ext::draft::webview::{CLAP_EXT_WEBVIEW, clap_plugin_webview};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;
use crate::stream::OutStream;

/// The plugin's webview (`clap_plugin_webview`); the module page has the how-to. Every call is
/// `[main-thread]`, in an inactive or an active plugin.
///
/// The plugin sends a message to its page with `clap_host_webview::send`, which arrives as
/// [`HostEvent::WebviewMessage`](crate::host::HostEvent::WebviewMessage) for the app to post to the page;
/// the app forwards a message the page sent to the plugin with [`receive`](Self::receive).
///
/// The app's rule (webview.h): ask [`uri`](Self::uri) before any message, and forward messages only while the
/// webview is open and ready to receive replies; the plugin's `send` fails while it is not. A webview gui is
/// created with [`WindowApi::Webview`](crate::ext::gui::WindowApi::Webview) and given its parent with
/// [`set_parent_webview`](crate::ext::gui::PluginGui::set_parent_webview).
pub struct PluginWebview<'a, C> {
    view: View<'a, clap_plugin_webview>,
    shared: &'a Shared,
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
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_WEBVIEW])?,
            shared,
            _context: PhantomData,
        })
    }

    /// The URI of the webview's first navigation (`get_uri`).
    ///
    /// The binding asks with capacity 0 first (webview.h): a result `<= 0` is `None`, and a positive result
    /// is the length with its NUL, so nothing is cut. `None` too when the plugin has no `get_uri`, when the
    /// text is not UTF-8 or when the plugin's second answer is not positive or is longer than the
    /// first.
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

    /// Reads the resource at `path` (`get_resource`): its media type goes into `mime` and its bytes into
    /// `data`. The media type borrows `mime`.
    ///
    /// `path` must be absolute (start with `/`), with the host's prefix removed. The result is `None`, with
    /// no error to tell why: when `path` is not absolute or holds a NUL (the plugin is not called), when the
    /// plugin has no `get_resource` or cannot provide the whole resource, when `data` failed or panicked
    /// (what it took before is the caller's to discard), when `mime` is empty, or when the media type does
    /// not fit `mime` or is not UTF-8.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_clap::plugin::{Inactive, Plugin};
    /// fn index_html(plugin: &mut Plugin<Inactive>) -> Option<(String, Vec<u8>)> {
    ///     let mut webview = plugin.webview()?;
    ///     let mut mime = [0u8; 64];
    ///     let mut body = Vec::new();
    ///     let kind = webview.resource("/index.html", &mut mime, &mut body)?.to_owned();
    ///     Some((kind, body))
    /// }
    /// # let _ = index_html;
    /// ```
    pub fn resource<'o>(
        &mut self,
        path: &str,
        mime: &'o mut [u8],
        data: &mut dyn Write,
    ) -> Option<&'o str> {
        if !path.starts_with('/') {
            return None;
        }
        let c_path = std::ffi::CString::new(path).ok()?;
        let get = self.view.ext().get_resource?;
        let first = mime.first_mut()?;
        *first = 0;
        let capacity = u32::try_from(mime.len()).unwrap_or(u32::MAX);
        let stream = OutStream::new(data, self.shared);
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
        stream.finish(Operation::WebviewResource, accepted).ok()?;
        let written: &'o [u8] = mime;
        let end = written.iter().position(|&b| b == 0)?;
        std::str::from_utf8(&written[..end]).ok()
    }

    /// Forwards one message the page sent to the plugin (`receive`); the webview must be open and ready to
    /// receive replies.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for a message over `u32::MAX` bytes;
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no `receive`.
    pub fn receive(&mut self, message: &[u8]) -> Result<(), Error> {
        let operation = Operation::WebviewReceive;
        let size = u32::try_from(message.len()).map_err(|_| {
            Error::new(
                operation,
                ErrorKind::InvalidInput,
                "the message is too long",
            )
        })?;
        let refused = || {
            Error::new(
                operation,
                ErrorKind::Refused,
                "the plugin refused the message",
            )
        };
        let receive = self.view.ext().receive.ok_or_else(|| {
            Error::new(operation, ErrorKind::Malformed, "the plugin has no receive")
        })?;
        // SAFETY: the plugin's own function; `message` is readable for `size` bytes.
        if unsafe { receive(self.view.plugin(), message.as_ptr().cast(), size) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}
