//! TLS 1.2 with a pre-shared key (`TLS_PSK_WITH_AES_128_GCM_SHA256`, RFC 5487): how Silo's apps on Apple TV and Android
//! TV are spoken to on the home network. rustls has no such suite, and this is all of it: no certificates, no key
//! exchange, one cipher.
//!
//! The key is the same public string in every copy of Silo's apps. It keeps the traffic from a casual listener and
//! proves nothing about who is at the other end; Silo itself calls it no authentication boundary. So nothing secret is
//! ever sent over it: no login, no token.

use ring::{aead, digest, hmac};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{Error, ErrorKind, Result};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const VERSION: [u8; 2] = [3, 3];
const SUITE: [u8; 2] = [0x00, 0xA8];
/// Says that this client knows secure renegotiation (RFC 5746), without which some servers end the handshake. There is
/// no renegotiation here at all.
const RENEGOTIATION_INFO: [u8; 2] = [0x00, 0xFF];

const CHANGE_CIPHER_SPEC: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const DATA: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
/// Sent by the TV's side alone, which only the tests play.
#[cfg(feature = "testing")]
const NEW_SESSION_TICKET: u8 = 4;
const SERVER_KEY_EXCHANGE: u8 = 12;
const SERVER_HELLO_DONE: u8 = 14;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;

/// The most one record carries, and with what sealing adds.
const MAX_PLAIN: usize = 1 << 14;
const MAX_RECORD: usize = MAX_PLAIN + 2048;
const EXPLICIT_NONCE: usize = 8;
const TAG: usize = 16;
const VERIFY_DATA: usize = 12;

fn bad(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("TLS: {what}"))
}

/// The key a TV's app is spoken to with, and what it is called.
#[derive(Debug, Clone, Copy)]
pub struct Psk {
    pub identity: &'static [u8],
    pub key: &'static [u8],
}

/// One direction's cipher.
struct Cipher {
    key: aead::LessSafeKey,
    salt: [u8; 4],
    sequence: u64,
}

impl Cipher {
    fn new(key: &[u8], salt: &[u8]) -> Self {
        let key = aead::UnboundKey::new(&aead::AES_128_GCM, key).expect("16 bytes");
        Self { key: aead::LessSafeKey::new(key), salt: salt.try_into().expect("4 bytes"), sequence: 0 }
    }

    fn nonce(&self, explicit: &[u8]) -> aead::Nonce {
        let mut nonce = [0; 12];
        nonce[..4].copy_from_slice(&self.salt);
        nonce[4..].copy_from_slice(explicit);
        aead::Nonce::assume_unique_for_key(nonce)
    }

    fn aad(&self, kind: u8, len: usize) -> aead::Aad<[u8; 13]> {
        let mut aad = [0; 13];
        aad[..8].copy_from_slice(&self.sequence.to_be_bytes());
        aad[8] = kind;
        aad[9..11].copy_from_slice(&VERSION);
        aad[11..].copy_from_slice(&(len as u16).to_be_bytes());
        aead::Aad::from(aad)
    }

    /// A whole record of `data`, which fits one.
    fn seal(&mut self, kind: u8, data: &[u8]) -> Vec<u8> {
        let explicit = self.sequence.to_be_bytes();
        let mut sealed = data.to_vec();
        self.key.seal_in_place_append_tag(self.nonce(&explicit), self.aad(kind, data.len()), &mut sealed).expect("a record is small");
        self.sequence += 1;
        record(kind, &[&explicit, sealed.as_slice()].concat())
    }

    fn open(&mut self, kind: u8, mut body: Vec<u8>) -> Result<Vec<u8>> {
        if body.len() < EXPLICIT_NONCE + TAG {
            return Err(bad("a record too short"));
        }
        let mut sealed = body.split_off(EXPLICIT_NONCE);
        let aad = self.aad(kind, sealed.len() - TAG);
        let len = self.key.open_in_place(self.nonce(&body), aad, &mut sealed).map_err(|_| bad("a record that does not open"))?.len();
        self.sequence += 1;
        sealed.truncate(len);
        Ok(sealed)
    }
}

fn record(kind: u8, body: &[u8]) -> Vec<u8> {
    [&[kind], &VERSION[..], &(body.len() as u16).to_be_bytes(), body].concat()
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    [&[kind], &(body.len() as u32).to_be_bytes()[1..], body].concat()
}

/// The pseudo-random function of TLS 1.2 (RFC 5246, section 5).
fn prf(secret: &[u8], label: &str, seed: &[u8], len: usize) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let seed = [label.as_bytes(), seed].concat();
    let mut a = hmac::sign(&key, &seed);
    let mut out = Vec::with_capacity(len + 32);
    while out.len() < len {
        out.extend_from_slice(hmac::sign(&key, &[a.as_ref(), &seed].concat()).as_ref());
        a = hmac::sign(&key, a.as_ref());
    }
    out.truncate(len);
    out
}

/// What both ends work out from the key and the two random numbers.
struct Secrets {
    master: Vec<u8>,
    client: Cipher,
    server: Cipher,
}

impl Secrets {
    fn new(psk: &[u8], client_random: &[u8], server_random: &[u8]) -> Self {
        // RFC 4279, section 2: as many zeros as the key is long stand where a key exchange's secret would.
        let len = (psk.len() as u16).to_be_bytes();
        let premaster = [&len[..], &vec![0; psk.len()], &len[..], psk].concat();
        let master = prf(&premaster, "master secret", &[client_random, server_random].concat(), 48);
        let block = prf(&master, "key expansion", &[server_random, client_random].concat(), 40);
        Self { client: Cipher::new(&block[..16], &block[32..36]), server: Cipher::new(&block[16..32], &block[36..]), master }
    }

    /// The message that ends `by`'s half of the handshake.
    fn finished(&self, by: End, transcript: &digest::Context) -> Vec<u8> {
        let label = if by == End::Client { "client finished" } else { "server finished" };
        message(FINISHED, &prf(&self.master, label, transcript.clone().finish().as_ref(), VERIFY_DATA))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Client,
    Server,
}

/// Records in, and the handshake messages in them: one record may hold several, and one message may span records.
struct Records<R> {
    io: R,
    pending: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Records<R> {
    /// The next record; `None` when the other end closed between two.
    async fn next(&mut self) -> Result<Option<(u8, Vec<u8>)>> {
        let mut head = [0; 5];
        match self.io.read(&mut head[..1]).await? {
            0 => return Ok(None),
            _ => self.io.read_exact(&mut head[1..]).await?,
        };
        let len = usize::from(u16::from_be_bytes([head[3], head[4]]));
        if head[1] != VERSION[0] || len > MAX_RECORD {
            return Err(bad("not a TLS record"));
        }
        let mut body = vec![0; len];
        self.io.read_exact(&mut body).await?;
        Ok(Some((head[0], body)))
    }

    /// The next handshake message, its head included, added to the transcript.
    async fn message(&mut self, transcript: &mut digest::Context) -> Result<Vec<u8>> {
        loop {
            if let [_, a, b, c, ..] = self.pending[..] {
                let len = 4 + u32::from_be_bytes([0, a, b, c]) as usize;
                if len > MAX_RECORD {
                    return Err(bad("a handshake message too long"));
                }
                if self.pending.len() >= len {
                    let rest = self.pending.split_off(len);
                    let message = std::mem::replace(&mut self.pending, rest);
                    transcript.update(&message);
                    return Ok(message);
                }
            }
            match self.next().await? {
                Some((HANDSHAKE, body)) => self.pending.extend(body),
                Some((ALERT, body)) => return Err(bad(&format!("the other end refused the handshake (alert {})", body.get(1).unwrap_or(&0)))),
                Some((kind, _)) => return Err(bad(&format!("a record of type {kind} in the handshake"))),
                None => return Err(ErrorKind::UnexpectedEof.into()),
            }
        }
    }

    /// The other end's half of the finish: its change of cipher, then its first sealed message, which proves that it
    /// holds the key and saw the same handshake.
    async fn finished(&mut self, secrets: &mut Secrets, by: End, transcript: &mut digest::Context) -> Result<()> {
        loop {
            match self.next().await? {
                Some((CHANGE_CIPHER_SPEC, _)) if self.pending.is_empty() => break,
                // A ticket to resume the session with, though none was asked for: it only counts in the transcript.
                Some((HANDSHAKE, body)) if by == End::Server => transcript.update(&body),
                Some((ALERT, body)) => return Err(bad(&format!("the other end refused the key (alert {})", body.get(1).unwrap_or(&0)))),
                Some(_) => return Err(bad("no change of cipher")),
                None => return Err(ErrorKind::UnexpectedEof.into()),
            }
        }
        let Some((HANDSHAKE, body)) = self.next().await? else { return Err(bad("no end to the handshake")) };
        let expected = secrets.finished(by, transcript);
        let cipher = if by == End::Server { &mut secrets.server } else { &mut secrets.client };
        if cipher.open(HANDSHAKE, body)? != expected {
            return Err(bad("the other end saw another handshake"));
        }
        transcript.update(&expected);
        Ok(())
    }
}

pub struct Reader<R> {
    records: Records<R>,
    cipher: Cipher,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    /// The next data; `None` once the other end has closed.
    pub async fn read(&mut self) -> Result<Option<Vec<u8>>> {
        while let Some((kind, body)) = self.records.next().await? {
            let data = self.cipher.open(kind, body)?;
            match kind {
                DATA if data.is_empty() => {}
                DATA => return Ok(Some(data)),
                // A warning (level 1) other than "closing" (0) changes nothing.
                ALERT if data.first() == Some(&1) && data.get(1) != Some(&0) => {}
                ALERT => return Ok(None),
                // A late ticket or an offer to renegotiate: neither is taken up.
                HANDSHAKE => {}
                _ => return Err(bad("an unknown record")),
            }
        }
        Ok(None)
    }
}

pub struct Writer<W> {
    io: W,
    cipher: Cipher,
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    pub async fn write(&mut self, data: &[u8]) -> Result<()> {
        for part in data.chunks(MAX_PLAIN) {
            let sealed = self.cipher.seal(DATA, part);
            self.io.write_all(&sealed).await?;
        }
        self.io.flush().await
    }
}

fn random() -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| bad("no random numbers"))?;
    Ok(bytes)
}

/// The handshake as the one who calls.
pub async fn connect<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(read: R, mut write: W, psk: Psk) -> Result<(Reader<R>, Writer<W>)> {
    let mut records = Records { io: read, pending: Vec::new() };
    let mut transcript = digest::Context::new(&digest::SHA256);
    let ours = random()?;
    // No session to resume, the one suite, no compression, no extensions.
    let hello = message(CLIENT_HELLO, &[&VERSION[..], &ours, &[0], &[0, 4], &SUITE, &RENEGOTIATION_INFO, &[1, 0]].concat());
    transcript.update(&hello);
    write.write_all(&record(HANDSHAKE, &hello)).await?;
    write.flush().await?;

    let mut theirs = None;
    loop {
        let m = records.message(&mut transcript).await?;
        match m[0] {
            SERVER_HELLO => theirs = Some(server_random(&m[4..])?),
            // Only a hint at which key is meant; there is one.
            SERVER_KEY_EXCHANGE => {}
            SERVER_HELLO_DONE => break,
            kind => return Err(bad(&format!("message {kind} out of place"))),
        }
    }
    let theirs = theirs.ok_or_else(|| bad("no hello"))?;
    let mut secrets = Secrets::new(psk.key, &ours, &theirs);

    let identity = message(CLIENT_KEY_EXCHANGE, &[&(psk.identity.len() as u16).to_be_bytes()[..], psk.identity].concat());
    transcript.update(&identity);
    let finished = secrets.finished(End::Client, &transcript);
    transcript.update(&finished);
    let sealed = secrets.client.seal(HANDSHAKE, &finished);
    write.write_all(&[record(HANDSHAKE, &identity), record(CHANGE_CIPHER_SPEC, &[1]), sealed].concat()).await?;
    write.flush().await?;

    records.finished(&mut secrets, End::Server, &mut transcript).await?;
    Ok((Reader { records, cipher: secrets.server }, Writer { io: write, cipher: secrets.client }))
}

/// The random number of a server's hello, which must have taken what was offered.
fn server_random(hello: &[u8]) -> Result<[u8; 32]> {
    let after_session = 35 + usize::from(*hello.get(34).ok_or_else(|| bad("a hello too short"))?);
    if hello[..2] != VERSION || hello.get(after_session..after_session + 3) != Some(&[SUITE[0], SUITE[1], 0]) {
        return Err(bad("the other end picked something that was not offered"));
    }
    Ok(hello[2..34].try_into().expect("32 bytes"))
}

/// The handshake as the one who is called: a TV's side, for tests.
#[cfg(feature = "testing")]
pub async fn accept<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(read: R, mut write: W, psk: Psk) -> Result<(Reader<R>, Writer<W>)> {
    let mut records = Records { io: read, pending: Vec::new() };
    let mut transcript = digest::Context::new(&digest::SHA256);
    let hello = records.message(&mut transcript).await?;
    if hello[0] != CLIENT_HELLO || !hello[39..].chunks(2).any(|c| c == SUITE) {
        return Err(bad("a hello without the suite"));
    }
    let (theirs, ours) = (hello[6..38].to_vec(), random()?);
    let answer = message(SERVER_HELLO, &[&VERSION[..], &ours, &[0], &SUITE, &[0]].concat());
    let hint = message(SERVER_KEY_EXCHANGE, &[0, 0]);
    let done = message(SERVER_HELLO_DONE, &[]);
    // As servers do: several messages in one record, and one message over two.
    let all = [answer, hint, done].concat();
    transcript.update(&all);
    write.write_all(&[record(HANDSHAKE, &all[..50]), record(HANDSHAKE, &all[50..])].concat()).await?;
    write.flush().await?;

    let identity = records.message(&mut transcript).await?;
    if identity[0] != CLIENT_KEY_EXCHANGE || identity[6..] != *psk.identity {
        return Err(bad("another key is meant"));
    }
    let mut secrets = Secrets::new(psk.key, &theirs, &ours);
    records.finished(&mut secrets, End::Client, &mut transcript).await?;
    let ticket = message(NEW_SESSION_TICKET, &[0, 0, 0, 60, 0, 3, 1, 2, 3]);
    transcript.update(&ticket);
    let finished = secrets.finished(End::Server, &transcript);
    let sealed = secrets.server.seal(HANDSHAKE, &finished);
    write.write_all(&[record(HANDSHAKE, &ticket), record(CHANGE_CIPHER_SPEC, &[1]), sealed].concat()).await?;
    write.flush().await?;
    Ok((Reader { records, cipher: secrets.client }, Writer { io: write, cipher: secrets.server }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Psk = Psk { identity: b"silo-cast", key: b"silo-cast-v1" };

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// The test vector for TLS 1.2's PRF with SHA-256 that the IETF's TLS group published, all 100 bytes of it.
    #[test]
    fn the_prf_is_the_standard_one() {
        let out = prf(&hex("9bbe436ba940f017b17652849a71db35"), "test label", &hex("a0ba9f936cda311827a6f796ffd5198c"), 100);
        let expected = concat!(
            "e3f229ba727be17b8d122620557cd453c2aab21d07c3d495329b52d4e61edb5a",
            "6b301791e90d35c9c9a46b4e14baf9af0fa022f7077def17abfd3797c0564bab",
            "4fbc91666e9def9b97fce34f796789baa48082d122ee42c5a72e5a5110fff701",
            "87347b66"
        );
        assert_eq!(out, hex(expected));
    }

    type Ends = (Reader<tokio::io::ReadHalf<tokio::io::DuplexStream>>, Writer<tokio::io::WriteHalf<tokio::io::DuplexStream>>);

    /// This client and a TV that holds `theirs`. After a refusal neither waits for the other for ever.
    async fn pair(theirs: Psk) -> (Result<Ends>, Result<Ends>) {
        async fn soon(end: impl std::future::Future<Output = Result<Ends>>) -> Result<Ends> {
            tokio::time::timeout(std::time::Duration::from_secs(1), end).await.unwrap_or_else(|_| Err(bad("no answer")))
        }
        let (a, b) = tokio::io::duplex(1 << 16);
        let ((ar, aw), (br, bw)) = (tokio::io::split(a), tokio::io::split(b));
        tokio::join!(soon(connect(ar, aw, KEY)), soon(accept(br, bw, theirs)))
    }

    #[tokio::test]
    async fn both_ends_agree_and_talk_both_ways() {
        let (us, them) = pair(KEY).await;
        let ((mut from_tv, mut to_tv), (mut from_us, mut to_us)) = (us.unwrap(), them.unwrap());
        to_tv.write(b"hello").await.unwrap();
        assert_eq!(from_us.read().await.unwrap().unwrap(), b"hello");
        let long: Vec<u8> = (0..40_000u32).map(|i| i as u8).collect();
        let send = tokio::spawn({
            let long = long.clone();
            async move { to_us.write(&long).await.map(|()| to_us) }
        });
        let mut got = Vec::new();
        while got.len() < long.len() {
            got.extend(from_tv.read().await.unwrap().unwrap());
        }
        assert_eq!(got, long, "over several records");
        drop((send.await.unwrap().unwrap(), from_us));
        assert_eq!(from_tv.read().await.unwrap(), None, "closed");
    }

    #[tokio::test]
    async fn another_key_ends_the_handshake() {
        let (us, them) = pair(Psk { identity: KEY.identity, key: b"another" }).await;
        assert!(us.is_err() && them.is_err());
        let (us, them) = pair(Psk { identity: b"someone", key: KEY.key }).await;
        assert!(us.is_err() && them.is_err());
    }

    #[test]
    fn a_changed_record_does_not_open() {
        let secrets = || Secrets::new(KEY.key, &[1; 32], &[2; 32]);
        let sealed = secrets().client.seal(DATA, b"pause")[5..].to_vec();
        assert_eq!(secrets().client.open(DATA, sealed.clone()).unwrap(), b"pause");
        for at in [0, 9, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(secrets().client.open(DATA, changed).is_err(), "byte {at}");
        }
        assert!(secrets().client.open(ALERT, sealed.clone()).is_err(), "as another kind of record");
        assert!(secrets().client.open(DATA, sealed[..20].to_vec()).is_err());
        let mut later = secrets();
        later.client.sequence = 1;
        assert!(later.client.open(DATA, sealed).is_err(), "played again");
    }

    #[test]
    fn a_server_may_only_take_what_was_offered() {
        let hello = |suite: [u8; 2], compression| [&VERSION[..], &[7; 32], &[2, 0, 0], &suite, &[compression]].concat();
        assert_eq!(server_random(&hello(SUITE, 0)).unwrap(), [7; 32]);
        assert!(server_random(&hello([0, 0x8C], 0)).is_err() && server_random(&hello(SUITE, 1)).is_err() && server_random(&[3, 3]).is_err());
    }
}
