use tutti_ara::DocumentController;
use tutti_rt_main_thread::MainThreadMarker;

// `close` takes the controller by value: an open edit cycle borrows it.
fn close_during_a_cycle(controller: DocumentController, main: MainThreadMarker) {
    let mut controller = controller;
    let edit = controller.edit().unwrap();
    let _ = controller.close(main);
    drop(edit);
}

fn main() {}
