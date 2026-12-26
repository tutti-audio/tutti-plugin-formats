// The arrangement the examples of tutti-ara share (Rust source, included by the doctests). Each doctest includes this file inside a module named
// `arrangement`, so that a page shows only the call it is about.
//
// The song has one musical context ("Song") and one region sequence, the track "Vocals". A four second take of
// a singer, recorded at 48 kHz in stereo, is the audio source; the plug-in's edit of it is the audio
// modification; and the playback region puts its first two seconds 8 s into the song.
//
// The plug-in is the workspace's C test plug-in, which is linked into the doctest. It records what the host
// sends, offers no content and no processing algorithm, and accepts any model change.
pub use tutti_ara::tutti_buffers::ChannelCount;
pub use tutti_ara::tutti_rt_main_thread::MainThreadMarker;
pub use tutti_ara::tutti_units::{SampleRate, Samples, Seconds};
pub use tutti_ara::*;

pub const SONG: MusicalContextId = MusicalContextId::new(1);
pub const VOCALS: RegionSequenceId = RegionSequenceId::new(1);
pub const TAKE: AudioSourceId = AudioSourceId::new(1);
pub const TUNED: AudioModificationId = AudioModificationId::new(1);
pub const CHORUS: PlaybackRegionId = PlaybackRegionId::new(1);

/// An audio access for examples that never read samples.
pub struct NoAudio;

impl AudioAccess for NoAudio {
    fn open(&self, _: AudioSourceId, _: ReaderFormat) -> Result<Box<dyn AudioReader>, ReadError> {
        Err(ReadError::new("this example has no audio"))
    }
}

pub fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("a doctest runs on the main thread")
}

pub fn factory() -> Factory {
    // SAFETY: the test plug-in's factory is a static of a C library linked into this program: it is
    // valid, and its functions callable, for the whole process.
    unsafe {
        Factory::from_raw(
            tutti_ara_test_plugin::ara_test_factory(),
            Box::new(()),
            Companion::Vst3,
        )
    }
    .expect("the test plug-in's factory is well formed")
}

pub fn initialized(main: MainThreadMarker) -> Initialized {
    factory()
        .initialize(main, Generation::LATEST, AssertMode::Count)
        .expect("the test plug-in speaks the newest generation")
}

/// A controller for an empty document, with the services given.
pub fn controller_with(main: MainThreadMarker, services: HostServices) -> DocumentController {
    initialized(main)
        .create_controller(
            main,
            services,
            &DocumentProperties::new().with_name("demo song"),
        )
        .expect("the test plug-in makes a controller")
}

/// A controller for an empty document.
pub fn empty(main: MainThreadMarker) -> DocumentController {
    controller_with(main, HostServices::builder(NoAudio).build())
}

pub fn take_properties() -> AudioSourceProperties<'static> {
    AudioSourceProperties::new(
        PersistentId::new("vocal-take-1").unwrap(),
        Samples::new(4 * 48_000),
        SampleRate::HZ_48000,
        ChannelCount::STEREO,
    )
}

/// Two seconds of the edit, from its start, placed 8 s into the song.
pub fn chorus_properties() -> PlaybackRegionProperties<'static> {
    let two_seconds = Seconds::new(2.0);
    PlaybackRegionProperties::new(
        VOCALS,
        TimeRange::new(Seconds::new(0.0), two_seconds),
        TimeRange::new(Seconds::new(8.0), two_seconds),
    )
}

/// Builds the whole arrangement in one edit cycle.
pub fn arrange(controller: &mut DocumentController) -> Result<(), Error> {
    let mut edit = controller.edit()?;
    edit.create_musical_context(SONG, &MusicalContextProperties::new())?;
    edit.create_region_sequence(
        VOCALS,
        &RegionSequenceProperties::new(SONG).with_name("Vocals"),
    )?;
    edit.create_audio_source(TAKE, &take_properties())?;
    let tuned = AudioModificationProperties::new(PersistentId::new("vocal-take-1-tuned").unwrap());
    edit.create_audio_modification(TUNED, TAKE, &tuned)?;
    edit.create_playback_region(CHORUS, TUNED, &chorus_properties())?;
    edit.finish();
    Ok(())
}

/// A controller that holds the whole arrangement.
pub fn song(main: MainThreadMarker) -> Result<DocumentController, Error> {
    let mut controller = empty(main);
    arrange(&mut controller)?;
    Ok(controller)
}

/// An archive as the test plug-in saved it: a text header, and no state after it.
pub fn saved_archive() -> std::io::Cursor<Vec<u8>> {
    let mut bytes = b"TARA1 0\n".to_vec();
    bytes.resize(32, 0);
    std::io::Cursor::new(bytes)
}
