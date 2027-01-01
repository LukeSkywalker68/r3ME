//! The little of HTTP a PS5 speaks: one question, and a head with what it answers. What follows the head on the same connection may
//! be anything.

use crate::{Error, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const LONGEST: usize = 16 << 10;

pub(crate) struct Answer {
    pub(crate) status: u16,
    head: String,
    /// What came right behind the head.
    pub(crate) rest: Vec<u8>,
}

impl Answer {
    pub(crate) fn field(&self, name: &str) -> Option<&str> {
        self.head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
    }

    /// Why it was no.
    pub(crate) fn refusal(&self) -> Error {
        match self.field("RP-Application-Reason").map(|r| r.trim_start_matches("0x").to_lowercase()).as_deref() {
            Some("80108b02") => Error::NoSuchAccount,
            Some("80108b09") => Error::Forgotten,
            Some("80108b10") => Error::InUse,
            Some("80108b15") => Error::Refused("its Remote Play has crashed, so restart the PS5".into()),
            Some("80108b11") => Error::Refused("its Remote Play is of another version".into()),
            reason => Error::Refused(format!("{} {}", self.status, reason.unwrap_or_default()).trim().into()),
        }
    }
}

pub(crate) async fn ask(stream: &mut TcpStream, question: &[u8]) -> Result<Answer> {
    stream.write_all(question).await?;
    let mut all = Vec::new();
    let end = loop {
        if let Some(at) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if all.len() > LONGEST {
            return Err(Error::Unexpected("an endless answer"));
        }
        if stream.read_buf(&mut all).await? == 0 {
            return Err(Error::NoAnswer);
        }
    };
    let rest = all.split_off(end + 4);
    let head = String::from_utf8_lossy(&all).into_owned();
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or(Error::Unexpected("no answer of HTTP"))?;
    Ok(Answer { status, head, rest })
}
