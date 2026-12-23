use tutti_ara_sys as sys;

use crate::controller::DocumentController;
use crate::controller_state::{ControllerState, array_ptr};
use crate::error::{Error, ErrorKind};
use crate::value::{ContentTypeId, TransformationFlags};

impl ControllerState {
    fn licensed(
        &self,
        call: &'static str,
        modal: bool,
        analysis: &[ContentTypeId],
        transformations: TransformationFlags,
    ) -> Result<bool, Error> {
        self.ensure_open(call)?;
        self.ensure_no_readers(call)?;
        let offered = self.factory.info().analyzeable_content_types();
        if let Some(missing) = analysis.iter().find(|ty| !offered.contains(ty)) {
            return Err(Error::invalid(
                call,
                format_args!("the plug-in does not analyse {missing:?}"),
            ));
        }
        let unsupported =
            transformations.difference(self.factory.info().supported_transformations());
        if !unsupported.is_empty() {
            return Err(Error::in_call(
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
        let types = array_ptr(&raw);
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
    /// `analysis` is a subset of [`FactoryInfo::analyzeable_content_types`](crate::FactoryInfo::analyzeable_content_types)
    /// and `transformations` a subset of
    /// [`FactoryInfo::supported_transformations`](crate::FactoryInfo::supported_transformations). A plug-in without the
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
        self.state.licensed(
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
        self.state.licensed(
            "check the plug-in's licence, with its activation dialog",
            true,
            analysis,
            transformations,
        )
    }
}
