//! A made-up Eversolo to try r3cui against: `fake-eversolo [address] [picture]`. The picture stands in for every cover.
//! Its power key works too, as long as r3cui wakes it at the address printed.

use eversolo::testing::FakeStreamer;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| format!("127.0.0.1:{}", 9529));
    let fake = FakeStreamer::at(&addr).await?;
    if let Some(picture) = args.next() {
        let picture = std::fs::read(picture)?;
        fake.with(|s| s.cover = Some(picture));
    }
    println!("a made-up Eversolo on http://{}, woken at {}", fake.addr(), fake.wake_at());
    let mut seen = 0;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
        }
        let told = fake.told();
        told[seen..].iter().for_each(|t| println!("{t}"));
        seen = told.len();
    }
}
