//! Switching it on: a magic packet to its network card, which listens on while the rest of it is off.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;

/// Everybody on the network the remote is on: a sleeping device has no address of its own to send to.
pub const EVERYBODY: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::BROADCAST, 9));
/// Nobody confirms such a packet, and Wi-Fi may lose one.
const TIMES: usize = 3;
const APART: Duration = Duration::from_millis(100);

/// A network card's address.
pub type Card = [u8; 6];

/// Reads `AA:BB:CC:DD:EE:FF`, with dashes or with nothing between. None for anything else, or for no address at all.
pub fn card(text: &str) -> Option<Card> {
    let digits: Vec<u8> = text.trim().bytes().filter(|b| !b":-".contains(b)).map(|b| (b as char).to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
    let bytes: Vec<u8> = digits.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0)).collect();
    Card::try_from(bytes).ok().filter(|c| digits.len() == 12 && *c != [0; 6])
}

/// Six bytes of ones, then the card's address sixteen times.
fn packet(card: Card) -> Vec<u8> {
    [vec![0xFF; 6], card.repeat(16)].concat()
}

pub async fn wake(card: Card, to: SocketAddr) -> io::Result<()> {
    let from = if to.ip().is_loopback() { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
    let socket = UdpSocket::bind((from, 0)).await?;
    socket.set_broadcast(true)?;
    for i in 0..TIMES {
        if i > 0 {
            tokio::time::sleep(APART).await;
        }
        socket.send_to(&packet(card), to).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: Card = [0x80, 0x0A, 0x80, 0x5F, 0x01, 0xC2];

    #[test]
    fn a_cards_address_is_read_however_it_is_written() {
        for text in ["80:0A:80:5F:01:C2", "80-0a-80-5f-01-c2", "800a805f01c2", " 80:0a:80:5f:01:c2 "] {
            assert_eq!(card(text), Some(CARD), "{text:?}");
        }
        for none in ["", "80:0A:80:5F:01", "80:0A:80:5F:01:C2:00", "80:0A:80:5F:01:C", "(mac)", "00:00:00:00:00:00"] {
            assert_eq!(card(none), None, "{none:?}");
        }
    }

    #[tokio::test]
    async fn the_packet_is_sent_a_few_times() {
        let asleep = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        wake(CARD, asleep.local_addr().unwrap()).await.unwrap();
        for _ in 0..TIMES {
            let mut heard = [0; 200];
            let n = asleep.recv(&mut heard).await.unwrap();
            assert_eq!((n, &heard[..6], &heard[6..12], &heard[96..102]), (102, &[0xFF; 6][..], &CARD[..], &CARD[..]));
        }
    }
}
