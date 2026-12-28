//! What a box says of what plays on it, over ADB: `cargo run -p androidtv --features testing --example atv-says --
//! <host> <credentials.json> [seconds] [port]`. It asks every two seconds and prints what changed, in the box's own words, and
//! what r3cui makes of it. It reads the media sessions and which app is in front, and nothing else. The credentials are those of `atv-pair`, or new ones, and the TV asks whether to
//! allow them.

use androidtv::adb::testing::Look;
use androidtv::Credentials;
use std::time::{Duration, Instant};

const FRONT: &str = "dumpsys window displays | grep -m1 -E 'mCurrentFocus'; dumpsys window | grep -m1 -E 'mCurrentFocus'";

/// The sessions in the box's answer, without what changes by itself.
fn sessions(answer: &str) -> Vec<String> {
    let kept = ["package=", "active=", "state=", "metadata:", "queueTitle=", "description=", "Media button session"];
    answer.lines().map(str::trim).filter(|l| kept.iter().any(|k| l.starts_with(k))).map(str::to_string).collect()
}

/// The same with the places in the titles left out, to see whether anything else has changed.
fn at_rest(lines: &[String]) -> Vec<String> {
    let still = |l: &String| l.split(", ").filter(|p| !["position=", "buffered position=", "updated="].iter().any(|k| p.starts_with(k))).collect::<Vec<_>>().join(", ");
    lines.iter().map(still).collect()
}

/// The app in front, out of `mCurrentFocus=Window{1a2b u0 com.example.films/com.example.films.Main}`.
fn in_front(answer: &str) -> Option<String> {
    let name = answer.lines().find(|l| l.contains('/'))?.split_whitespace().last()?.split('/').next()?;
    Some(name.to_string())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: atv-says <host> <credentials.json> [seconds] [port]";
    let (host, file) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let seconds: u64 = args.next().map_or(Ok(60), |s| s.parse())?;
    let port: u16 = args.next().map_or(Ok(5555), |p| p.parse())?;
    let credentials: Credentials = match std::fs::read_to_string(&file) {
        Ok(json) => serde_json::from_str(&json)?,
        Err(_) => {
            let new = tokio::task::spawn_blocking(Credentials::generate).await??;
            std::fs::write(&file, serde_json::to_string_pretty(&new)?)?;
            new
        }
    };
    let mut look = Look::at(&host, port, &credentials.key_pem, || println!("the TV asks whether to allow it")).await?;
    println!("let in; Android {}", look.says("getprop ro.build.version.release").await?.trim());
    let (start, mut last) = (Instant::now(), (Vec::new(), String::new()));
    while start.elapsed() < Duration::from_secs(seconds) {
        let front = in_front(&look.says(FRONT).await?).unwrap_or_default();
        let (answer, made) = look.playing(Some(&front)).await?;
        let now = (at_rest(&sessions(&answer)), front.clone());
        if now != last {
            println!("\n===== {:>3} s, in front: {front}\n{}\n-- r3cui takes: {made}", start.elapsed().as_secs(), sessions(&answer).join("\n"));
            last = now;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(())
}
