use tutti_ara::{ContentReader, Note};

fn assert_send<T: Send>() {}

// A content reader is read and destroyed on the model thread.
fn main() {
    assert_send::<ContentReader<'static, Note>>();
}
