//! A PS5 in this process, as far as a remote has to do with one: it tells how it is, is linked with a code, wakes, and holds a
//! session that takes buttons. It reads what it is sent the way the console has to, and refuses what is not signed as it should be.

use crate::credentials::{from_hex, hex};
use crate::crypt::{hmac, random, Block, Messages, Packets, REMOTE};
use crate::message::{Bang, Disconnect, Said, Takion};
use crate::pairing::{FILLING, HALVES};
use crate::session::{chunk, key_of, nonce_of, HEAD};
use crate::{keys, pairing, Credentials, Endpoint, Ports};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use k256::ecdh::diffie_hellman;
use k256::elliptic_curve::sec1::ToEncodedPoint;
use prost::Message as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{broadcast, watch};

pub const ACCOUNT: &str = "AQIDBAUGBwg=";
const SESSION: &str = "a session that is open";
const TAG: u32 = 0x1572_F4B2;

#[derive(Default)]
struct State {
    on: bool,
    /// The code on its screen, while it links.
    code: Option<u32>,
    linked: Option<Credentials>,
    /// Somebody else has a session.
    in_use: bool,
    has_passcode: bool,
    /// It is there and nothing of it is heard, as with the network gone.
    is_silent: bool,
    sessions: usize,
    /// How many times it was asked to wake.
    wakes: usize,
    /// The buttons, by their numbers, as they went down and up.
    buttons: Vec<(u8, bool)>,
    /// What was not as a console wants it.
    faults: Vec<String>,
    /// Of the session that is open: how its messages are read, and who sends its packets.
    messages: Option<Messages>,
    packets: Option<Packets>,
    peer: Option<SocketAddr>,
}

struct Shared {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    /// The session is over.
    over: broadcast::Sender<()>,
    stream: UdpSocket,
}

impl Shared {
    fn change<T>(&self, how: impl FnOnce(&mut State) -> T) -> T {
        let made = how(&mut self.state.lock().unwrap());
        self.changed.send_modify(|n| *n += 1);
        made
    }

    fn fault(&self, what: impl Into<String>) {
        self.change(|s| s.faults.push(what.into()));
    }
}

#[derive(Clone)]
pub struct FakePs5 {
    ports: Ports,
    shared: Arc<Shared>,
}

impl FakePs5 {
    /// One that is on and linked to nobody.
    pub async fn start() -> Self {
        let local = |port: u16| ("127.0.0.1", port);
        let discovery = UdpSocket::bind(local(0)).await.unwrap();
        let (control, asks) = loop {
            let control = TcpListener::bind(local(0)).await.unwrap();
            if let Ok(asks) = UdpSocket::bind(control.local_addr().unwrap()).await {
                break (control, asks);
            }
        };
        let stream = UdpSocket::bind(local(0)).await.unwrap();
        let ports = Ports { discovery: discovery.local_addr().unwrap().port(), control: control.local_addr().unwrap().port(), stream: stream.local_addr().unwrap().port() };
        let shared = Arc::new(Shared { state: Mutex::new(State { on: true, ..State::default() }), changed: watch::channel(0).0, over: broadcast::channel(4).0, stream });
        tokio::spawn(tell(discovery, shared.clone()));
        tokio::spawn(offer_to_link(asks, shared.clone()));
        tokio::spawn(take_packets(shared.clone()));
        tokio::spawn(show_picture(shared.clone()));
        tokio::spawn({
            let shared = shared.clone();
            async move {
                while let Ok((stream, _)) = control.accept().await {
                    let shared = shared.clone();
                    tokio::spawn(async move { drop(serve(stream, &shared).await) });
                }
            }
        });
        Self { ports, shared }
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint { host: "127.0.0.1".into(), ports: self.ports }
    }

    /// Opens its page to link a device, or closes it.
    pub fn show_code(&self, code: Option<u32>) {
        self.shared.change(|s| s.code = code);
    }

    /// Linked already, to whoever has these.
    pub fn link(&self) -> Credentials {
        let credentials = new_credentials();
        self.shared.change(|s| s.linked = Some(credentials.clone()));
        credentials
    }

    pub fn forget(&self) {
        self.shared.change(|s| s.linked = None);
    }

    pub fn set_on(&self, on: bool) {
        self.shared.change(|s| s.on = on);
        if !on {
            let _ = self.shared.over.send(());
        }
    }

    pub fn set_in_use(&self, yes: bool) {
        self.shared.change(|s| s.in_use = yes);
    }

    pub fn set_passcode(&self, yes: bool) {
        self.shared.change(|s| s.has_passcode = yes);
    }

    pub fn set_silent(&self, yes: bool) {
        self.shared.change(|s| s.is_silent = yes);
    }

    pub fn is_on(&self) -> bool {
        self.shared.state.lock().unwrap().on
    }

    pub fn wakes(&self) -> usize {
        self.shared.state.lock().unwrap().wakes
    }

    pub fn sessions(&self) -> usize {
        self.shared.state.lock().unwrap().sessions
    }

    /// How many times a button went down or up since they were taken last.
    pub fn presses(&self) -> usize {
        self.shared.state.lock().unwrap().buttons.len()
    }

    /// What was pressed since this was asked last.
    pub fn buttons(&self) -> Vec<(u8, bool)> {
        std::mem::take(&mut self.shared.state.lock().unwrap().buttons)
    }

    pub fn faults(&self) -> Vec<String> {
        self.shared.state.lock().unwrap().faults.clone()
    }

    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changed.subscribe()
    }

    /// Waits until that is so of it.
    pub async fn until(&self, what: &str, is_so: impl Fn(&Self) -> bool) {
        let mut changes = self.changes();
        let so = async {
            while !is_so(self) {
                changes.changed().await.unwrap();
            }
        };
        tokio::time::timeout(Duration::from_secs(10), so).await.unwrap_or_else(|_| panic!("{what}; faults: {:?}", self.faults()));
    }
}

fn new_credentials() -> Credentials {
    let digits = format!("{:08x}", u32::from_be_bytes(random()) | 0x1000_0000);
    Credentials { registered: hex(digits.as_bytes()), key: random() }
}

async fn tell(socket: UdpSocket, shared: Arc<Shared>) {
    let mut asked = [0; 2048];
    while let Ok((n, from)) = socket.recv_from(&mut asked).await {
        if shared.state.lock().unwrap().is_silent {
            continue;
        }
        let asked = String::from_utf8_lossy(&asked[..n]).into_owned();
        if asked.starts_with("SRCH * HTTP/1.1\n") {
            let how = if shared.state.lock().unwrap().on { "200 Ok" } else { "620 Server Standby" };
            let _ = socket.send_to(format!("HTTP/1.1 {how}\nhost-id:0123456789AB\nhost-type:PS5\nhost-name:Pretend PS5\nhost-request-port:997\n").as_bytes(), from).await;
        } else if asked.starts_with("WAKEUP * HTTP/1.1\n") {
            let wanted = shared.state.lock().unwrap().linked.as_ref().and_then(Credentials::to_wake);
            let is_it = wanted.is_some_and(|n| asked.contains(&format!("\nuser-credential:{n}\n")));
            shared.change(|s| if is_it { (s.on, s.wakes) = (true, s.wakes + 1) } else { s.faults.push("a stranger wakes it".into()) });
        }
    }
}

async fn offer_to_link(socket: UdpSocket, shared: Arc<Shared>) {
    let mut asked = [0; 64];
    while let Ok((n, from)) = socket.recv_from(&mut asked).await {
        if &asked[..n] == b"SRC3" && shared.state.lock().unwrap().code.is_some() {
            let _ = socket.send_to(b"RES3", from).await;
        }
    }
}

async fn serve(mut stream: TcpStream, shared: &Arc<Shared>) -> std::io::Result<()> {
    let deaf = { let s = shared.state.lock().unwrap(); !s.on || s.is_silent };
    if deaf {
        return Ok(());
    }
    let mut all = Vec::new();
    let end = loop {
        if let Some(at) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if stream.read_buf(&mut all).await? == 0 {
            return Ok(());
        }
    };
    let mut body = all.split_off(end);
    let head = String::from_utf8_lossy(&all).into_owned();
    let field = |name: &str| head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
    let length: usize = field("Content-Length").parse().unwrap_or(0);
    while body.len() < length && stream.read_buf(&mut body).await? > 0 {}
    let refuse = |reason: &str| format!("HTTP/1.1 403 Forbidden\r\nRP-Application-Reason: {reason}\r\nContent-Length: 0\r\n\r\n").into_bytes();
    match path.as_str() {
        "/sie/ps5/rp/sess/rgst" => {
            let code = shared.state.lock().unwrap().code;
            let Some(code) = code.filter(|_| body.len() > FILLING) else { return stream.write_all(&refuse("80108b09")).await };
            let mut mixed = [0; 16];
            HALVES.iter().for_each(|(at, half)| mixed[*half..half + 8].copy_from_slice(&body[*at..at + 8]));
            let nonce: Block = std::array::from_fn(|i| mixed[i].wrapping_sub(i as u8).wrapping_add(45) ^ keys::NONCE[i]);
            let mut messages = Messages::new(pairing::key_of(code), nonce);
            let told = String::from_utf8_lossy(&messages.decrypt(&body[FILLING..])).into_owned();
            let Some(account) = told.lines().find_map(|l| l.strip_prefix("Np-AccountId: ")) else { return stream.write_all(&refuse("80108b09")).await };
            if account != ACCOUNT {
                return stream.write_all(&refuse("80108b02")).await;
            }
            let given = new_credentials();
            shared.change(|s| (s.linked, s.code) = (Some(given.clone()), None));
            let keys = messages.encrypt(format!("AP-Ssid: 00\r\nPS5-Mac: 0123456789ab\r\nPS5-RegistKey: {}\r\nPS5-Nickname: Pretend PS5\r\nRP-KeyType: 2\r\nRP-Key: {}\r\n", given.registered, hex(&given.key)).as_bytes());
            stream.write_all(&[format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", keys.len()).into_bytes(), keys].concat()).await
        }
        "/sie/ps5/rp/sess/init" => {
            let (linked, in_use) = shared.change(|s| (s.linked.clone(), s.in_use));
            let Some(linked) = linked.filter(|l| l.registered == field("RP-Registkey")) else { return stream.write_all(&refuse("80108b09")).await };
            if in_use {
                return stream.write_all(&refuse("80108b10")).await;
            }
            let nonce = random();
            shared.change(|s| s.messages = Some(Messages::new(key_of(&nonce, &linked), nonce_of(&nonce))));
            stream.write_all(format!("HTTP/1.1 200 OK\r\nRP-Nonce: {}\r\nContent-Length: 0\r\n\r\n", BASE64.encode(nonce)).as_bytes()).await
        }
        "/sie/ps5/rp/sess/ctrl" => {
            let (messages, linked, passcode) = shared.change(|s| (s.messages.take(), s.linked.clone(), s.has_passcode));
            let Some((mut messages, linked)) = messages.zip(linked) else { return stream.write_all(&refuse("80108b09")).await };
            let told = ["RP-Auth", "RP-Did", "RP-OSType", "RP-StartBitrate", "RP-StreamingType"].map(|name| messages.decrypt(&BASE64.decode(field(name)).unwrap_or_default()));
            let wanted = [from_hex(&linked.registered).unwrap(), vec![0; 8]].concat();
            if told[0] != wanted || told[1].len() != 32 || told[2] != b"Win10.0.0\0" || told[4] != [1, 0, 0, 0] {
                shared.fault("the session was asked for in another way");
                return stream.write_all(&refuse("80108b09")).await;
            }
            let model = BASE64.encode(messages.encrypt(&[2, 0, 0, 0]));
            let (kind, body) = if passcode { (0x04, vec![0]) } else { (0x33, [&[0, 0], SESSION.as_bytes()].concat()) };
            let body = messages.encrypt(&body);
            let first = [&(body.len() as u32).to_be_bytes()[..], &[0, kind, 0, 0], &body].concat();
            shared.change(|s| (s.messages, s.packets, s.sessions) = (Some(messages), None, s.sessions + 1));
            let mut over = shared.over.subscribe();
            // The first message comes right behind the head, in pieces.
            let answer = [format!("HTTP/1.1 200 OK\r\nRP-Server-Type: {model}\r\nRP-Version: 1.0\r\n\r\n").into_bytes(), first].concat();
            let (one, two) = answer.split_at(answer.len() - 5);
            stream.write_all(one).await?;
            tokio::time::sleep(Duration::from_millis(20)).await;
            stream.write_all(two).await?;
            stream.write_all(&[0, 0, 0, 0, 0, 0xFE, 0, 0]).await?;
            let mut heard = [0; 8];
            loop {
                tokio::select! {
                    n = stream.read_exact(&mut heard) => { n?; }
                    _ = over.recv() => return Ok(()),
                }
                match heard {
                    [0, 0, 0, 0, 1, 0xFE, 0, 0] => {}
                    [0, 0, 0, 0, 0, 0x50, 0, 0] => {
                        let peer = shared.change(|s| { s.on = false; s.peer });
                        if let Some(peer) = peer {
                            let bye = Takion { kind: Said::Disconnect.into(), disconnect: Some(Disconnect { reason: "Server shutting down".into() }), ..Takion::default() };
                            let _ = shared.stream.send_to(&data(3, &bye), peer).await;
                        }
                        return Ok(());
                    }
                    other => shared.fault(format!("a message {other:02x?}")),
                }
            }
        }
        _ => stream.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n").await,
    }
}

fn control(kind: u8, body: &[u8]) -> Vec<u8> {
    [&[0, 0, 0, 0, 1][..], &[0; 8], &[kind, 0], &(body.len() as u16 + 4).to_be_bytes(), body].concat()
}

fn data(number: u32, said: &Takion) -> Vec<u8> {
    control(chunk::DATA, &[&number.to_be_bytes()[..], &[0, 9, 0, 0, 0], &said.encode_to_vec()].concat())
}

/// Whether a packet is signed for its place. `clear` is what counts as empty in it then.
fn is_signed(s: &mut State, packet: &[u8], signature: usize, at: usize, clear: std::ops::Range<usize>) -> bool {
    let Some(packets) = &mut s.packets else { return false };
    packets.at = u64::from(u32::from_be_bytes(packet[at..at + 4].try_into().unwrap()));
    let mut plain = packet.to_vec();
    plain[clear].fill(0);
    packets.sign(&plain) == packet[signature..signature + 4]
}

/// For as long as there is a session.
async fn show_picture(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let to = { let s = shared.state.lock().unwrap(); s.peer.filter(|_| s.on && !s.is_silent && s.packets.is_some()) };
        if let Some(to) = to {
            let _ = shared.stream.send_to(&[0x12; 900], to).await;
        }
    }
}

async fn take_packets(shared: Arc<Shared>) {
    let mut packet = vec![0; 8192];
    while let Ok((n, from)) = shared.stream.recv_from(&mut packet).await {
        let deaf = { let s = shared.state.lock().unwrap(); !s.on || s.is_silent };
        if deaf {
            continue;
        }
        for answer in take(&shared, &packet[..n], from) {
            let _ = shared.stream.send_to(&answer, from).await;
        }
    }
}

fn take(shared: &Shared, packet: &[u8], from: SocketAddr) -> Vec<Vec<u8>> {
    match packet[0] {
        // The buttons: the latest first, and the ones before it again.
        1 => shared.change(|s| {
            if !is_signed(s, packet, 8, 4, 8..12) {
                s.faults.push("buttons that are not signed".into());
                return;
            }
            let events = s.packets.as_ref().unwrap().cover(&packet[12..]);
            let (id, down) = (events[1], events[2] == 0xFF);
            s.buttons.push((if down && id >= 0xAC { id - 32 } else { id }, down));
        }),
        0 if packet.len() >= HEAD => {
            let (kind, body) = (packet[13], &packet[HEAD..]);
            // It has no key yet as it takes in the first piece of data, which brings that.
            let is_first = kind == chunk::DATA_ACK && body[..4] == 1_u32.to_be_bytes();
            if shared.state.lock().unwrap().packets.is_some() && kind != chunk::INIT && !is_first && !shared.change(|s| is_signed(s, packet, 5, 9, 5..13)) {
                shared.fault(format!("a packet of kind {kind} that is not signed"));
                return Vec::new();
            }
            match kind {
                chunk::INIT => {
                    shared.change(|s| (s.peer, s.packets) = (Some(from), None));
                    let hello = [&TAG.to_be_bytes()[..], &[0, 1, 0x90, 0, 0, 0x64, 0, 0x64], &TAG.to_be_bytes(), &[0xC0; 32]].concat();
                    return vec![control(chunk::INIT_ACK, &hello)];
                }
                chunk::COOKIE if body == [0xC0; 32] && packet[1..5] == TAG.to_be_bytes() => return vec![control(chunk::COOKIE_ACK, &[])],
                chunk::DATA_ACK => {}
                chunk::DATA => return said(shared, body),
                kind => shared.fault(format!("a packet of kind {kind}")),
            }
        }
        kind => shared.fault(format!("a packet {kind}")),
    }
    Vec::new()
}

fn said(shared: &Shared, body: &[u8]) -> Vec<Vec<u8>> {
    let ack = control(chunk::DATA_ACK, &[&body[..4], &[0; 8]].concat());
    let Ok(said) = Takion::decode(&body[9..]) else {
        shared.fault("data that is none");
        return Vec::new();
    };
    let Some(big) = said.big else {
        if !matches!(Said::try_from(said.kind), Ok(Said::StreamInfoAck | Said::Heartbeat | Said::Disconnect)) {
            shared.fault(format!("it said {}", said.kind));
        }
        return vec![ack];
    };
    let Some(messages) = shared.state.lock().unwrap().messages.clone() else { return Vec::new() };
    let spec = BASE64.decode(&big.launch_spec).unwrap_or_default();
    let cover = messages.encrypt_as(0, &vec![0; spec.len()]);
    let spec: Vec<u8> = spec.iter().zip(cover).map(|(s, c)| s ^ c).collect();
    let spec: serde_json::Value = serde_json::from_slice(spec.strip_suffix(&[0]).unwrap_or_default()).unwrap_or_default();
    let handshake: Option<Block> = spec["handshakeKey"].as_str().and_then(|k| BASE64.decode(k).ok()).and_then(|k| k.try_into().ok());
    let theirs = big.public_key.unwrap_or_default();
    let (Some(handshake), Ok(public), true, 12) = (handshake, k256::PublicKey::from_sec1_bytes(&theirs), big.session_key == SESSION, big.client_version) else {
        shared.fault("a handshake that is none");
        return vec![ack];
    };
    if big.signature.as_deref() != Some(&hmac(&handshake, &[&theirs])[..]) {
        shared.fault("a key that is not signed");
    }
    let own = k256::SecretKey::from_bytes(&[7; 32].into()).unwrap();
    let point = own.public_key().to_encoded_point(false);
    let shared_secret = diffie_hellman(own.to_nonzero_scalar(), public.as_affine());
    shared.change(|s| s.packets = Some(Packets::new(&handshake, shared_secret.raw_secret_bytes(), REMOTE)));
    let bang = Bang { encrypted_key_accepted: true, version_accepted: true, public_key: Some(point.as_bytes().to_vec()), signature: Some(hmac(&handshake, &[point.as_bytes()]).to_vec()) };
    let bang = Takion { kind: Said::Bang.into(), bang: Some(bang), ..Takion::default() };
    let info = Takion { kind: Said::StreamInfo.into(), ..Takion::default() };
    // A piece of its picture is among them.
    vec![ack, data(1, &bang), vec![0x12; 900], data(2, &info), data(2, &Takion { kind: Said::Heartbeat.into(), ..Takion::default() })]
}
