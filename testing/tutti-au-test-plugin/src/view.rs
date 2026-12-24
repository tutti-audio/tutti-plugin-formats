//! The views of the test units.

use std::ptr;
use std::sync::mpsc;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSViewController};
use objc2_audio_toolbox::AudioUnit;
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize};

/// The width and height of a version 3 unit's view.
pub const VIEW_SIZE: (f64, f64) = (300.0, 200.0);

/// The name of the class that makes the version 2 unit's view.
pub(crate) const FACTORY: &str = "TuttiAuTestViewFactory";

pub(crate) type Completion = DynBlock<dyn Fn(*mut NSViewController)>;

/// A new view, for the main thread.
fn view(size: NSSize) -> Retained<NSView> {
    // SAFETY: the host makes views on the main thread, or on the thread that stands for it.
    let main = unsafe { MainThreadMarker::new_unchecked() };
    let view = NSView::initWithFrame(NSView::alloc(main), NSRect::new(NSPoint::ZERO, size));
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view
}

/// Makes a controller, and gives it to `completion` on another thread, as the system does for an extension.
pub(crate) fn answer(completion: &Completion) -> Retained<NSViewController> {
    let size = NSSize::new(VIEW_SIZE.0, VIEW_SIZE.1);
    // SAFETY: as in `view`.
    let main = unsafe { MainThreadMarker::new_unchecked() };
    let controller = NSViewController::new(main);
    controller.setView(&view(size));
    controller.setPreferredContentSize(size);

    /// The two pointers, for the other thread.
    struct Answer(block2::RcBlock<dyn Fn(*mut NSViewController)>, usize);
    // SAFETY: a host's completion may be called on any thread, and the controller is only passed on.
    unsafe impl Send for Answer {}
    let answer = Answer(completion.copy(), Retained::as_ptr(&controller) as usize);
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let answer = answer;
        answer.0.call((ptr::with_exposed_provenance_mut(answer.1),));
        let _ = done.send(());
    });
    let _ = wait.recv();
    controller
}

define_class!(
    // SAFETY: `NSObject` has no rules for subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "TuttiAuTestViewFactory"]
    pub(crate) struct ViewFactory;

    // SAFETY: nothing to hold.
    unsafe impl NSObjectProtocol for ViewFactory {}

    impl ViewFactory {
        #[unsafe(method(interfaceVersion))]
        fn interface_version(&self) -> u32 {
            0
        }

        #[unsafe(method_id(uiViewForAudioUnit:withSize:))]
        fn view(&self, _unit: AudioUnit, size: NSSize) -> Option<Retained<NSView>> {
            Some(view(size))
        }
    }
);
