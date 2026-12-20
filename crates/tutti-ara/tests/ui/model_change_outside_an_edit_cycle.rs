use tutti_ara::{DocumentController, MusicalContextId, MusicalContextProperties};

// The model calls are methods of the `Edit` guard: the controller has none.
fn change(controller: &mut DocumentController) {
    let _ = controller.create_musical_context(MusicalContextId::new(1), &MusicalContextProperties::new());
}

fn main() {}
