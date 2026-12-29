//! What sends and hears infrared, without any: a Global Caché iTach on this machine, and the remote's own.

use r3cui_sdk::infrared::{Answer, Code, Emitter, Infrared, Port};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch, Notify};

/// The list once there are `n` on it, which has to be soon.
async fn at_least<T: Clone>(mut list: watch::Receiver<Vec<T>>, n: usize) -> Vec<T> {
    let long_enough = async {
        while list.borrow_and_update().len() < n {
            list.changed().await.expect("open");
        }
    };
    tokio::time::timeout(Duration::from_secs(5), long_enough).await.expect("in time");
    let all = list.borrow().clone();
    all
}

/// An iTach IP2IR with three outputs.
#[derive(Clone)]
pub struct FakeBlaster(Arc<Blaster>);

struct Blaster {
    address: SocketAddr,
    /// The `sendir` lines it was sent, without their beginning.
    sent: watch::Sender<Vec<String>>,
    /// What the other remote sends, for whoever is learning.
    heard: broadcast::Sender<String>,
    learners: watch::Sender<usize>,
    /// Refuses codes with this error.
    broken: Mutex<Option<String>>,
    kick: Notify,
}

impl FakeBlaster {
    pub async fn start() -> Self {
        Self::on("127.0.0.1:0").await
    }

    pub async fn on(address: &str) -> Self {
        let listener = TcpListener::bind(address).await.expect("a free port");
        let blaster = Self(Arc::new(Blaster { address: listener.local_addr().unwrap(), sent: watch::channel(Vec::new()).0, heard: broadcast::channel(8).0, learners: watch::channel(0).0, broken: Mutex::default(), kick: Notify::new() }));
        let this = blaster.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let this = this.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = this.serve(stream) => {}
                        () = this.0.kick.notified() => {}
                    }
                });
            }
        });
        blaster
    }

    pub fn address(&self) -> String {
        self.0.address.to_string()
    }

    /// Waits until it was sent `n` codes, and returns them as `<port>,<id>,<code>`.
    pub async fn sent(&self, n: usize) -> Vec<String> {
        at_least(self.0.sent.subscribe(), n).await
    }

    /// Someone holds a remote to it and presses a key, once it is learning.
    pub async fn press(&self, sendir: &str) {
        let mut learners = self.0.learners.subscribe();
        learners.wait_for(|n| *n > 0).await.unwrap();
        let _ = self.0.heard.send(sendir.to_string());
    }

    pub fn refuse(&self, with: Option<&str>) {
        *self.0.broken.lock().unwrap() = with.map(str::to_string);
    }

    /// Hangs up on everybody.
    pub fn hang_up(&self) {
        self.0.kick.notify_waiters();
    }

    async fn serve(&self, stream: TcpStream) -> std::io::Result<()> {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read);
        let mut heard = self.0.heard.subscribe();
        let mut learning = false;
        loop {
            let mut line = Vec::new();
            let answer = tokio::select! {
                read = lines.read_until(b'\r', &mut line) => {
                    if read? == 0 {
                        if learning {
                            self.0.learners.send_modify(|n| *n -= 1);
                        }
                        return Ok(());
                    }
                    let line = String::from_utf8_lossy(&line).trim().to_string();
                    match line.split_once(',').map_or((line.as_str(), ""), |(what, rest)| (what, rest)) {
                        ("getdevices", _) => "device,0,0 ETHERNET\rdevice,1,3 IR\rendlistdevices".to_string(),
                        ("get_IRL", _) => {
                            learning = true;
                            self.0.learners.send_modify(|n| *n += 1);
                            "IR Learner Enabled".into()
                        }
                        ("stop_IRL", _) => {
                            learning = false;
                            self.0.learners.send_modify(|n| *n -= 1);
                            "IR Learner Disabled".into()
                        }
                        ("sendir", code) => {
                            let broken = self.0.broken.lock().unwrap().clone();
                            let to: Vec<&str> = code.splitn(3, ',').collect();
                            match broken {
                                Some(error) => error,
                                None => {
                                    self.0.sent.send_modify(|s| s.push(code.to_string()));
                                    format!("completeir,{},{}", to[0], to[1])
                                }
                            }
                        }
                        _ => "ERR_0:0,001".into(),
                    }
                }
                Ok(code) = heard.recv() => {
                    if !learning {
                        continue;
                    }
                    code
                }
            };
            write.write_all(format!("{answer}\r").as_bytes()).await?;
        }
    }
}

/// The remote's own infrared, with a dock that can learn: what was sent is kept, and what the dock hears is up to the
/// test.
#[derive(Clone)]
pub struct FakeInfrared(Arc<Own>);

struct Own {
    emitters: Mutex<Vec<Emitter>>,
    sent: watch::Sender<Vec<(String, Option<String>, String)>>,
    heard: broadcast::Sender<Code>,
    learners: watch::Sender<usize>,
    /// What sending a code takes.
    takes: Mutex<Duration>,
}

/// One learning at a dock, over when it is dropped.
struct Listening(FakeInfrared);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0 .0.learners.send_modify(|n| *n -= 1);
    }
}

impl Default for FakeInfrared {
    fn default() -> Self {
        let port = |id: &str| Port { id: id.into(), name: format!("Output {id}") };
        let emitters = vec![
            Emitter { id: "internal".into(), name: "Remote 3".into(), own: true, up: true, learns: false, ports: Vec::new() },
            Emitter { id: "dock-1".into(), name: "Living room dock".into(), own: false, up: true, learns: true, ports: vec![port("1"), port("2")] },
        ];
        Self(Arc::new(Own { emitters: Mutex::new(emitters), sent: watch::channel(Vec::new()).0, heard: broadcast::channel(8).0, learners: watch::channel(0).0, takes: Mutex::default() }))
    }
}

impl FakeInfrared {
    pub fn set_up(&self, id: &str, up: bool) {
        self.0.emitters.lock().unwrap().iter_mut().filter(|e| e.id == id).for_each(|e| e.up = up);
    }

    /// From now on each code takes this long to send.
    pub fn slow(&self, takes: Duration) {
        *self.0.takes.lock().unwrap() = takes;
    }

    /// Waits until `n` codes were sent, and returns them as emitter, output and code.
    pub async fn sent(&self, n: usize) -> Vec<(String, Option<String>, String)> {
        at_least(self.0.sent.subscribe(), n).await
    }

    /// Someone holds a remote to the dock and presses a key, once it is learning.
    pub async fn press(&self, code: &str) {
        let mut learners = self.0.learners.subscribe();
        learners.wait_for(|n| *n > 0).await.unwrap();
        let _ = self.0.heard.send(code.parse().expect("a code"));
    }

    pub fn learning(&self) -> usize {
        *self.0.learners.borrow()
    }
}

impl Infrared for FakeInfrared {
    fn emitters(&self) -> Answer<Vec<Emitter>> {
        let all = self.0.emitters.lock().unwrap().clone();
        Box::pin(async move { Ok(all) })
    }

    fn send(&self, emitter: &str, port: Option<&str>, code: &Code) -> Answer<()> {
        let up = self.0.emitters.lock().unwrap().iter().any(|e| e.id == emitter && e.up);
        let takes = *self.0.takes.lock().unwrap();
        if up {
            self.0.sent.send_modify(|s| s.push((emitter.into(), port.map(str::to_string), code.to_string())));
        }
        Box::pin(async move {
            if !takes.is_zero() {
                tokio::time::sleep(takes).await;
            }
            up.then_some(()).ok_or_else(|| "The dock is not there".to_string())
        })
    }

    fn learn(&self, _emitter: &str) -> Answer<Code> {
        let this = self.clone();
        Box::pin(async move {
            let mut heard = this.0.heard.subscribe();
            this.0.learners.send_modify(|n| *n += 1);
            let _listening = Listening(this);
            heard.recv().await.map_err(|e| e.to_string())
        })
    }
}
