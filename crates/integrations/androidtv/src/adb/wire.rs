//! ADB as a client speaks it to a box (AOSP's `adb/protocol.txt`): messages of six little-endian words and a payload,
//! the introduction, in which the box checks a key or asks its user, and one shell command at a time.

use super::key::Key;
use std::io::{self, ErrorKind};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

const HEADER: usize = 24;
const VERSION: u32 = 0x0100_0000;
const MAX_PAYLOAD: usize = 256 * 1024;
/// More than any answer this client asks for.
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// Who is speaking, as `<system>:<serial>:<banner>`.
const IDENTITY: &[u8] = b"host::\0";
/// How long the box may take over a step of its own.
const STEP: Duration = Duration::from_secs(5);
/// How long its user may take to answer.
const ASKING: Duration = Duration::from_secs(300);

/// The three kinds of `Auth`.
pub(crate) const AUTH_TOKEN: u32 = 1;
pub(crate) const AUTH_SIGNATURE: u32 = 2;
pub(crate) const AUTH_PUBLIC_KEY: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Connect,
    Auth,
    /// The box wants TLS, as over its "wireless debugging" port.
    Tls,
    Open,
    Okay,
    Write,
    Close,
}

const KINDS: [(Kind, [u8; 4]); 7] = [(Kind::Connect, *b"CNXN"), (Kind::Auth, *b"AUTH"), (Kind::Tls, *b"STLS"), (Kind::Open, *b"OPEN"), (Kind::Okay, *b"OKAY"), (Kind::Write, *b"WRTE"), (Kind::Close, *b"CLSE")];

impl Kind {
    fn word(self) -> u32 {
        KINDS.iter().find(|(kind, _)| *kind == self).map_or(0, |(_, name)| u32::from_le_bytes(*name))
    }

    fn of(word: u32) -> Option<Self> {
        KINDS.iter().find(|(_, name)| u32::from_le_bytes(*name) == word).map(|(kind, _)| *kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) kind: Kind,
    pub(crate) arg0: u32,
    pub(crate) arg1: u32,
    pub(crate) payload: Vec<u8>,
}

impl Message {
    pub(crate) fn new(kind: Kind, arg0: u32, arg1: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self { kind, arg0, arg1, payload: payload.into() }
    }

    pub(crate) fn connect(identity: &[u8]) -> Self {
        Self::new(Kind::Connect, VERSION, MAX_PAYLOAD as u32, identity)
    }

    fn encode(&self) -> Vec<u8> {
        let command = self.kind.word();
        let sum = self.payload.iter().fold(0u32, |sum, b| sum.wrapping_add(u32::from(*b)));
        let words = [command, self.arg0, self.arg1, self.payload.len() as u32, sum, !command];
        words.iter().flat_map(|w| w.to_le_bytes()).chain(self.payload.iter().copied()).collect()
    }
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

pub(crate) async fn read(from: &mut (impl AsyncRead + Unpin)) -> io::Result<Message> {
    let mut header = [0; HEADER];
    from.read_exact(&mut header).await?;
    let word = |i: usize| u32::from_le_bytes([header[4 * i], header[4 * i + 1], header[4 * i + 2], header[4 * i + 3]]);
    let kind = Kind::of(word(0)).filter(|_| word(5) == !word(0)).ok_or_else(|| invalid("this is not ADB"))?;
    let size = word(3) as usize;
    if size > MAX_PAYLOAD {
        return Err(invalid("the message is too long"));
    }
    let mut payload = vec![0; size];
    from.read_exact(&mut payload).await?;
    Ok(Message { kind, arg0: word(1), arg1: word(2), payload })
}

pub(crate) async fn write(to: &mut (impl AsyncWrite + Unpin), message: Message) -> io::Result<()> {
    to.write_all(&message.encode()).await?;
    to.flush().await
}

/// Why a box did not let us in.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// It could not be spoken to.
    Lost(io::Error),
    /// It does not know our key, and its user was not to be asked.
    Unknown,
    /// Its user was asked, and did not allow it.
    Denied,
}

impl From<io::Error> for Refusal {
    fn from(e: io::Error) -> Self {
        Self::Lost(e)
    }
}

/// A box that let us in.
pub(crate) struct Connection<S> {
    stream: S,
    /// The number of the last stream opened on it.
    last: u32,
}

async fn step<S: AsyncRead + Unpin>(stream: &mut S) -> io::Result<Message> {
    timeout(STEP, read(stream)).await.map_err(|_| io::Error::from(ErrorKind::TimedOut))?
}

impl<S: AsyncRead + AsyncWrite + Unpin> Connection<S> {
    /// Introduces this client. A box that does not know `key` has it shown to its user when `ask` is given, which is
    /// called as that happens.
    pub(crate) async fn open(mut stream: S, key: &Key, ask: Option<impl FnOnce()>) -> Result<Self, Refusal> {
        write(&mut stream, Message::connect(IDENTITY)).await?;
        let (mut signed, mut ask) = (false, ask);
        loop {
            let message = step(&mut stream).await?;
            match message.kind {
                Kind::Connect => return Ok(Self { stream, last: 0 }),
                Kind::Tls => return Err(invalid("the box only takes ADB over TLS").into()),
                Kind::Auth if message.arg0 == AUTH_TOKEN && !signed => {
                    signed = true;
                    let signature = key.sign(&message.payload).ok_or_else(|| invalid("the box's token is of another length"))?;
                    write(&mut stream, Message::new(Kind::Auth, AUTH_SIGNATURE, 0, signature)).await?;
                }
                // Another token: the signature is of a key it does not know.
                Kind::Auth if message.arg0 == AUTH_TOKEN => {
                    let ask = ask.take().ok_or(Refusal::Unknown)?;
                    write(&mut stream, Message::new(Kind::Auth, AUTH_PUBLIC_KEY, 0, key.public() + "\0")).await?;
                    ask();
                    // A user who refuses is not told of: the box hangs up, or stays silent.
                    return match timeout(ASKING, read(&mut stream)).await {
                        Ok(Ok(Message { kind: Kind::Connect, .. })) => Ok(Self { stream, last: 0 }),
                        _ => Err(Refusal::Denied),
                    };
                }
                _ => {}
            }
        }
    }

    /// Runs `command` in the box's shell and returns what it printed. Not to be dropped halfway: the connection is of
    /// no use after that, nor after an error.
    pub(crate) async fn shell(&mut self, command: &str) -> io::Result<String> {
        self.last += 1;
        let ours = self.last;
        write(&mut self.stream, Message::new(Kind::Open, ours, 0, format!("shell:{command}\0"))).await?;
        let mut printed = Vec::new();
        loop {
            let message = step(&mut self.stream).await?;
            if message.arg1 != ours {
                continue;
            }
            match message.kind {
                Kind::Write => {
                    printed.extend(message.payload);
                    if printed.len() > MAX_OUTPUT {
                        return Err(invalid("the answer is too long"));
                    }
                    write(&mut self.stream, Message::new(Kind::Okay, ours, message.arg0, [])).await?;
                }
                Kind::Close if message.arg0 == 0 => return Err(io::Error::new(ErrorKind::PermissionDenied, "the box gave no shell")),
                Kind::Close => {
                    write(&mut self.stream, Message::new(Kind::Close, ours, message.arg0, [])).await?;
                    return Ok(String::from_utf8_lossy(&printed).into_owned());
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_message_is_laid_out_as_the_protocol_has_it() {
        let message = Message::new(Kind::Open, 1, 0, *b"shell:ls\0");
        let bytes = message.encode();
        assert_eq!(bytes[..24], [0x4f, 0x50, 0x45, 0x4e, 1, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0x31, 0x03, 0, 0, 0xb0, 0xaf, 0xba, 0xb1]);
        assert_eq!(read(&mut &bytes[..]).await.unwrap(), message);
    }

    #[tokio::test]
    async fn what_is_not_adb_is_refused() {
        assert_eq!(read(&mut &b"HTTP/1.1 400 Bad Request\r\n\r\n"[..]).await.unwrap_err().kind(), ErrorKind::InvalidData);
        let mut long = Message::new(Kind::Write, 1, 1, []).encode();
        long[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read(&mut &long[..]).await.unwrap_err().kind(), ErrorKind::InvalidData, "it is not waited for either");
        assert_eq!(read(&mut &long[..10]).await.unwrap_err().kind(), ErrorKind::UnexpectedEof);
    }

    /// A box that does not know the key, up to the point where it would ask its user.
    async fn ask_twice(tv: &mut tokio::io::DuplexStream) {
        assert_eq!(read(tv).await.unwrap().payload, IDENTITY);
        for answer in [AUTH_SIGNATURE, AUTH_PUBLIC_KEY] {
            write(tv, Message::new(Kind::Auth, AUTH_TOKEN, 0, [9; 20])).await.unwrap();
            let said = read(tv).await.unwrap();
            assert_eq!((said.kind, said.arg0), (Kind::Auth, answer));
            assert!(answer == AUTH_SIGNATURE || said.payload.ends_with(b" r3cui\0"));
        }
    }

    fn key() -> Key {
        static PEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        Key::from_pem(PEM.get_or_init(|| crate::Credentials::generate().unwrap().key_pem)).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_user_who_never_answers_has_not_allowed_it() {
        let key = key();
        let (ours, mut tv) = tokio::io::duplex(4096);
        let mut asked = false;
        let ((), opened) = tokio::join!(ask_twice(&mut tv), Connection::open(ours, &key, Some(|| asked = true)));
        assert!(asked && matches!(opened, Err(Refusal::Denied)), "a box says nothing of a refusal");
    }

    #[tokio::test]
    async fn a_box_is_not_made_to_ask_when_it_must_not() {
        let key = key();
        let (ours, mut tv) = tokio::io::duplex(4096);
        let twice = async {
            read(&mut tv).await.unwrap();
            for _ in 0..2 {
                write(&mut tv, Message::new(Kind::Auth, AUTH_TOKEN, 0, [9; 20])).await.unwrap();
            }
            assert_eq!(read(&mut tv).await.unwrap().arg0, AUTH_SIGNATURE);
            read(&mut tv).await.map(|m| m.arg0).ok()
        };
        let (more, opened) = tokio::join!(twice, Connection::open(ours, &key, None::<fn()>));
        assert!(matches!(opened, Err(Refusal::Unknown)));
        assert_eq!(more, None, "the key was not shown to it");
    }

    #[tokio::test]
    async fn a_box_that_wants_tls_or_gives_no_shell_is_an_error() {
        let key = key();
        let (ours, mut tv) = tokio::io::duplex(4096);
        write(&mut tv, Message::new(Kind::Tls, VERSION, 0, [])).await.unwrap();
        assert!(matches!(Connection::open(ours, &key, None::<fn()>).await, Err(Refusal::Lost(_))));
        let (ours, mut tv) = tokio::io::duplex(4096);
        write(&mut tv, Message::connect(b"device::")).await.unwrap();
        write(&mut tv, Message::new(Kind::Close, 0, 1, [])).await.unwrap();
        let Ok(mut connection) = Connection::open(ours, &key, None::<fn()>).await else { panic!("a box without keys lets anyone in") };
        assert_eq!(connection.shell("ls").await.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }
}
