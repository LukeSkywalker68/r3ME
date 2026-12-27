//! A stand-in receiver for the desktop UI:
//! `cargo run -p denon --features testing --example fake-denon [port] [marantz]`.
//! It listens on 127.0.0.1, port 2323 for control unless another is given and 8080 for the web, plays a record on its
//! network input, and prints what it is told. In the app, its address is `127.0.0.1:2323`.

use denon::testing::{FakeOptions, FakeReceiver};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port: u16 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(2323);
    let marantz = args.iter().any(|a| a == "marantz");
    let receiver = FakeReceiver::start_with(FakeOptions { control_addr: format!("127.0.0.1:{port}"), web_addr: "127.0.0.1:8080".into(), marantz, ..FakeOptions::default() }).await;
    receiver.play(Some(["So What", "Miles Davis", "Kind of Blue"]));
    println!("FakeReceiver on 127.0.0.1 (control {port}, web 8080)");
    let mut told = 0;
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return,
            _ = poll.tick() => {
                let said = receiver.said();
                said[told..].iter().for_each(|line| println!("{line}"));
                told = said.len();
            }
        }
    }
}
