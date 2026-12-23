//! The panics caught in the plugin's callbacks, and their payloads that are not freed yet.

use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, PayloadBin};

pub(crate) struct Panics {
    guard: PanicCounter<u64>,
    /// Every panic caught.
    all: SharedCounter<u64>,
    /// The panics among `all` caught on the audio side: inside a realtime path or on a pool thread.
    audio: SharedCounter<u64>,
    /// Payloads caught on a realtime thread, which must not free them there.
    pub(crate) bin: PayloadBin,
}

impl Panics {
    pub(crate) fn new() -> Self {
        let all = SharedCounter::new();
        Self {
            guard: PanicCounter::new(all.clone()),
            all,
            audio: SharedCounter::new(),
            bin: PayloadBin::new(),
        }
    }

    /// Runs `body` under the panic guard; a panic answers `refusal`. A payload caught where `on_audio_side`
    /// says so is kept in the bin, never freed there.
    pub(crate) fn run<R>(
        &self,
        refusal: R,
        on_audio_side: impl FnOnce() -> bool,
        body: impl FnOnce() -> R,
    ) -> R {
        match self.guard.run(body) {
            Ok(r) => r,
            Err(payload) => {
                if on_audio_side() {
                    self.audio.add(1);
                    self.bin.put(payload);
                } else {
                    drop(payload);
                }
                refusal
            }
        }
    }

    /// Counts a panic the binding caught outside a host callback (a state stream's `Write` or `Read`).
    pub(crate) fn count(&self) {
        self.all.add(1);
    }

    /// Panics caught on the audio side (inside a realtime path or on a pool thread).
    pub(crate) fn on_audio(&self) -> u64 {
        self.audio.get()
    }

    /// Panics caught everywhere else: the main side.
    pub(crate) fn on_main(&self) -> u64 {
        // The audio count is read first: a panic increments `all` before `audio`.
        let audio = self.audio.get();
        self.all.get().saturating_sub(audio)
    }

    #[cfg(test)]
    pub(crate) fn total(&self) -> u64 {
        self.all.get()
    }
}
