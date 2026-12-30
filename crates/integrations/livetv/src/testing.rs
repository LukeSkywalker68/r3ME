//! Stand-ins for the tests: a web server, and a TV box with an app that plays channels.

use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

/// Answers each request by what its path begins with, and keeps what was asked for.
pub(crate) async fn server(answers: Vec<(&'static str, Vec<u8>)>) -> (String, Arc<Mutex<Vec<String>>>) {
    server_saying(answers.into_iter().map(|(start, body)| (start, 200, body)).collect()).await
}

/// The same, with the number each answer goes out under.
pub(crate) async fn server_saying(answers: Vec<(&'static str, u16, Vec<u8>)>) -> (String, Arc<Mutex<Vec<String>>>) {
    serve(answers, "-", Duration::ZERO).await
}

/// One that takes so long for what is at `slow`.
pub(crate) async fn slow_server(answers: Vec<(&'static str, Vec<u8>)>, slow: &'static str, takes: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    serve(answers.into_iter().map(|(start, body)| (start, 200, body)).collect(), slow, takes).await
}

async fn serve(answers: Vec<(&'static str, u16, Vec<u8>)>, slow: &'static str, takes: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (at, asked) = (format!("http://{}", listener.local_addr().unwrap()), Arc::<Mutex<Vec<String>>>::default());
    let heard = asked.clone();
    tokio::spawn(async move {
        loop {
            let (mut to, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(to.read_u8().await.unwrap());
            }
            let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap().to_string();
            let (status, body) = answers.iter().find(|(start, ..)| path.starts_with(start)).map_or((404, Vec::new()), |(_, status, body)| (*status, body.clone()));
            let wait = if path.starts_with(slow) { takes } else { Duration::ZERO };
            heard.lock().unwrap().push(path);
            let head = format!("HTTP/1.1 {status} Said\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            // Others are answered meanwhile.
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                let _ = to.write_all(&[head.as_bytes(), &body].concat()).await;
            });
        }
    });
    (at, asked)
}

/// A box the user watches, with what it shows and what it was told.
pub(crate) struct FakeBox {
    /// Which box it is: with another, another one is watched.
    pub(crate) id: Mutex<String>,
    pub(crate) stage: watch::Sender<Stage>,
    pub(crate) tuned: Mutex<Vec<Tune>>,
    pub(crate) pressed: Mutex<Vec<RemoteKey>>,
    pub(crate) digits: AtomicBool,
    /// What it was told of the app's list the last time.
    pub(crate) list: Mutex<Option<AppList>>,
}

impl FakeBox {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { id: Mutex::new("tv".into()), stage: watch::channel(Stage::default()).0, tuned: Mutex::default(), pressed: Mutex::default(), digits: AtomicBool::new(true), list: Mutex::default() })
    }

    /// The app `app` plays what it calls `title`, and says `subtitle` with it.
    pub(crate) fn plays(&self, app: &str, title: &str, subtitle: &str) {
        let app = Some(App { id: app.into(), name: "A TV app".into() }).filter(|a| !a.id.is_empty());
        self.stage.send_replace(Stage { media: Some(Media { subtitle: subtitle.into(), ..Media::titled(title) }), app, ..Stage::default() });
    }

    /// It names no app for what plays, and takes `front` to be in front.
    pub(crate) fn plays_behind(&self, front: Option<&str>, title: &str, total: Duration) {
        self.stage.send_replace(Stage { media: Some(Media { total, ..Media::titled(title) }), front: front.map(String::from), ..Stage::default() });
    }

    pub(crate) fn tuned(&self) -> Vec<(u32, Option<i32>)> {
        std::mem::take(&mut *self.tuned.lock().unwrap()).into_iter().map(|t| (t.number, t.steps)).collect()
    }
}

impl Links for FakeBox {
    fn boxes(&self) -> Vec<LinkBox> {
        vec![LinkBox { id: self.id.lock().unwrap().clone(), name: "Shield".into(), address: "192.0.2.7".into(), watched: true, digits: self.digits.load(Ordering::Relaxed), ..LinkBox::default() }]
    }

    fn open(&self, _: &str, _: &str) -> Option<Answer<()>> {
        None
    }

    fn look(&self, _: &str) -> Option<Showing> {
        Some(Showing { stage: self.stage.subscribe(), held: Box::new(()) })
    }

    fn press(&self, _: &str, key: RemoteKey) -> bool {
        self.pressed.lock().unwrap().push(key);
        true
    }

    fn tune(&self, _: &str, to: Tune) -> Option<Answer<()>> {
        *self.list.lock().unwrap() = Some(to.list);
        self.tuned.lock().unwrap().push(to);
        Some(Box::pin(async { Ok(()) }))
    }
}
