use tutti_ara::DocumentController;

fn assert_send<T: Send>() {}

// The controller belongs to the model thread.
fn main() {
    assert_send::<DocumentController>();
}
