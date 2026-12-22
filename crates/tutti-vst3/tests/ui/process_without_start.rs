use tutti_vst3::tutti_units::Samples;
use tutti_vst3::{AudioThread, Process};

// A block is processed only through the `Processing` that `start_processing` gives.
fn unstarted(audio: &mut AudioThread<'_>) {
    let _ = audio.process(Process::<f32>::new(Samples::new(64)));
}

fn main() {}
