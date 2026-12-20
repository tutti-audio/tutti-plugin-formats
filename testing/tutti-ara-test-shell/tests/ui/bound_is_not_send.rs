use tutti_ara::Bound;

// The role calls belong to the controller's thread.
fn needs_send<T: Send>() {}

fn main() {
    needs_send::<Bound<tutti_ara::clap::Clap>>();
}
