//! Asks a PS5 how it is, and wakes it. In rest mode it answers too, if it is to stay connected to the internet then.

use crate::credentials::Credentials;
use crate::{Endpoint, Error, Result};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::timeout;

/// What it told.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Console {
    /// It is on, and not in rest mode.
    pub on: bool,
    /// What tells it from another.
    pub id: String,
    pub name: String,
}

/// It answers only to some ports.
const FROM: std::ops::RangeInclusive<u16> = 9303..=9319;
const VERSION: &str = "device-discovery-protocol-version:00030010\n";
/// One question may be lost on the way.
const TRIES: usize = 3;
const WAIT: Duration = Duration::from_millis(700);

async fn socket() -> Result<UdpSocket> {
    for port in FROM.chain([0]) {
        if let Ok(socket) = UdpSocket::bind(("0.0.0.0", port)).await {
            return Ok(socket);
        }
    }
    Err(Error::Unexpected("no port is free"))
}

pub(crate) async fn address(at: &Endpoint, port: u16) -> Result<SocketAddr> {
    tokio::net::lookup_host((at.host.as_str(), port)).await?.find(SocketAddr::is_ipv4).ok_or(Error::NoAnswer)
}

/// What comes from there, whichever port it is sent from.
pub(crate) async fn hear(socket: &UdpSocket, from: SocketAddr, answer: &mut [u8]) -> std::io::Result<usize> {
    loop {
        let (n, by) = socket.recv_from(answer).await?;
        if by.ip() == from.ip() {
            return Ok(n);
        }
    }
}

pub async fn look(at: &Endpoint) -> Result<Console> {
    let (socket, to) = (socket().await?, address(at, at.ports.discovery).await?);
    let mut answer = [0; 2048];
    // One that is not known, as it gives now and then while it turns on or off, is none.
    let mut heard = async || loop {
        let n = hear(&socket, to, &mut answer).await?;
        if let Some(console) = read(&String::from_utf8_lossy(&answer[..n])) {
            return std::io::Result::Ok(console);
        }
    };
    for _ in 0..TRIES {
        socket.send_to(format!("SRCH * HTTP/1.1\n{VERSION}").as_bytes(), to).await?;
        match timeout(WAIT, heard()).await {
            Ok(Ok(console)) => return Ok(console),
            // Nobody listens there just now.
            Ok(Err(_)) => tokio::time::sleep(WAIT).await,
            Err(_) => {}
        }
    }
    Err(Error::NoAnswer)
}

fn read(answer: &str) -> Option<Console> {
    let mut lines = answer.lines();
    let on = match lines.next()?.split_whitespace().nth(1)? {
        "200" => true,
        "620" => false,
        _ => return None,
    };
    let fields: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let field = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string()).filter(|v| !v.is_empty());
    Some(Console { on, id: field("host-id").unwrap_or_default(), name: field("host-name").unwrap_or_default() })
}

pub async fn wake(at: &Endpoint, credentials: &Credentials) -> Result<()> {
    let (socket, to) = (socket().await?, address(at, at.ports.discovery).await?);
    let credential = credentials.to_wake().ok_or(Error::Forgotten)?;
    for _ in 0..TRIES {
        socket.send_to(format!("WAKEUP * HTTP/1.1\nuser-credential:{credential}\nclient-type:vr\nauth-type:R\nmodel:w\napp-type:r\n{VERSION}").as_bytes(), to).await?;
        tokio::time::sleep(WAIT / 2).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_tells_how_it_is() {
        let said = "HTTP/1.1 200 Ok\nhost-id:0123456789AB\nhost-type:PS5\nhost-name:Living room\nhost-request-port:997\nrunning-app-name:Ratchet: Rift Apart\nrunning-app-titleid:PPSA01473_00\n";
        assert_eq!(read(said).unwrap(), Console { on: true, id: "0123456789AB".into(), name: "Living room".into() });
        let rests = read("HTTP/1.1 620 Server Standby\r\nhost-id:0123456789AB\r\n").unwrap();
        assert_eq!((rests.on, rests.id.as_str()), (false, "0123456789AB"));
        assert!(read("").is_none() && read("SRCH * HTTP/1.1\n").is_none());
    }
}
