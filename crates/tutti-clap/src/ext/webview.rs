//! `webview.h` (draft, `clap.webview/3`): a plugin whose gui is a web page the host shows.

use std::fmt;
use std::io::Write;
use std::marker::PhantomData;

use clap_sys::ext::draft::webview::{CLAP_EXT_WEBVIEW, clap_plugin_webview};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};
use crate::shared::Shared;
use crate::stream::OutStream;

/// The plugin's webview (`clap_plugin_webview`). Every call is `[main-thread]`.
///
/// The plugin sends a message to its page with `clap_host_webview::send`, which arrives as
/// [`HostEvent::WebviewMessage`](crate::host::HostEvent::WebviewMessage) for the app to post to the page;
/// the app forwards a message the page sent to the plugin with [`receive`](Self::receive).
///
/// The app's rule (webview.h): ask [`uri`](Self::uri) before any message, and forward messages only while the
/// webview is open and ready to receive replies; the plugin's `send` fails while it is not. A webview gui is created with
/// [`WindowApi::Webview`](crate::ext::gui::WindowApi::Webview) and given its parent with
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
    /// is the length with its NUL, so nothing is cut. `None` too when the text is not UTF-8 or the plugin's
    /// second answer differs from the first.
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
    /// `path` must be absolute (start with `/`), with the host's prefix removed. `None` when it is not or
    /// holds a NUL (the plugin is not called), when the plugin cannot provide the whole resource, when `data`
    /// failed, or when the media type does not fit `mime` or is not UTF-8.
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
    /// [`ErrorKind::InvalidInput`] for a message over `u32::MAX` bytes; [`ErrorKind::Refused`] when the
    /// plugin refuses.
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
        let receive = self.view.ext().receive.ok_or_else(refused)?;
        // SAFETY: the plugin's own function; `message` is readable for `size` bytes.
        if unsafe { receive(self.view.plugin(), message.as_ptr().cast(), size) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}
