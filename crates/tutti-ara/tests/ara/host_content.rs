//! The content the host gives the plug-in: read by the plug-in from inside `endEditing`, checked before it is
//! seen, and refused anywhere else.

use std::sync::{Arc, Mutex};

use tutti_ara::{
    BarSignature, Chord, ContentAccess, ContentGrade, ContentTypeId, HostContentEvent,
    HostContentRequest, HostContentSource, HostContentSubject, HostServices, KeySignature, Note,
    TempoEntry, Tuning,
};
use tutti_music::TimeSignature;
use tutti_units::{Beat, Cents, Hz, Normalized, Seconds};

use crate::host_side::graph;
use crate::rig::*;

/// An access that answers every subject with the same grade and events, and records what was asked.
#[derive(Clone)]
struct Fixed {
    grade: Option<ContentGrade>,
    events: Vec<HostContentEvent>,
    /// Only the events of the asked content type.
    filter: bool,
    asked: Arc<Mutex<Vec<(HostContentRequest, ContentTypeId)>>>,
    panics: bool,
}

impl Fixed {
    fn new(events: Vec<HostContentEvent>) -> Self {
        Self {
            grade: Some(ContentGrade::Approved),
            events,
            filter: true,
            asked: Arc::default(),
            panics: false,
        }
    }
}

struct Events(Vec<HostContentEvent>);

impl HostContentSource for Events {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn event(&mut self, index: usize) -> Option<HostContentEvent> {
        self.0.get(index).cloned()
    }
}

impl ContentAccess for Fixed {
    fn grade(&mut self, _: HostContentSubject, _: ContentTypeId) -> Option<ContentGrade> {
        assert!(!self.panics, "the app's content access panicked");
        self.grade
    }

    fn reader(
        &mut self,
        request: HostContentRequest,
        content: ContentTypeId,
    ) -> Option<Box<dyn HostContentSource>> {
        self.asked.lock().unwrap().push((request, content));
        let events = self
            .events
            .iter()
            .filter(|event| !self.filter || event.content_type() == content)
            .cloned()
            .collect();
        Some(Box::new(Events(events)))
    }
}

fn tempo(time: f64, quarter: f64) -> HostContentEvent {
    HostContentEvent::Tempo(TempoEntry::new(Seconds::new(time), Beat::new(quarter)))
}

type Asked = Arc<Mutex<Vec<(HostContentRequest, ContentTypeId)>>>;

fn with(access: Fixed) -> (HostServices, Asked) {
    let asked = Arc::clone(&access.asked);
    (builder().with_content_access(access).build(), asked)
}

/// Restores `script` in an edit cycle: the plug-in reads the host's content when the cycle ends.
fn run(controller: &mut tutti_ara::DocumentController, script: &str) {
    configure(controller, script);
}

#[test]
fn the_plug_in_reads_the_timeline_of_a_musical_context_in_end_editing() {
    let plug = plug();
    let (services, asked) = with(Fixed::new(vec![
        tempo(0.0, 0.0),
        tempo(0.5, 1.0),
        tempo(1.0, 2.0),
    ]));
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read context 1 20 0 0 0\n");
    assert_eq!(
        lines("hostRead"),
        ["hostRead subject=context#1 type=20 available=1 grade=3 events=3"]
    );
    assert_eq!(
        lines("hostEvent"),
        [
            "hostEvent index=0 tempo time=0 quarter=0",
            "hostEvent index=1 tempo time=0.5 quarter=1",
            "hostEvent index=2 tempo time=1 quarter=2",
        ]
    );
    // The read came inside the cycle: after its `beginEditing`, before its `endEditing` returned.
    let names = names();
    let read = names.iter().position(|n| n == "hostRead").unwrap();
    let before = &names[..read];
    assert!(
        before.iter().rposition(|n| n == "beginEditing")
            > before.iter().rposition(|n| n == "endEditing"),
        "an edit cycle is open when the plug-in reads: {names:?}"
    );
    assert!(names[read..].iter().any(|n| n == "endEditing"));
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert!(matches!(
        asked[0],
        (
            HostContentRequest::MusicalContext { range: None, .. },
            ContentTypeId::TempoEntries
        )
    ));
    assert_eq!(controller.counts().bad_content, 0);
    assert_eq!(
        lines("destroyContentReader").len(),
        0,
        "the host's reader is not the plug-in's"
    );
}

#[test]
fn a_range_reaches_the_app_and_each_event_type_is_read_back_whole() {
    let plug = plug();
    let events = vec![
        HostContentEvent::Note(
            Note::new(Seconds::new(1.0), Seconds::new(0.25))
                .with_pitch(Hz::new(440.0), tutti_music::Note::A4)
                .with_volume(Normalized::new(0.5).unwrap()),
        ),
        tempo(0.0, 0.0),
        tempo(1.0, 2.0),
        HostContentEvent::Bar(BarSignature::new(
            TimeSignature::from_numbers(7, 8).unwrap(),
            Beat::new(4.0),
        )),
        HostContentEvent::Tuning(
            Tuning::new(
                Hz::new(432.0),
                2,
                [0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0].map(Cents::new),
            )
            .with_name("Just"),
        ),
        HostContentEvent::Key(
            KeySignature::new(-1, [true; 12], Beat::new(8.0)).with_name("F\u{266D} major"),
        ),
        HostContentEvent::Chord(
            Chord::new(
                3,
                0,
                [255, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0],
                Beat::new(12.0),
            )
            .with_name("A"),
        ),
    ];
    let (services, asked) = with(Fixed::new(events));
    let (_init, mut controller) = graph(&plug, services);
    run(
        &mut controller,
        "host_read source 1 10 1 1.5 2\nhost_read context 1 21 0 0 0\nhost_read context 1 31 0 0 0\nhost_read context 1 42 0 0 0\nhost_read context 1 45 0 0 0\n",
    );
    let asked = asked.lock().unwrap().clone();
    let HostContentRequest::AudioSource { id, range } = asked[0].0 else {
        panic!("{asked:?}")
    };
    assert_eq!(id, crate::host_side::SOURCE);
    let range = range.unwrap();
    assert_eq!((range.start().get(), range.duration().get()), (1.5, 2.0));
    assert_eq!(
        lines("hostEvent"),
        [
            "hostEvent index=0 note f=440 pitch=69 vol=0.5 start=1",
            "hostEvent index=0 bar 7/8 at=4",
            "hostEvent index=0 tuning concert=432 root=2 o1=5 name=Just",
            "hostEvent index=0 key root=-1 used=12 name=F\u{266D} major at=8",
            "hostEvent index=0 chord root=3 bass=0 i4=3 name=A at=12",
        ]
    );
    assert_eq!(controller.counts().bad_content, 0);
}

#[test]
fn an_event_that_is_not_valid_is_never_given_to_the_plug_in_and_is_counted() {
    let plug = plug();
    let mut access = Fixed::new(vec![
        HostContentEvent::Note(Note::new(Seconds::new(f64::NAN), Seconds::new(1.0))),
        HostContentEvent::Note(
            Note::new(Seconds::new(2.0), Seconds::new(1.0))
                .with_pitch(Hz::new(f64::INFINITY), tutti_music::Note::A4),
        ),
        HostContentEvent::Bar(BarSignature::new(
            TimeSignature::from_numbers(4, 4).unwrap(),
            Beat::new(0.0),
        )),
        HostContentEvent::Note(Note::new(Seconds::new(3.0), Seconds::new(1.0))),
    ]);
    access.filter = false;
    let (services, _asked) = with(access);
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read source 1 10 0 0 0\n");
    assert_eq!(
        lines("hostEvent"),
        [
            "hostEvent index=0 null",
            "hostEvent index=1 null",
            "hostEvent index=2 null",
            "hostEvent index=3 note f=0 pitch=-2147483648 vol=1 start=3",
        ],
        "NaN, an infinite frequency, and a bar signature of another type than the reader's"
    );
    assert_eq!(controller.counts().bad_content, 3);
}

#[test]
fn a_tempo_map_of_one_point_is_refused_whole_and_accepted_over_a_range() {
    let plug = plug();
    let (services, _) = with(Fixed::new(vec![tempo(0.0, 0.0)]));
    let (_init, mut controller) = graph(&plug, services);
    run(
        &mut controller,
        "host_read context 1 20 0 0 0\nhost_read context 1 20 1 0 5\n",
    );
    assert_eq!(
        lines("hostRead"),
        [
            "hostRead subject=context#1 type=20 available=1 grade=3 reader=null",
            "hostRead subject=context#1 type=20 available=1 grade=3 events=1",
        ],
        "whole, it has too few points; over a range, one is enough"
    );
    assert_eq!(controller.counts().bad_content, 1);
}

#[test]
fn events_out_of_order_are_delivered_and_counted() {
    let plug = plug();
    let (services, _) = with(Fixed::new(vec![
        tempo(0.0, 0.0),
        tempo(2.0, 4.0),
        tempo(1.0, 2.0),
    ]));
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read context 1 20 0 0 0\n");
    assert_eq!(lines("hostEvent").len(), 3);
    assert_eq!(
        lines("hostEvent")[2],
        "hostEvent index=2 tempo time=1 quarter=2"
    );
    assert_eq!(controller.counts().bad_content, 1);
}

#[test]
fn without_a_content_access_the_plug_in_sees_no_such_interface() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().build());
    run(&mut controller, "host_read context 1 20 0 0 0\n");
    assert_eq!(lines("hostRead"), ["hostRead content=absent"]);
}

#[test]
fn a_not_available_content_has_no_grade_and_no_reader() {
    let plug = plug();
    let mut access = Fixed::new(Vec::new());
    access.grade = None;
    let (services, asked) = with(access);
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read source 1 10 0 0 0\n");
    assert_eq!(
        lines("hostRead"),
        ["hostRead subject=source#1 type=10 available=0"]
    );
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn a_call_off_the_model_thread_or_on_a_render_thread_never_reaches_the_app() {
    let plug = plug();
    let access = Fixed::new(Vec::new());
    let (services, asked) = with(access);
    let (_init, controller) = graph(&plug, services);
    let source = host_ref("audio_source", 1);
    // On the model thread the app is asked, inside a call of the binding's or not: a plug-in reads as it paints.
    assert_eq!(unsafe { ara_test_host_content_available(0, source, 10) }, 1);
    assert_eq!(controller.counts().off_model_thread, 0);
    // On another thread.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            assert_eq!(unsafe { ara_test_host_content_available(0, source, 10) }, 0);
        });
    });
    assert_eq!(controller.counts().off_model_thread, 1);
    // On a render thread: refused before any lookup.
    let before = crate::alloc::IN_SCOPE.load(std::sync::atomic::Ordering::Relaxed);
    let scope = tutti_rt_scope::RealtimeScope::enter();
    assert_eq!(unsafe { ara_test_host_content_available(0, source, 10) }, 0);
    drop(scope);
    assert_eq!(
        crate::alloc::IN_SCOPE.load(std::sync::atomic::Ordering::Relaxed),
        before
    );
    assert_eq!(controller.counts().wrong_thread_calls, 1);
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn a_panic_in_the_apps_content_access_is_caught_and_answers_not_available() {
    let plug = plug();
    let mut access = Fixed::new(Vec::new());
    access.panics = true;
    let (services, _) = with(access);
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read source 1 10 0 0 0\n");
    assert_eq!(
        lines("hostRead"),
        ["hostRead subject=source#1 type=10 available=0"]
    );
    assert_eq!(controller.counts().panics, 1);
}

/// The header's rules of the timeline: a whole tempo map has a sync point at quarter 0, and the bar, key and
/// chord events of a musical context need a valid map.
#[test]
fn the_tempo_map_rules_are_held_before_the_plug_in_reads() {
    let signature = TimeSignature::from_numbers(4, 4).unwrap();
    let bar = HostContentEvent::Bar(BarSignature::new(signature, Beat::new(0.0)));
    // A map whose first point is not at quarter 0, then no map at all, then a valid one.
    for (events, valid) in [
        (vec![tempo(0.5, 1.0), tempo(1.0, 2.0), bar.clone()], false),
        (vec![bar.clone()], false),
        (vec![tempo(0.0, 0.0), tempo(1.0, 2.0), bar.clone()], true),
    ] {
        let plug = plug();
        let (services, _) = with(Fixed::new(events));
        let (_init, mut controller) = graph(&plug, services);
        run(
            &mut controller,
            "host_read context 1 20 0 0 0\nhost_read context 1 21 0 0 0\n",
        );
        let reads = lines("hostRead");
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert_eq!(!reads[0].contains("reader=null"), valid, "{reads:?}");
        assert_eq!(!reads[1].contains("reader=null"), valid, "{reads:?}");
        assert_eq!(
            controller.counts().bad_content,
            if valid { 0 } else { 2 },
            "{reads:?}"
        );
    }
}

#[test]
fn a_chord_interval_the_header_does_not_list_is_never_given_to_the_plug_in() {
    let plug = plug();
    let (services, _) = with(Fixed::new(vec![
        tempo(0.0, 0.0),
        tempo(1.0, 2.0),
        HostContentEvent::Chord(Chord::new(
            0,
            0,
            [14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            Beat::new(0.0),
        )),
        HostContentEvent::Chord(Chord::new(
            0,
            0,
            [13, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0],
            Beat::new(1.0),
        )),
    ]));
    let (_init, mut controller) = graph(&plug, services);
    run(&mut controller, "host_read context 1 45 0 0 0\n");
    let events = lines("hostEvent");
    assert_eq!(events[0], "hostEvent index=0 null");
    assert!(
        events[1].starts_with("hostEvent index=1 chord"),
        "{events:?}"
    );
    assert_eq!(controller.counts().bad_content, 1);
}
