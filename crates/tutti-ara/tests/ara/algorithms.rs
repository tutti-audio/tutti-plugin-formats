//! Processing algorithm selection and the licence query, against the C plug-in that answers what its archive
//! script says (see `c/ara_test_plugin.c`). Every expected figure is the script's or the header's.

use tutti_ara::{ContentTypeId, ErrorKind, TransformationFlags};

use crate::host_side::{SOURCE, graph, services};
use crate::rig::*;

const THREE: &str = "algorithms 3\nalgorithm 0 auto Automatic\nalgorithm 1 poly Polyphonic\nalgorithm 2 mono Melodic\n";

fn listed(
    controller: &tutti_ara::DocumentController,
) -> Vec<Result<(tutti_ara::AlgorithmIndex, tutti_ara::AlgorithmProperties), tutti_ara::Error>> {
    controller.processing_algorithms().unwrap().collect()
}

#[test]
fn the_algorithms_are_the_plug_ins_list_in_its_order() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, THREE);
    unsafe { ara_test_log_clear() };
    let algorithms = controller.processing_algorithms().unwrap();
    assert_eq!(algorithms.len(), 3);
    let items: Vec<_> = algorithms.map(Result::unwrap).collect();
    let seen: Vec<_> = items
        .iter()
        .map(|(index, props)| {
            (
                index.get(),
                props.persistent_id.as_str(),
                props.name.as_str(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (0, "auto", "Automatic"),
            (1, "poly", "Polyphonic"),
            (2, "mono", "Melodic")
        ]
    );
    assert_eq!(
        names(),
        [
            "getProcessingAlgorithmsCount",
            "getProcessingAlgorithmProperties",
            "getProcessingAlgorithmProperties",
            "getProcessingAlgorithmProperties",
        ]
    );
    assert_eq!(
        lines("getProcessingAlgorithmProperties"),
        [
            "getProcessingAlgorithmProperties index=0",
            "getProcessingAlgorithmProperties index=1",
            "getProcessingAlgorithmProperties index=2",
        ]
    );
}

#[test]
fn a_plug_in_with_no_count_or_a_count_of_zero_offers_no_algorithms_and_is_not_asked_for_them() {
    // The index of a plug-in that does offer algorithms: taken in the first round, used in both.
    let mut index = None;
    for missing_count in [false, true] {
        let plug = plug();
        if missing_count {
            unsafe { ara_test_set_missing(c"getProcessingAlgorithmsCount".as_ptr()) };
        }
        let (_init, mut controller) = graph(&plug, services());
        if !missing_count {
            configure(&mut controller, THREE);
            index = Some(listed(&controller).remove(0).unwrap().0);
        }
        configure(&mut controller, "algorithms 0\n");
        unsafe { ara_test_log_clear() };
        assert!(
            listed(&controller).is_empty(),
            "missing count: {missing_count}"
        );
        let error = controller.algorithm_for(SOURCE).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
        let error = controller
            .edit()
            .unwrap()
            .request_algorithm(SOURCE, index.unwrap())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
        // "the other related functions below must not be called".
        assert!(
            names()
                .iter()
                .filter(|name| name.contains("Algorithm"))
                .all(|name| name == "getProcessingAlgorithmsCount"),
            "{:?}",
            names()
        );
    }
}

#[test]
fn a_plug_in_with_the_count_and_without_another_algorithm_call_is_malformed() {
    for missing in [
        c"getProcessingAlgorithmProperties",
        c"getProcessingAlgorithmForAudioSource",
        c"requestProcessingAlgorithmForAudioSource",
    ] {
        // The header says "implemented if getProcessingAlgorithmsCount() is implemented", whatever the count.
        for script in ["algorithms 0\n", THREE] {
            let plug = plug();
            unsafe { ara_test_set_missing(missing.as_ptr()) };
            let (_init, mut controller) = graph(&plug, services());
            configure(&mut controller, script);
            let what = format!("{missing:?} / {script}");
            let error = controller.processing_algorithms().unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Malformed, "{what}: {error}");
            let error = controller.algorithm_for(SOURCE).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Malformed, "{what}: {error}");
        }
    }
}

#[test]
fn an_algorithm_the_plug_in_describes_badly_is_a_malformed_item_and_the_others_are_read() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    // 1: no struct, 2: a structSize below the first revision's, 3: no name.
    configure(
        &mut controller,
        "algorithms 5\nalgorithm 0 a A\nalgorithm 1 b B\nalgorithm 2 c C\nalgorithm 3 d D\nalgorithm 4 e E\nalgorithm_mode 1 1\nalgorithm_mode 2 2\nalgorithm_mode 3 3\n",
    );
    let items = listed(&controller);
    let kinds: Vec<_> = items
        .iter()
        .map(|item| {
            item.as_ref()
                .map_err(tutti_ara::Error::kind)
                .map(|(_, p)| p.name.clone())
        })
        .collect();
    assert_eq!(
        kinds,
        [
            Ok("A".to_owned()),
            Err(ErrorKind::Malformed),
            Err(ErrorKind::Malformed),
            Err(ErrorKind::Malformed),
            Ok("E".to_owned()),
        ]
    );
}

#[test]
fn the_algorithm_of_a_source_is_the_plug_ins_answer_and_a_request_belongs_to_the_edit_cycle() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, &format!("{THREE}algorithm_of 1 0\n"));
    unsafe { ara_test_log_clear() };
    assert_eq!(controller.algorithm_for(SOURCE).unwrap().get(), 0);
    assert_eq!(
        lines("getProcessingAlgorithmForAudioSource"),
        ["getProcessingAlgorithmForAudioSource ref=0x30001"]
    );
    let last = listed(&controller).pop().unwrap().unwrap().0;
    assert_eq!(last.get(), 2);
    unsafe { ara_test_log_clear() };
    controller
        .edit()
        .unwrap()
        .request_algorithm(SOURCE, last)
        .unwrap();
    // Inside beginEditing .. endEditing (the plug-in saw `editing=1`), asked once, naming the source.
    assert_eq!(
        names(),
        [
            "beginEditing",
            "getProcessingAlgorithmsCount",
            "requestProcessingAlgorithmForAudioSource",
            "endEditing"
        ]
    );
    assert_eq!(
        lines("requestProcessingAlgorithmForAudioSource"),
        ["requestProcessingAlgorithmForAudioSource ref=0x30001 index=2 editing=1"]
    );
    assert_eq!(controller.algorithm_for(SOURCE).unwrap(), last);

    // Refused before the plug-in: an unknown source.
    unsafe { ara_test_log_clear() };
    let error = controller
        .edit()
        .unwrap()
        .request_algorithm(tutti_ara::AudioSourceId::new(9), last)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    let error = controller
        .algorithm_for(tutti_ara::AudioSourceId::new(9))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    assert!(lines("requestProcessingAlgorithmForAudioSource").is_empty());
    assert!(lines("getProcessingAlgorithmForAudioSource").is_empty());
}

#[test]
fn an_index_past_the_plug_ins_list_is_refused_before_it_and_an_answer_past_it_is_malformed() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, THREE);
    let last = listed(&controller).pop().unwrap().unwrap().0;
    // The plug-in's list shrinks (another version): index 2 is now out of bounds in the plug-in.
    configure(&mut controller, "algorithms 2\n");
    unsafe { ara_test_log_clear() };
    let error = controller
        .edit()
        .unwrap()
        .request_algorithm(SOURCE, last)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    assert!(lines("requestProcessingAlgorithmForAudioSource").is_empty());
    // An answer outside the list, negative or past the count.
    for answer in [2, 7, -1] {
        configure(&mut controller, &format!("algorithm_of 1 {answer}\n"));
        let error = controller.algorithm_for(SOURCE).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{answer}: {error}");
    }
}

#[test]
fn a_negative_count_is_malformed() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "algorithms -1\n");
    let error = controller.processing_algorithms().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
}

#[test]
fn the_algorithm_calls_are_busy_while_a_content_reader_is_open() {
    use tutti_ara::Note;
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        &format!("{THREE}content source 1 10 1 2 4 -1 0\n"),
    );
    let availability = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    std::mem::forget(controller.content_reader(availability, None).unwrap());
    unsafe { ara_test_log_clear() };
    assert_eq!(
        controller.processing_algorithms().unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        controller.algorithm_for(SOURCE).unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert!(lines("getProcessingAlgorithm").is_empty());
}

#[test]
fn the_licence_is_asked_with_the_types_and_flags_and_without_the_dialog() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    // The plug-in's own default is "not licensed".
    unsafe { ara_test_log_clear() };
    assert!(
        !controller
            .is_licensed(&[], TransformationFlags::NO_CHANGES)
            .unwrap()
    );
    // "If not intending to use analysis, the count should be 0 and the array pointer NULL."
    assert_eq!(
        lines("isLicensedForCapabilities"),
        ["isLicensedForCapabilities modal=0 count=0 null=1 types=- flags=0"]
    );

    configure(&mut controller, "licensed 1\n");
    unsafe { ara_test_log_clear() };
    let flags = TransformationFlags::TIMESTRETCH | TransformationFlags::CONTENT_BASED_FADES;
    assert!(
        controller
            .is_licensed(&[ContentTypeId::Notes, ContentTypeId::TempoEntries], flags)
            .unwrap()
    );
    // 10 and 20 are the types of notes and tempo entries; the flags are the header's 1 | 4 | 8.
    assert_eq!(
        lines("isLicensedForCapabilities"),
        ["isLicensedForCapabilities modal=0 count=2 null=0 types=10,20 flags=13"]
    );
}

#[test]
fn the_activation_variant_asks_for_the_modal_dialog() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "licensed 1\n");
    unsafe { ara_test_log_clear() };
    assert!(
        controller
            .is_licensed_with_activation(&[ContentTypeId::Notes], TransformationFlags::NO_CHANGES)
            .unwrap()
    );
    assert_eq!(
        lines("isLicensedForCapabilities"),
        ["isLicensedForCapabilities modal=1 count=1 null=0 types=10 flags=0"]
    );
    configure(&mut controller, "licensed 0\n");
    assert!(
        !controller
            .is_licensed_with_activation(&[], TransformationFlags::NO_CHANGES)
            .unwrap()
    );
}

#[test]
fn the_licence_query_refuses_what_the_factory_does_not_offer_before_the_plug_in() {
    let plug = plug();
    // The factory supports only a time stretch.
    unsafe { ara_test_set_transformation_flags(1) };
    let (_init, controller) = graph(&plug, services());
    unsafe { ara_test_log_clear() };
    // The C factory analyses notes and tempo entries only.
    let error = controller
        .is_licensed(
            &[ContentTypeId::SheetChords],
            TransformationFlags::NO_CHANGES,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{error}");
    let error = controller
        .is_licensed(&[], TransformationFlags::TIMESTRETCH_REFLECTING_TEMPO)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unsupported, "{error}");
    assert!(lines("isLicensedForCapabilities").is_empty());
    // What the factory does offer is asked.
    controller
        .is_licensed(&[ContentTypeId::Notes], TransformationFlags::TIMESTRETCH)
        .unwrap();
    assert_eq!(lines("isLicensedForCapabilities").len(), 1);
}

#[test]
fn a_plug_in_without_the_licence_call_is_licensed_and_is_not_asked() {
    let plug = plug();
    unsafe { ara_test_set_missing(c"isLicensedForCapabilities".as_ptr()) };
    let (_init, mut controller) = graph(&plug, services());
    unsafe { ara_test_log_clear() };
    assert!(
        controller
            .is_licensed(&[ContentTypeId::Notes], TransformationFlags::NO_CHANGES)
            .unwrap()
    );
    assert!(
        controller
            .is_licensed_with_activation(&[], TransformationFlags::NO_CHANGES)
            .unwrap()
    );
    assert!(log().is_empty(), "{:?}", log());
}

#[test]
fn an_algorithm_count_above_what_a_host_reads_is_malformed() {
    for count in [(1 << 20) + 1, i32::MAX] {
        let plug = plug();
        let (_init, mut controller) = graph(&plug, services());
        configure(&mut controller, &format!("algorithms {count}\n"));
        let error = controller.processing_algorithms().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
    }
}
