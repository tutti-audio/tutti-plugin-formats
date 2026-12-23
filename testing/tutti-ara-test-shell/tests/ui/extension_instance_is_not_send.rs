use tutti_ara::ExtensionInstance;

// The role calls belong to the controller's thread.
fn needs_send<T: Send>() {}

fn main() {
    needs_send::<ExtensionInstance>();
}
