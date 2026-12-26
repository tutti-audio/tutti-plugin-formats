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
    /// Returns whether the plug-in's licence allows the analyses and the changes of sound named.
    ///
    /// A host that uses a plug-in only as an engine, never showing its window, asks before relying
    /// on it: the user would otherwise never see that a licence is missing.
    ///
    /// `analysis` is a subset of
    /// [`analyzeable_content_types`](crate::FactoryInfo::analyzeable_content_types) (empty for
    /// none) and `transformations` a subset of
    /// [`supported_transformations`](crate::FactoryInfo::supported_transformations)
    /// ([`TransformationFlags::NO_CHANGES`] for none). A plug-in without the call
    /// (`isLicensedForCapabilities`) has no licence to check, and the answer is `true`.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidInput`](ErrorKind::InvalidInput) for a content type the factory does not
    /// list, [`Unsupported`](ErrorKind::Unsupported) for a change of sound it does not support,
    /// [`Busy`](ErrorKind::Busy) while a content reader is open, and [`Gone`](ErrorKind::Gone)
    /// while the controller closes.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::{ContentTypeId, TransformationFlags};
    ///
    /// # let main = main_thread();
    /// let controller = empty(main);
    /// // Before using the plug-in to stretch audio and find its tempo:
    /// let licensed =
    ///     controller.is_licensed(&[ContentTypeId::TempoEntries], TransformationFlags::TIMESTRETCH)?;
    /// assert!(!licensed); // this plug-in has no licence
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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

    /// As [`is_licensed`](Self::is_licensed), but lets the plug-in ask the user for a licence.
    ///
    /// If the licence is not sufficient, the plug-in shows its licensing dialog, where the user can
    /// activate, download or buy one. The answer is whether the licence, as updated, is sufficient.
    ///
    /// **The call blocks the main thread inside the plug-in's dialog, which runs a nested event
    /// loop on it.** Your own event handling runs again inside the call. A callback that waits for
    /// the main thread, such as an [`AudioReader`](crate::AudioReader) that asks it for data,
    /// deadlocks. Never call it from an audio or audio-access thread.
    ///
    /// # Errors
    ///
    /// As [`is_licensed`](Self::is_licensed).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::TransformationFlags;
    ///
    /// # let main = main_thread();
    /// let mut controller = empty(main);
    /// // The test plug-in shows no dialog and stays unlicensed.
    /// assert!(!controller.is_licensed_with_activation(&[], TransformationFlags::TIMESTRETCH)?);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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
