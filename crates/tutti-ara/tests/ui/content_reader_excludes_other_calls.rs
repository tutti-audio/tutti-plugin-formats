use tutti_ara::{AudioSourceId, DocumentController, Note};

// A content reader holds the controller `&mut`: the header allows no other call to it in between.
fn interleave(controller: &mut DocumentController, source: AudioSourceId) {
    let availability = controller.content::<Note, _>(source).unwrap().unwrap();
    let reader = controller.content_reader(availability, None).unwrap();
    let _ = controller.content::<Note, _>(source);
    drop(reader);
}

fn main() {}
