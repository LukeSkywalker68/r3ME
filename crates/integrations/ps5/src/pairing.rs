//! Links this remote to a PS5, with the eight digits of Settings > System > Remote Play > Link Device.

use crate::crypt::{random, Block, Messages};
use crate::{discovery, http, keys, Credentials, Endpoint, Error, Result};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

pub const PIN_LEN: usize = 8;

const WAIT: Duration = Duration::from_secs(1);
const ANSWERS: Duration = Duration::from_secs(8);
const LONGEST: usize = 8 << 10;
/// What a client of this kind calls itself.
const CLIENT: &str = "dabfa2ec873de5839bee8d3f4c0239c4282c07c25c6077a2931afcf0adc0d34f";
/// The first part is filling, but for the two halves of a key in it.
pub(crate) const FILLING: usize = 480;
pub(crate) const HALVES: [(usize, usize); 2] = [(199, 8), (401, 0)];

pub(crate) fn key_of(pin: u32) -> Block {
    let mut key = keys::PIN;
    key[12..].iter_mut().zip(pin.to_be_bytes()).for_each(|(k, p)| *k ^= p);
    key
}

/// The nonce goes along mixed up like this.
fn mixed(nonce: &Block) -> Block {
    std::array::from_fn(|i| (nonce[i] ^ keys::NONCE[i]).wrapping_sub(45).wrapping_add(i as u8))
}

fn question(pin: u32, nonce: Block, account: &str) -> (Vec<u8>, Messages) {
    let (mut body, mixed) = (vec![b'A'; FILLING], mixed(&nonce));
    for (at, half) in HALVES {
        body[at..at + 8].copy_from_slice(&mixed[half..half + 8]);
    }
    let mut messages = Messages::new(key_of(pin), nonce);
    body.extend(messages.encrypt(format!("Client-Type: {CLIENT}\r\nNp-AccountId: {account}\r\n").as_bytes()));
    // The PS5 wants the first line like this.
    let head = format!("POST /sie/ps5/rp/sess/rgst HTTP/1.1\r\n HTTP/1.1\r\nHOST: 10.0.2.15\r\nUser-Agent: remoteplay Windows\r\nConnection: close\r\nContent-Length: {}\r\nRP-Version: 1.0\r\n\r\n", body.len());
    ([head.into_bytes(), body].concat(), messages)
}

/// `account` is the one that is signed in there, as `account::id_of` gives it.
pub async fn pair(at: &Endpoint, account: &str, pin: &str) -> Result<Credentials> {
    let pin: u32 = Some(pin).filter(|p| p.len() == PIN_LEN && p.bytes().all(|b| b.is_ascii_digit())).and_then(|p| p.parse().ok()).ok_or(Error::WrongCode)?;
    if !discovery::look(at).await?.on {
        return Err(Error::NotOn);
    }
    shows_a_code(at).await?;
    let mut stream = timeout(ANSWERS, TcpStream::connect((at.host.as_str(), at.ports.control))).await??;
    let (question, mut messages) = question(pin, random(), account);
    let mut answer = timeout(ANSWERS, http::ask(&mut stream, &question)).await??;
    if answer.status != 200 {
        return Err(match answer.refusal() {
            Error::NoSuchAccount => Error::NoSuchAccount,
            // It says no more than that it failed.
            Error::Forgotten => Error::WrongCode,
            other => other,
        });
    }
    let length: usize = answer.field("Content-Length").and_then(|l| l.parse().ok()).unwrap_or(0);
    if length > LONGEST {
        return Err(Error::Unexpected("an endless answer"));
    }
    while answer.rest.len() < length && timeout(ANSWERS, stream.read_buf(&mut answer.rest)).await?? > 0 {}
    let told = String::from_utf8(messages.decrypt(&answer.rest)).map_err(|_| Error::WrongCode)?;
    let field = |key: &str| told.lines().filter_map(|l| l.split_once(": ")).find(|(k, _)| *k == key).map(|(_, v)| v.trim());
    let kept = field("PS5-RegistKey").zip(field("RP-Key")).ok_or(Error::Unexpected("it gave no keys"))?;
    format!("{}:{}", kept.0, kept.1).parse().map_err(Error::Unexpected)
}

/// It answers this only while it has the code on its screen.
async fn shows_a_code(at: &Endpoint) -> Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    let to = discovery::address(at, at.ports.control).await?;
    let mut answer = [0; 32];
    for _ in 0..3 {
        socket.send_to(b"SRC3", to).await?;
        match timeout(WAIT, discovery::hear(&socket, to, &mut answer)).await {
            Ok(Ok(n)) if answer[..n].starts_with(b"RES3") => return Ok(()),
            Ok(Err(_)) => tokio::time::sleep(WAIT / 2).await,
            _ => {}
        }
    }
    Err(Error::NoCode)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a console does to read it: the nonce out of the filling, and with the PIN the rest.
    pub(crate) fn read(body: &[u8], pin: u32) -> (String, Messages) {
        let mut mixed = [0; 16];
        HALVES.iter().for_each(|(at, half)| mixed[*half..half + 8].copy_from_slice(&body[*at..at + 8]));
        let nonce = std::array::from_fn(|i| mixed[i].wrapping_sub(i as u8).wrapping_add(45) ^ keys::NONCE[i]);
        let mut messages = Messages::new(key_of(pin), nonce);
        (String::from_utf8_lossy(&messages.decrypt(&body[FILLING..])).into_owned(), messages)
    }

    #[test]
    fn a_console_reads_who_wants_to_be_linked() {
        let nonce = random();
        assert_eq!(key_of(0), keys::PIN);
        let (question, _) = question(12345678, nonce, "AQIDBAUGBwg=");
        let body = question.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let (told, _) = read(&question[body..], 12345678);
        assert!(told.ends_with("\r\nNp-AccountId: AQIDBAUGBwg=\r\n") && told.starts_with("Client-Type: dabfa2ec"), "{told}");
        assert!(!read(&question[body..], 12345679).0.contains("Np-AccountId"));
    }
}
