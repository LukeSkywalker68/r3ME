//! A session of Remote Play, as far as a remote needs one: the buttons of a controller, and rest mode. What the PS5 sends of its
//! picture and sound meanwhile, in the lowest quality there is, is passed over.
//!
//! It is opened over TCP (`/sess/init`, `/sess/ctrl`), which stays open and gives the session its id. With that the two ends shake
//! hands over UDP, in packets much like those of SCTP, and agree on a key. The buttons go there.

use crate::crypt::{hmac, random, Block, Messages, Packets, REMOTE};
use crate::message::{Bang, Big, Disconnect, Said, Takion};
use crate::{http, keys, Credentials, Endpoint, Error, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use k256::ecdh::diffie_hellman;
use k256::elliptic_curve::sec1::ToEncodedPoint;
use prost::Message as _;
use r3cui_sdk::run::is_over;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{timeout, timeout_at, Instant};

/// All of the way to a session.
const OPENS_WITHIN: Duration = Duration::from_secs(20);
/// One packet of the handshake may be lost.
const AGAIN: Duration = Duration::from_secs(1);
/// How long it may take to go to rest mode.
const RESTS_WITHIN: Duration = Duration::from_secs(8);

/// It sends its picture all the while. Without a word for so long it is gone, or nobody is connected any more.
const SILENCE: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(5) };

const AGENT: &str = "remoteplay Windows";
const LARGEST: usize = 64 << 10;

/// What is said over TCP, by its number.
mod message {
    pub const PASSCODE: u8 = 0x04;
    pub const SESSION_ID: u8 = 0x33;
    pub const REST: u16 = 0x50;
    pub const ALIVE: u8 = 0xFE;
    pub const STILL_ALIVE: u16 = 0x1FE;
}

/// The parts of a control packet.
pub(crate) mod chunk {
    pub const DATA: u8 = 0x00;
    pub const INIT: u8 = 0x01;
    pub const INIT_ACK: u8 = 0x02;
    pub const DATA_ACK: u8 = 0x03;
    pub const COOKIE: u8 = 0x0A;
    pub const COOKIE_ACK: u8 = 0x0B;
}
/// How much the remote has room for, as it says.
const ROOM: u32 = 0x0001_9000;
pub(crate) const HEAD: usize = 17;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Up = 0x80,
    Down,
    Left,
    Right,
    L1,
    R1,
    L2,
    R2,
    Cross,
    Circle,
    Square,
    Triangle,
    Options,
    Create,
    Ps,
    L3,
    R3,
    Touchpad,
}

impl Button {
    /// As it is told. From `Options` on a button that goes down has another number.
    fn event(self, down: bool) -> [u8; 3] {
        let id = self as u8;
        [0x80, if down && id >= Self::Options as u8 { id + 32 } else { id }, if down { 0xFF } else { 0 }]
    }
}

enum Order {
    Press(Button, Duration),
    Rest(oneshot::Sender<bool>),
}

/// One that is open. It ends as this is dropped.
pub struct Session {
    orders: mpsc::UnboundedSender<Order>,
    heard: Heard,
}

/// When the PS5 was heard last, by the clock on the wall: that of `Instant` stands still while the remote sleeps.
type Heard = Arc<Mutex<SystemTime>>;

impl Session {
    pub async fn open(at: &Endpoint, credentials: &Credentials) -> Result<Self> {
        let link = timeout(OPENS_WITHIN, Link::open(at, credentials)).await??;
        let heard = link.heard.clone();
        let (orders, inbox) = mpsc::unbounded_channel();
        tokio::spawn(link.run(inbox));
        Ok(Self { orders, heard })
    }

    /// Whether it still is.
    pub fn is_open(&self) -> bool {
        !self.orders.is_closed() && !is_silent(&self.heard)
    }

    /// The button is down for that long. `false` when the session is over.
    pub fn hold(&self, button: Button, time: Duration) -> bool {
        self.orders.send(Order::Press(button, time)).is_ok()
    }

    /// Sends the PS5 to rest mode. Whether it went.
    pub async fn rest(&self) -> bool {
        let (told, went) = oneshot::channel();
        self.orders.send(Order::Rest(told)).is_ok() && went.await.unwrap_or(false)
    }
}

fn is_silent(heard: &Heard) -> bool {
    is_over(*heard.lock().unwrap(), SILENCE)
}

/// What came in.
enum News {
    Message(u8, Vec<u8>),
    Chunk(u8, Vec<u8>),
}

struct Link {
    tcp: TcpStream,
    /// What of it is no whole message yet.
    half: Vec<u8>,
    messages: Messages,
    udp: UdpSocket,
    heard: Heard,
    out: Out,
}

/// Makes the packets that go out.
struct Out {
    /// The PS5's name for this connection.
    tag: u32,
    /// Of the last piece of data.
    number: u32,
    /// Once both have a key.
    packets: Option<Packets>,
    /// The last ones, the latest first: each packet has them again, as one may be lost.
    events: VecDeque<[u8; 3]>,
    told: u16,
}

impl Out {
    fn new() -> Self {
        Self { tag: 0, number: 1, packets: None, events: VecDeque::new(), told: 0 }
    }

    /// A control packet, signed once there is a key. Both ends count how many bytes went, which is not always as many as it has.
    fn control(&mut self, kind: u8, flag: u8, body: &[u8], counts: Option<u64>) -> Vec<u8> {
        let mut packet = vec![0];
        packet.extend(self.tag.to_be_bytes());
        packet.extend([0; 8]);
        packet.extend([kind, flag]);
        packet.extend((body.len() as u16 + 4).to_be_bytes());
        packet.extend(body);
        if let Some(packets) = &mut self.packets {
            let signature = packets.sign(&packet);
            packet[5..9].copy_from_slice(&signature);
            packet[9..13].copy_from_slice(&(packets.at as u32).to_be_bytes());
            packets.at += counts.unwrap_or(body.len() as u64);
        }
        packet
    }

    fn data(&mut self, channel: u16, said: &Takion, counts_itself: bool) -> Vec<u8> {
        if self.packets.is_some() {
            self.number += 1;
        }
        let said = said.encode_to_vec();
        let counts = counts_itself.then_some(said.len() as u64);
        let mut body = self.number.to_be_bytes().to_vec();
        body.extend(channel.to_be_bytes());
        body.extend([0; 3]);
        body.extend(said);
        self.control(chunk::DATA, 1, &body, counts)
    }

    /// Nothing before there is a key.
    fn button(&mut self, button: Button, down: bool) -> Option<Vec<u8>> {
        self.events.push_front(button.event(down));
        self.events.truncate(5);
        let packets = self.packets.as_mut()?;
        let events: Vec<u8> = self.events.iter().flatten().copied().collect();
        let mut packet = vec![1];
        packet.extend(self.told.to_be_bytes());
        packet.push(0);
        packet.extend((packets.at as u32).to_be_bytes());
        packet.extend([0; 4]);
        packet.extend(packets.cover(&events));
        let signature = packets.sign(&packet);
        packet[8..12].copy_from_slice(&signature);
        packets.at += events.len() as u64;
        self.told = self.told.wrapping_add(1);
        Some(packet)
    }
}

pub(crate) fn nonce_of(theirs: &Block) -> Block {
    let row = usize::from(theirs[0] >> 3) * 16;
    std::array::from_fn(|i| theirs[i].wrapping_sub(45).wrapping_sub(i as u8) ^ keys::SESSION_NONCE[row + i])
}

pub(crate) fn key_of(theirs: &Block, credentials: &Credentials) -> Block {
    let row = usize::from(theirs[7] >> 3) * 16;
    std::array::from_fn(|i| credentials.key[i].wrapping_add(24).wrapping_add(i as u8) ^ theirs[i] ^ keys::SESSION_KEY[row + i])
}

/// How the PS5 is to send its picture: as little of it as may be.
fn launch(handshake: &Block) -> Vec<u8> {
    let handshake = BASE64.encode(handshake);
    let mut text = String::from(r#"{"sessionId":"sessionId4321","streamResolutions":[{"resolution":{"width":640,"height":360},"maxFps":30,"score":10}],"network":{"bwKbpsSent":2000,"bwLoss":0.001000,"mtu":1454,"rtt":1,"ports":[53,2053]},"slotId":1,"appSpecification":{"minFps":30,"minBandwidth":0,"extTitleId":"ps3","version":1,"timeLimit":1,"startTimeout":100,"afkTimeout":100,"afkTimeoutDisconnect":100},"konan":{"ps3AccessToken":"accessToken","ps3RefreshToken":"refreshToken"},"requestGameSpecification":{"model":"bravia_tv","platform":"android","audioChannels":"5.1","language":"sp","acceptButton":"X","connectedControllers":["xinput","ds3","ds4"],"yuvCoefficient":"bt601","videoEncoderProfile":"hw4.1","audioEncoderProfile":"audio1","adaptiveStreamMode":"resize"},"userProfile":{"onlineId":"psnId","npId":"npId","region":"US","languagesUsed":["en","jp"]},"videoCodec":"avc","dynamicRange":"SDR","handshakeKey":""#);
    text.push_str(&handshake);
    text.push_str("\"}\0");
    text.into_bytes()
}

/// This connection's name, the room there is, how many streams, and the number of the first piece of data.
fn init() -> Vec<u8> {
    let mut init = [1, ROOM].map(u32::to_be_bytes).concat();
    init.extend([0, 0x64, 0, 0x64, 0, 0, 0, 1]);
    init
}

impl Link {
    async fn open(at: &Endpoint, credentials: &Credentials) -> Result<Self> {
        let place = (at.host.as_str(), at.ports.control);
        let host = format!("{}:{}", at.host, at.ports.control);
        let mut first = TcpStream::connect(place).await?;
        let question = format!("GET /sie/ps5/rp/sess/init HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {AGENT}\r\nConnection: close\r\nContent-Length: 0\r\nRP-Registkey: {}\r\nRp-Version: 1.0\r\n\r\n", credentials.registered);
        let answer = http::ask(&mut first, question.as_bytes()).await?;
        if answer.status != 200 {
            return Err(answer.refusal());
        }
        let theirs: Block = answer.field("RP-Nonce").and_then(|n| BASE64.decode(n).ok()).and_then(|n| n.try_into().ok()).ok_or(Error::Unexpected("no nonce"))?;
        drop(first);

        let mut messages = Messages::new(key_of(&theirs, credentials), nonce_of(&theirs));
        let mut registered = credentials.registration();
        registered.resize(registered.len() + 8, 0);
        let mut said = |what: &[u8]| BASE64.encode(messages.encrypt(what));
        let device = [&[0x00, 0x18, 0x00, 0x00, 0x00, 0x07, 0x00, 0x40, 0x00, 0x80][..], &random::<16>(), &[0; 6]].concat();
        let [auth, device, system, rate, kind] = [&registered[..], &device, b"Win10.0.0\0", &[0; 4], &[1, 0, 0, 0]].map(&mut said);
        let question = format!("GET /sie/ps5/rp/sess/ctrl HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {AGENT}\r\nConnection: keep-alive\r\nContent-Length: 0\r\nRP-Auth: {auth}\r\nRP-Version: 1.0\r\nRP-Did: {device}\r\nRP-ControllerType: 3\r\nRP-ClientType: 11\r\nRP-OSType: {system}\r\nRP-ConPath: 1\r\nRP-StartBitrate: {rate}\r\nRP-StreamingType: {kind}\r\n\r\n");
        let mut tcp = TcpStream::connect(place).await?;
        tcp.set_nodelay(true)?;
        let answer = http::ask(&mut tcp, question.as_bytes()).await?;
        if answer.status != 200 {
            return Err(answer.refusal());
        }
        // Only to count it.
        let model = answer.field("RP-Server-Type").and_then(|t| BASE64.decode(t).ok()).ok_or(Error::Unexpected("it does not say what it is"))?;
        messages.decrypt(&model);

        let udp = UdpSocket::bind("0.0.0.0:0").await?;
        udp.connect((at.host.as_str(), at.ports.stream)).await?;
        let mut link = Self { tcp, half: answer.rest, messages, udp, heard: Arc::new(Mutex::new(SystemTime::now())), out: Out::new() };
        let id = loop {
            match link.hear().await? {
                News::Message(message::SESSION_ID, body) => break id_in(body.get(2..).unwrap_or_default()),
                News::Message(message::PASSCODE, _) => return Err(Error::Passcode),
                heard => drop(link.answer(heard).await?),
            }
        };
        link.shake_hands(id).await?;
        Ok(link)
    }

    // shortcut: a client that shows the picture measures the network first, at the port after this one. The values here are those it
    // takes where that fails, until a console is found that does not go on without.
    async fn shake_hands(&mut self, session_key: String) -> Result<()> {
        let init = self.out.control(chunk::INIT, 0, &init(), None);
        let hello = self.exchange(&init, chunk::INIT_ACK).await?;
        let (tag, cookie) = hello.split_at_checked(16).ok_or(Error::Unexpected("a short hello"))?;
        self.out.tag = u32::from_be_bytes(tag[..4].try_into().expect("four of them"));
        let cookie = self.out.control(chunk::COOKIE, 0, cookie, None);
        self.exchange(&cookie, chunk::COOKIE_ACK).await?;

        let (handshake, secret) = (random::<16>(), secret_key());
        let public = secret.public_key().to_encoded_point(false);
        let spec = launch(&handshake);
        let cover = self.messages.encrypt_as(0, &vec![0; spec.len()]);
        let launch_spec = BASE64.encode(spec.iter().zip(cover).map(|(s, c)| s ^ c).collect::<Vec<_>>());
        let big = Big { client_version: 12, session_key, launch_spec, encrypted_key: vec![0; 4], public_key: Some(public.as_bytes().to_vec()), signature: Some(hmac(&handshake, &[public.as_bytes()]).to_vec()) };
        let big = self.out.data(1, &Takion { kind: Said::Big.into(), big: Some(big), ..Takion::default() }, false);
        let mut next = Instant::now();
        let bang = loop {
            if Instant::now() >= next {
                self.udp.send(&big).await?;
                next = Instant::now() + AGAIN;
            }
            let Ok(heard) = timeout_at(next, self.hear()).await else { continue };
            if let Some(Takion { bang: Some(bang), .. }) = self.answer(heard?).await? {
                break bang;
            }
        };
        let Bang { encrypted_key_accepted: true, version_accepted: true, public_key: Some(theirs), signature: Some(signature) } = bang else { return Err(Error::Refused("its Remote Play wants another version".into())) };
        if hmac(&handshake, &[&theirs])[..] != signature[..] {
            return Err(Error::Unexpected("a key that is not its own"));
        }
        let theirs = k256::PublicKey::from_sec1_bytes(&theirs).map_err(|_| Error::Unexpected("no key"))?;
        let shared = diffie_hellman(secret.to_nonzero_scalar(), theirs.as_affine());
        self.out.packets = Some(Packets::new(&handshake, shared.raw_secret_bytes(), REMOTE));
        Ok(())
    }

    /// Sends this until it is answered by a chunk of that kind.
    async fn exchange(&mut self, packet: &[u8], answer: u8) -> Result<Vec<u8>> {
        loop {
            self.udp.send(packet).await?;
            let until = Instant::now() + AGAIN;
            while let Ok(heard) = timeout_at(until, self.hear()).await {
                match heard? {
                    News::Chunk(kind, body) if kind == answer => return Ok(body),
                    heard => drop(self.answer(heard).await?),
                }
            }
        }
    }

    /// The next thing the PS5 says, over either. It can be given up at any time.
    async fn hear(&mut self) -> Result<News> {
        let mut packet = [0; 2048];
        loop {
            if let Some(length) = self.half.first_chunk::<4>().map(|l| u32::from_be_bytes(*l) as usize) {
                if length > LARGEST {
                    return Err(Error::Unexpected("a message far too long"));
                }
                if self.half.len() >= 8 + length {
                    let message: Vec<u8> = self.half.drain(..8 + length).collect();
                    let body = if length == 0 { Vec::new() } else { self.messages.decrypt(&message[8..]) };
                    return Ok(News::Message(message[5], body));
                }
            }
            tokio::select! {
                n = self.tcp.read_buf(&mut self.half) => if n? == 0 { return Err(Error::Io("it hung up".into())) } else { self.is_heard() },
                n = self.udp.recv(&mut packet) => {
                    // Nobody may listen there for a moment yet.
                    let Ok(n) = n else { tokio::time::sleep(Duration::from_millis(50)).await; continue };
                    self.is_heard();
                    if n >= HEAD && packet[0] == 0 {
                        return Ok(News::Chunk(packet[13], packet[HEAD..n].to_vec()));
                    }
                }
            }
        }
    }

    fn is_heard(&self) {
        *self.heard.lock().unwrap() = SystemTime::now();
    }

    /// Says back what is to be said, and gives what is for somebody else to take in.
    async fn answer(&mut self, heard: News) -> Result<Option<Takion>> {
        match heard {
            News::Message(message::ALIVE, _) => self.say(message::STILL_ALIVE).await?,
            News::Chunk(chunk::DATA, body) => {
                let (head, data) = body.split_at_checked(9).ok_or(Error::Unexpected("a short piece of data"))?;
                let mut ack = head[..4].to_vec();
                ack.extend(ROOM.to_be_bytes());
                ack.extend([0; 4]);
                let ack = self.out.control(chunk::DATA_ACK, 0, &ack, Some(HEAD as u64 + 12));
                self.udp.send(&ack).await?;
                // One that is not known is not meant for a remote.
                let Ok(said) = Takion::decode(data) else { return Ok(None) };
                let back = match Said::try_from(said.kind) {
                    Ok(Said::StreamInfo) => Some((9, Said::StreamInfoAck)),
                    Ok(Said::Heartbeat) => Some((1, Said::Heartbeat)),
                    Ok(Said::Disconnect) => return Err(Error::Refused(said.disconnect.map_or_else(|| "it ended the session".into(), |d| d.reason))),
                    _ => return Ok(Some(said)),
                };
                if let Some((channel, kind)) = back {
                    let packet = self.out.data(channel, &Takion { kind: kind.into(), ..Takion::default() }, true);
                    self.udp.send(&packet).await?;
                }
            }
            _ => {}
        }
        Ok(None)
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<()> {
        if let Some(packet) = self.out.button(button, down) {
            self.udp.send(&packet).await?;
        }
        Ok(())
    }

    async fn say(&mut self, what: u16) -> Result<()> {
        let [a, b] = what.to_be_bytes();
        Ok(self.tcp.write_all(&[0, 0, 0, 0, a, b, 0, 0]).await?)
    }

    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Order>) {
        let why = self.serve(&mut orders).await;
        // The PS5 is free for others at once.
        let bye = self.out.data(1, &Takion { kind: Said::Disconnect.into(), disconnect: Some(Disconnect { reason: "Client Disconnecting".into() }), ..Takion::default() }, false);
        let _ = self.udp.send(&bye).await;
        match why {
            Ok(()) => tracing::debug!("ps5: the session is over"),
            Err(e) => tracing::info!("ps5: the session ended: {e}"),
        }
    }

    async fn serve(&mut self, orders: &mut mpsc::UnboundedReceiver<Order>) -> Result<()> {
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    None => return Ok(()),
                    Some(Order::Press(button, time)) => {
                        self.button(button, true).await?;
                        // It goes on listening meanwhile.
                        let until = Instant::now() + time;
                        let went = loop {
                            match timeout_at(until, self.hear()).await {
                                Err(_) => break Ok(()),
                                Ok(Ok(heard)) => if let Err(e) = self.answer(heard).await { break Err(e) },
                                Ok(Err(e)) => break Err(e),
                            }
                        };
                        self.button(button, false).await?;
                        went?;
                    }
                    Some(Order::Rest(told)) => {
                        self.say(message::REST).await?;
                        let went = timeout(RESTS_WITHIN, async {
                            loop {
                                let heard = self.hear().await;
                                match heard {
                                    Ok(heard) => if self.answer(heard).await.is_err() { return },
                                    Err(_) => return,
                                }
                            }
                        });
                        let _ = told.send(went.await.is_ok());
                        return Ok(());
                    }
                },
                heard = self.hear() => drop(self.answer(heard?).await?),
                // That goes on for as long as only its picture comes.
                () = tokio::time::sleep(SILENCE) => if is_silent(&self.heard) { return Err(Error::NoAnswer) },
            }
        }
    }
}

fn secret_key() -> k256::SecretKey {
    loop {
        // All but a very few numbers are one.
        if let Ok(key) = k256::SecretKey::from_bytes(&random::<32>().into()) {
            return key;
        }
    }
}

/// It is text, but for a few bytes at times, which stand for letters.
fn id_in(body: &[u8]) -> String {
    String::from_utf8(body.to_vec()).unwrap_or_else(|_| body.iter().map(|b| char::from(*b)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_is_told_by_its_number() {
        assert_eq!((Button::Cross.event(true), Button::Cross.event(false)), ([0x80, 0x88, 0xFF], [0x80, 0x88, 0]));
        assert_eq!((Button::Ps.event(true), Button::Ps.event(false), Button::Touchpad.event(true)), ([0x80, 0xAE, 0xFF], [0x80, 0x8E, 0], [0x80, 0xB1, 0xFF]));
    }

    /// The values are those of pyremoteplay's own tests (tests/test_stream_packets.py).
    #[test]
    fn packets_are_made_as_the_reference_makes_them() {
        use crate::crypt::tests::hex;
        let mut out = Out::new();
        assert_eq!(out.control(chunk::INIT, 0, &init(), None), hex::<Vec<u8>>("00 00000000 00000000 00000000 01 00 0014 00000001 00019000 0064 0064 00000001"));
        out.tag = 365892943;
        let cookie: Vec<u8> = hex("ea54000000000001 15cf154f00019000 15cf154f00000000 0000000026a31205");
        assert_eq!(out.control(chunk::COOKIE, 0, &cookie, None), [hex::<Vec<u8>>("00 15cf154f 00000000 00000000 0a 00 0024"), cookie].concat());
        assert!(out.button(Button::Up, true).is_none(), "nobody could read it");
        out.packets = Some(Packets::new(&[1; 16], &[2; 32], REMOTE));
        let (one, two) = (out.button(Button::Up, false).unwrap(), out.button(Button::Cross, true).unwrap());
        assert_eq!((one.len(), two.len(), &one[..8], &two[..8]), (12 + 6, 12 + 9, &[1, 0, 0, 0, 0, 0, 0, 0][..], &[1, 0, 1, 0, 0, 0, 0, 6][..]));
    }

    #[test]
    fn the_launch_is_what_the_reference_asks_for() {
        let text = launch(&[0; 16]);
        assert_eq!(text.last(), Some(&0));
        let spec: serde_json::Value = serde_json::from_slice(&text[..text.len() - 1]).unwrap();
        assert_eq!((spec["handshakeKey"].as_str(), spec["network"]["bwKbpsSent"].as_u64()), (Some("AAAAAAAAAAAAAAAAAAAAAA=="), Some(2000)));
    }

    #[test]
    fn an_id_with_odd_bytes_is_text_all_the_same() {
        assert_eq!((id_in(b"abc").as_str(), id_in(&[b'a', 0xE9]).as_str()), ("abc", "a\u{E9}"));
    }
}
