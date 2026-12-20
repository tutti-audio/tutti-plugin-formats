use tutti_ara::DocumentController;

// An edit cycle holds the controller `&mut`: a second cycle needs the first to end.
fn nest(controller: &mut DocumentController) {
    let first = controller.edit().unwrap();
    let second = controller.edit().unwrap();
    drop((first, second));
}

fn main() {}
