use tutti_vst3::tutti_units::Samples;
use tutti_vst3::{AudioThread, Process};

// `Processing` borrows the `AudioThread`, so nothing stops the plugin while it lives.
fn stopped_under(audio: &mut AudioThread<'_>) {
    let mut processing = audio.start_processing().unwrap();
    let _ = audio.stop_processing();
    let _ = processing.process(Process::<f32>::new(Samples::new(64)));
}

fn main() {}
