//! The plug-in's licence state for headless use: `isLicensedForCapabilities`.
//!
//! "If using ARA plug-ins for regular editing, their UI is shown and they can implement all license handling
//! fully transparent for the host within their regular UI. If however the host is using the plug-in as internal
//! engine for analysis (e.g. audio-to-MIDI conversion) or for time-stretching, it will typically not open the
//! plug-in UI, and accordingly must then deal with potentially missing licenses". The call is optional: a
//! plug-in without it has no licence to check, and both methods answer `true` without a plug-in call.
//!
//! Two methods, named for what they do: [`is_licensed`](DocumentController::is_licensed) only asks, and
//! [`is_licensed_with_activation`](DocumentController::is_licensed_with_activation) lets the plug-in run a
//! modal licensing dialog.

use tutti_ara_sys as sys;

use crate::controller::DocumentController;
use crate::error::{Error, ErrorKind};
use crate::record::Record;
use crate::value::{ContentTypeId, TransformationFlags};

impl Record {
    fn licensed(
        &self,
        call: &'static str,
        modal: bool,
        analysis: &[ContentTypeId],
        transformations: TransformationFlags,
    ) -> Result<bool, Error> {
        self.ensure_open(call)?;
        self.ensure_no_readers(call)?;
        let offered = self.factory.analyzeable_content_types();
        if let Some(missing) = analysis.iter().find(|ty| !offered.contains(ty)) {
            return Err(Error::invalid(
                call,
                format_args!("the plug-in does not analyse {missing:?}"),
            ));
        }
        let unsupported = transformations.difference(self.supported_transformations);
        if !unsupported.is_empty() {
            return Err(Error::new(
                ErrorKind::Unsupported,
                call,
                format_args!("the plug-in does not support the transformations {unsupported:?}"),
            ));
        }
        let instance = self.instance(call)?;
        let Some(is_licensed) = ({ instance.interface.isLicensedForCapabilities }) else {
            return Ok(true);
        };
        let raw: Vec<_> = analysis.iter().map(|ty| ty.to_raw() as _).collect();
        // "If not intending to use analysis, the count should be 0 and the array pointer NULL."
        let types = if raw.is_empty() {
            std::ptr::null()
        } else {
            raw.as_ptr()
        };
        // SAFETY: the plug-in's function with its own controller ref; the types are valid for the call only,
        // which is all the header asks ("must be evaluated inside the call, and the pointer must not be
        // stored").
        let answer = self.call(call, || unsafe {
            is_licensed(
                instance.controller,
                sys::ARABool::from(modal),
                raw.len(),
                types,
                transformations.bits(),
            )
        })?;
        Ok(answer != 0)
    }
}

impl DocumentController {
    /// `isLicensedForCapabilities` without the dialog: whether the plug-in's current licence allows requesting
    /// the analysis of `analysis` and rendering the playback `transformations`
    /// ([`TransformationFlags::NO_CHANGES`] for none; an empty `analysis` for no analysis). A host that uses
    /// the plug-in as an engine and does not show its UI asks this before it relies on a capability.
    ///
    /// `analysis` is a subset of [`Factory::analyzeable_content_types`](crate::Factory::analyzeable_content_types)
    /// and `transformations` a subset of
    /// [`Factory::supported_transformations`](crate::Factory::supported_transformations). A plug-in without the
    /// call answers `true`.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a content type the factory does not list,
    /// [`Unsupported`](ErrorKind::Unsupported) for a transformation it does not support,
    /// [`Busy`](ErrorKind::Busy) while a content reader is open, [`Gone`](ErrorKind::Gone) while the controller
    /// closes.
    pub fn is_licensed(
        &self,
        analysis: &[ContentTypeId],
        transformations: TransformationFlags,
    ) -> Result<bool, Error> {
        self.record.licensed(
            "check the plug-in's licence",
            false,
            analysis,
            transformations,
        )
    }

    /// `isLicensedForCapabilities` with `runModalActivationDialogIfNeeded`: as [`is_licensed`](Self::is_licensed),
    /// and when the licence is not sufficient the plug-in **runs a modal licensing dialog**, so that the user
    /// can review it, download a licence or buy an upgrade. The answer is whether the licence, as updated, is
    /// sufficient.
    ///
    /// **The call blocks the model thread inside the plug-in's modal dialog, which runs a nested event loop
    /// on it**: the app's own event handling reenters while it runs, and a host callback that waits on the
    /// model thread (an [`AudioReader`](crate::AudioReader) that waits for a main-thread answer, say) deadlocks
    /// against it. Call it from the model thread only where a dialog is acceptable, never from a render or
    /// an audio-access thread.
    ///
    /// # Errors
    ///
    /// As [`is_licensed`](Self::is_licensed).
    pub fn is_licensed_with_activation(
        &mut self,
        analysis: &[ContentTypeId],
        transformations: TransformationFlags,
    ) -> Result<bool, Error> {
        self.record.licensed(
            "check the plug-in's licence, with its activation dialog",
            true,
            analysis,
            transformations,
        )
    }
}
