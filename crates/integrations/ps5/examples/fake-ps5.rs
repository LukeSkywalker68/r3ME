//! A pretend PS5 at the real ports of this computer would collide with nothing; it takes free ones, and says which. `-- <code>` has
//! it show a code to link a device with.

use ps5::testing::{FakePs5, ACCOUNT};

#[tokio::main]
async fn main() {
    let ps5 = FakePs5::start().await;
    println!("FakePs5 at {:?}, account {ACCOUNT}", ps5.endpoint());
    if let Some(code) = std::env::args().nth(1).and_then(|c| c.parse().ok()) {
        ps5.show_code(Some(code));
    }
    let mut changes = ps5.changes();
    while changes.changed().await.is_ok() {
        ps5.buttons().iter().for_each(|(id, down)| println!("button {id:#x} {}", if *down { "down" } else { "up" }));
        ps5.faults().iter().for_each(|fault| println!("fault: {fault}"));
    }
}
