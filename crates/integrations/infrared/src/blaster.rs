//! A Global Caché blaster (GC-100, iTach, Flex, Global Connect), over their Unified TCP API on port 4998: lines that
//! end in a carriage return. It is connected to as something is asked of it, and left again after a while, as a GC-100
//! takes only one connection.

use crate::burst::Burst;
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub const PORT: u16 = 4998;
const CONNECT: Duration = Duration::from_secs(3);
/// A code takes a tenth of a second or so to send, and is answered when it is out.
const ANSWER: Duration = Duration::from_secs(2);
/// A connection not used for this long is not trusted to be there still.
const FRESH: Duration = Duration::from_secs(30);

/// Why a blaster did not do as asked.
#[derive(Debug)]
pub enum Refusal {
    /// It could not be reached, or stopped answering.
    Away(Error),
    /// It said no, in its own words.
    Said(String),
}

impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        Self::Away(e)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Away(_) => f.write_str("The blaster does not answer"),
            Self::Said(what) => write!(f, "The blaster refused: {what}"),
        }
    }
}

struct Line {
    stream: BufReader<TcpStream>,
    used: Instant,
}

impl Line {
    async fn open(address: &str) -> Result<Self> {
        let stream = tokio::time::timeout(CONNECT, TcpStream::connect(address)).await.map_err(|_| Error::from(ErrorKind::TimedOut))??;
        stream.set_nodelay(true)?;
        Ok(Self { stream: BufReader::new(stream), used: Instant::now() })
    }

    async fn say(&mut self, what: &str) -> Result<()> {
        self.stream.get_mut().write_all(format!("{what}\r").as_bytes()).await?;
        self.used = Instant::now();
        Ok(())
    }

    /// The next line; never cancelled halfway, a line's start would be lost.
    async fn hear(&mut self, within: Duration) -> Result<String> {
        let mut line = Vec::new();
        let read = tokio::time::timeout(within, self.stream.read_until(b'\r', &mut line)).await.map_err(|_| Error::from(ErrorKind::TimedOut))??;
        if read == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.used = Instant::now();
        Ok(String::from_utf8_lossy(&line).trim().to_string())
    }
}

/// `ERR_1:1,014` from an iTach, `unknowncommand 5` from a GC-100, and a learner that is not to be had.
fn refused(line: &str) -> Option<Refusal> {
    let no = ["ERR", "unknowncommand", "IR Learner Unavailable", "busyIR"].iter().any(|start| line.starts_with(start));
    no.then(|| Refusal::Said(line.to_string()))
}

pub struct Blaster {
    address: String,
    line: Mutex<Option<Line>>,
}

impl Blaster {
    /// `address` is a host, or a host and port.
    pub fn new(address: &str) -> Self {
        let has_port = address.rsplit_once(':').is_some_and(|(_, port)| port.parse::<u16>().is_ok());
        Self { address: if has_port { address.into() } else { format!("{address}:{PORT}") }, line: Mutex::default() }
    }

    /// Its infrared outputs, as `<module>:<connector>`.
    pub async fn ports(&self) -> std::result::Result<Vec<String>, Refusal> {
        let mut held = self.line.lock().await;
        let mut line = self.ready(&mut held).await?;
        line.say("getdevices").await?;
        let mut ports = Vec::new();
        loop {
            let said = line.hear(ANSWER).await?;
            if said == "endlistdevices" {
                *held = Some(line);
                return Ok(ports);
            }
            if let Some(no) = refused(&said) {
                return Err(no);
            }
            // device,<module>,<connectors> <kind>: IR, IRTRIPORT, IR_BLASTER, IRTRIPORT_BLASTER.
            let device = said.strip_prefix("device,").and_then(|d| d.split_once(','));
            let Some((module, (count, kind))) = device.and_then(|(m, rest)| Some((m, rest.split_once(' ')?))) else { continue };
            if kind.starts_with("IR") {
                let each = if kind.contains("TRIPORT") { 3 } else { 1 };
                ports.extend((1..=count.parse::<u32>().unwrap_or(0) * each).map(|c| format!("{module}:{c}")));
            }
        }
    }

    pub async fn send(&self, port: &str, burst: &Burst) -> std::result::Result<(), Refusal> {
        let mut held = self.line.lock().await;
        let mut line = self.ready(&mut held).await?;
        line.say(&burst.to_sendir(port, 1)).await?;
        loop {
            let said = line.hear(ANSWER).await?;
            if let Some(no) = refused(&said) {
                *held = Some(line);
                return Err(no);
            }
            if said.starts_with("completeir,") {
                *held = Some(line);
                return Ok(());
            }
        }
    }

    /// Waits for a key of another remote, held close to the blaster's small window. Dropped, it hangs up, which ends the
    /// learning too.
    pub async fn learn(&self, within: Duration) -> std::result::Result<Burst, Refusal> {
        let mut held = self.line.lock().await;
        *held = None;
        let mut line = Line::open(&self.address).await?;
        line.say("get_IRL").await?;
        let end = Instant::now() + within;
        loop {
            let said = line.hear(end.saturating_duration_since(Instant::now())).await?;
            if let Some(no) = refused(&said) {
                return Err(no);
            }
            if let Some(burst) = Burst::from_sendir(&said) {
                let _ = line.say("stop_IRL").await;
                return Ok(burst);
            }
        }
    }

    /// The connection there is, or a new one. It is taken out: whoever asks puts it back once it answered.
    async fn ready(&self, held: &mut Option<Line>) -> Result<Line> {
        match held.take().filter(|l| l.used.elapsed() < FRESH) {
            Some(line) => Ok(line),
            None => Line::open(&self.address).await,
        }
    }
}
