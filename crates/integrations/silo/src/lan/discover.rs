//! Finding the TVs at home that have Silo open. The apps announce themselves as DNS-SD services over multicast DNS (RFC
//! 6762 and 6763): Apple TV and Android TV as `_silocast._tcp`, spoken to over TLS, and Roku, which has none, as
//! `_silocast-roku._tcp`. This asks for both, and reads the answers; it announces nothing itself.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::Instant;

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORT: u16 = 5353;
/// How long the TVs get to answer, and when they are asked once more.
const WITHIN: Duration = Duration::from_millis(2500);
const ASK_AGAIN: Duration = Duration::from_secs(1);

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// With the bit that asks for the answer to come straight back rather than to everybody.
const CLASS_IN_UNICAST: u16 = 0x8001;
const HEADER: usize = 12;
const MAX_POINTERS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Apple TV and Android TV. A TV found under their name is never spoken to in the clear, whatever it says of itself.
    Tls,
    /// Roku, whose sockets have no TLS.
    Plain,
}

const SERVICES: [(&str, Transport); 2] = [("_silocast", Transport::Tls), ("_silocast-roku", Transport::Plain)];

/// A TV with Silo open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub at: SocketAddr,
    pub transport: Transport,
    /// The server it is signed in to: the id made from its address, and the server's own identity.
    pub server: String,
    pub identity: String,
    pub playing: bool,
}

/// A domain name as its labels, in lower case: names compare without it, and a label may hold a dot.
type Name = Vec<Vec<u8>>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Question {
    name: Name,
    kind: u16,
}

/// What was heard so far.
#[derive(Debug, Default)]
struct Heard {
    instances: Vec<(Name, Transport)>,
    /// Port, host name, and who said so.
    places: HashMap<Name, (u16, Name, IpAddr)>,
    texts: HashMap<Name, HashMap<String, String>>,
    hosts: HashMap<Name, Ipv4Addr>,
}

/// Asks the home network, and says each TV as it answers. It ends early once nobody listens.
pub async fn find(tell: mpsc::UnboundedSender<Found>) -> std::io::Result<()> {
    // One socket of our own, which TVs answer straight back to, and the group's port, which a Roku answers to only.
    let own = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    own.set_multicast_ttl_v4(255)?;
    let group = group().map_err(|e| tracing::debug!("silo: listening for TVs on port {PORT}: {e}")).ok();
    listen(&own, group.as_ref(), (GROUP, PORT).into(), tell).await
}

fn group() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // The system's own mDNS service has the port too.
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    socket.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)?;
    UdpSocket::from_std(socket.into())
}

async fn listen(own: &UdpSocket, group: Option<&UdpSocket>, to: SocketAddr, tell: mpsc::UnboundedSender<Found>) -> std::io::Result<()> {
    let services: Vec<Question> = SERVICES.iter().map(|(s, _)| Question { name: service(s), kind: TYPE_PTR }).collect();
    let end = Instant::now() + WITHIN;
    let mut again = Instant::now() + ASK_AGAIN;
    let mut heard = Heard::default();
    let mut asked: Vec<Question> = Vec::new();
    let mut told: Vec<SocketAddr> = Vec::new();
    own.send_to(&packet(&services, CLASS_IN_UNICAST), to).await?;
    if let Some(group) = group {
        let _ = group.send_to(&packet(&services, CLASS_IN), to).await;
    }
    let (mut a, mut b) = ([0u8; 9000], [0u8; 9000]);
    loop {
        let (len, from, answer) = tokio::select! {
            r = own.recv_from(&mut a) => { let (len, from) = r?; (len, from, &a) }
            r = async { group.expect("checked").recv_from(&mut b).await }, if group.is_some() => { let (len, from) = r?; (len, from, &b) }
            _ = tokio::time::sleep_until(again.min(end)) => {
                if Instant::now() >= end {
                    return Ok(());
                }
                again += WITHIN;
                own.send_to(&packet(&services, CLASS_IN_UNICAST), to).await?;
                asked.clear();
                continue;
            }
        };
        if heard.read(&answer[..len], from.ip()).is_none() {
            continue;
        }
        for tv in heard.found() {
            if !told.contains(&tv.at) {
                told.push(tv.at);
                if tell.send(tv).is_err() {
                    return Ok(());
                }
            }
        }
        // An answer may name a TV and leave out where it is: that is asked for by name.
        let missing: Vec<Question> = heard.missing().into_iter().filter(|q| !asked.contains(q)).collect();
        if !missing.is_empty() {
            own.send_to(&packet(&missing, CLASS_IN_UNICAST), to).await?;
            asked.extend(missing);
        }
    }
}

fn service(name: &str) -> Name {
    [name, "_tcp", "local"].iter().map(|l| l.as_bytes().to_vec()).collect()
}

fn packet(questions: &[Question], class: u16) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0, 0, questions.len() as u8, 0, 0, 0, 0, 0, 0];
    for q in questions {
        for label in &q.name {
            out.push(label.len() as u8);
            out.extend(label);
        }
        out.push(0);
        out.extend(q.kind.to_be_bytes());
        out.extend(class.to_be_bytes());
    }
    out
}

fn u16_at(packet: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]))
}

/// The name that starts at `at`, and where the record goes on after it.
fn name(packet: &[u8], mut at: usize) -> Option<(Name, usize)> {
    let (mut labels, mut after, mut pointers) = (Name::new(), None, 0);
    loop {
        match *packet.get(at)? {
            0 => return Some((labels, after.unwrap_or(at + 1))),
            len if len & 0xC0 == 0xC0 => {
                after.get_or_insert(at + 2);
                pointers += 1;
                if pointers > MAX_POINTERS {
                    return None;
                }
                at = usize::from(u16_at(packet, at)? & 0x3FFF);
            }
            len => {
                labels.push(packet.get(at + 1..at + 1 + usize::from(len))?.to_ascii_lowercase());
                at += 1 + usize::from(len);
            }
        }
    }
}

/// The `key=value` strings of a TXT record.
fn text(mut data: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    while let Some((len, rest)) = data.split_first() {
        let Some(entry) = rest.get(..usize::from(*len)) else { break };
        if let Some((key, value)) = String::from_utf8_lossy(entry).split_once('=') {
            out.entry(key.to_ascii_lowercase()).or_insert_with(|| value.to_string());
        }
        data = &rest[entry.len()..];
    }
    out
}

impl Heard {
    /// Takes in one packet; `None` for one that is no answer or is cut short, of which the part before the cut counts.
    fn read(&mut self, packet: &[u8], from: IpAddr) -> Option<()> {
        if u16_at(packet, 2)? & 0x8000 == 0 {
            return None;
        }
        let records: usize = [6, 8, 10].iter().map(|at| u16_at(packet, *at).map_or(0, usize::from)).sum();
        let mut at = HEADER;
        for _ in 0..u16_at(packet, 4)? {
            at = name(packet, at)?.1 + 4;
        }
        for _ in 0..records {
            let (owner, after) = name(packet, at)?;
            let (kind, ttl) = (u16_at(packet, after)?, [u16_at(packet, after + 4)?, u16_at(packet, after + 6)?]);
            let data = after + 10;
            let end = data + usize::from(u16_at(packet, after + 8)?);
            let body = packet.get(data..end)?;
            // A lifetime of zero takes a record back: the app was closed.
            if ttl == [0, 0] {
                self.instances.retain(|(i, _)| *i != owner && kind != TYPE_PTR);
                at = end;
                continue;
            }
            match kind {
                TYPE_PTR => {
                    let instance = name(packet, data)?.0;
                    let transport = SERVICES.iter().find(|(s, _)| service(s) == owner).map(|(_, t)| *t);
                    if let Some(transport) = transport.filter(|_| !self.instances.iter().any(|(i, _)| *i == instance)) {
                        self.instances.push((instance, transport));
                    }
                }
                TYPE_SRV => {
                    self.places.insert(owner, (u16_at(packet, data + 4)?, name(packet, data + 6)?.0, from));
                }
                TYPE_TXT => {
                    self.texts.insert(owner, text(body));
                }
                TYPE_A => {
                    if let Ok(ip) = <[u8; 4]>::try_from(body) {
                        self.hosts.insert(owner, ip.into());
                    }
                }
                _ => {}
            }
            at = end;
        }
        Some(())
    }

    fn missing(&self) -> Vec<Question> {
        let ask = |name: &Name, kind| Question { name: name.clone(), kind };
        let mut out = Vec::new();
        for (instance, _) in &self.instances {
            match self.places.get(instance) {
                None => out.push(ask(instance, TYPE_SRV)),
                Some((_, host, _)) if !self.hosts.contains_key(host) => out.push(ask(host, TYPE_A)),
                Some(_) => {}
            }
            if !self.texts.contains_key(instance) {
                out.push(ask(instance, TYPE_TXT));
            }
        }
        out
    }

    fn found(&self) -> Vec<Found> {
        let tv = |(instance, transport): &(Name, Transport)| {
            let (port, host, from) = self.places.get(instance)?;
            let text = self.texts.get(instance)?;
            let ip = self.hosts.get(host).map_or(*from, |ip| IpAddr::V4(*ip));
            // Nothing on the network may send the remote out of it.
            let at_home = matches!(ip, IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback());
            let said = |key: &str| text.get(key).cloned().unwrap_or_default();
            // A sealed Roku takes only phones that scanned its code.
            let open = *transport == Transport::Tls || said("sec") != "sealed";
            let own_name = || instance.first().map(|l| String::from_utf8_lossy(l).into_owned()).unwrap_or_default();
            (at_home && open && *port > 0).then(|| Found {
                name: Some(said("name")).filter(|n| !n.is_empty()).unwrap_or_else(own_name),
                at: (ip, *port).into(),
                transport: *transport,
                server: said("server"),
                identity: said("serveridentity"),
                playing: said("playing") == "1",
            })
        };
        self.instances.iter().filter_map(tv).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const HOME: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 30));

    fn put(out: &mut Vec<u8>, labels: &[&str]) {
        for l in labels {
            out.push(l.len() as u8);
            out.extend(l.as_bytes());
        }
        out.push(0);
    }

    fn record(out: &mut Vec<u8>, owner: &[&str], kind: u16, ttl: u32, data: &[u8]) {
        put(out, owner);
        out.extend(kind.to_be_bytes());
        out.extend(0x8001u16.to_be_bytes());
        out.extend(ttl.to_be_bytes());
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
    }

    fn labels(l: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, l);
        out
    }

    const APPLE: [&str; 3] = ["_silocast", "_tcp", "local"];
    const LIVING: [&str; 4] = ["Living.Room 2", "_silocast", "_tcp", "local"];

    fn txt(entries: &[&str]) -> Vec<u8> {
        entries.iter().flat_map(|e| std::iter::once(e.len() as u8).chain(e.bytes())).collect()
    }

    fn answer(records: &[(&[&str], u16, u32, Vec<u8>)]) -> Vec<u8> {
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (owner, kind, ttl, data) in records {
            record(&mut p, owner, *kind, *ttl, data);
        }
        p
    }

    fn place(port: u16) -> Vec<u8> {
        [&[0, 0, 0, 0], &port.to_be_bytes()[..], &labels(&["tv-box", "local"])].concat()
    }

    /// Everything about one TV, as an Apple TV answers.
    pub(crate) fn whole(port: u16, ip: [u8; 4]) -> Vec<u8> {
        answer(&[
            (&APPLE, TYPE_PTR, 4500, labels(&LIVING)),
            (&LIVING, TYPE_SRV, 120, place(port)),
            (&LIVING, TYPE_TXT, 4500, txt(&["v=2", "name=Living room", "id=tv-1", "server=aHR0", "serverName=Home", "playing=1", "serverIdentity=identity-1"])),
            (&["TV-box", "local"], TYPE_A, 120, ip.to_vec()),
        ])
    }

    #[test]
    fn a_tv_is_read_from_its_records() {
        let mut heard = Heard::default();
        heard.read(&whole(49200, [192, 168, 1, 31]), HOME).unwrap();
        let tv = Found { name: "Living room".into(), at: ([192, 168, 1, 31], 49200).into(), transport: Transport::Tls, server: "aHR0".into(), identity: "identity-1".into(), playing: true };
        assert_eq!((heard.found(), heard.missing()), (vec![tv], vec![]));
    }

    #[test]
    fn what_an_answer_leaves_out_is_asked_for_by_name() {
        let mut heard = Heard::default();
        heard.read(&answer(&[(&APPLE, TYPE_PTR, 4500, labels(&LIVING))]), HOME).unwrap();
        assert_eq!(heard.found(), []);
        let kinds = |h: &Heard| h.missing().iter().map(|q| q.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&heard), [TYPE_SRV, TYPE_TXT]);
        assert_eq!(heard.missing()[0].name[0], b"living.room 2", "a dot within a label is no end of it");
        heard.read(&answer(&[(&LIVING, TYPE_SRV, 120, place(7)), (&LIVING, TYPE_TXT, 120, txt(&["v=2"]))]), HOME).unwrap();
        assert_eq!(kinds(&heard), [TYPE_A]);
        let tv = &heard.found()[0];
        assert_eq!((tv.name.as_str(), tv.at), ("living.room 2", (HOME, 7).into()), "until then, where the answer came from");
    }

    #[test]
    fn a_roku_is_spoken_to_in_the_clear_unless_it_is_sealed() {
        let service: [&str; 3] = ["_silocast-roku", "_tcp", "local"];
        let instance: [&str; 4] = ["Silo-1a2b3c4d", "_silocast-roku", "_tcp", "local"];
        let roku = |sec: &str| {
            let mut heard = Heard::default();
            let said = format!("sec={sec}");
            heard.read(&answer(&[(&service, TYPE_PTR, 120, labels(&instance)), (&instance, TYPE_SRV, 120, place(52817)), (&instance, TYPE_TXT, 4500, txt(&["name=Den", &said]))]), HOME).unwrap();
            heard.found()
        };
        assert_eq!(roku("plain").iter().map(|t| (t.name.as_str(), t.transport)).collect::<Vec<_>>(), [("Den", Transport::Plain)]);
        assert_eq!(roku("sealed"), []);
    }

    #[test]
    fn a_closed_app_an_address_outside_and_broken_packets_give_no_tv() {
        let mut heard = Heard::default();
        heard.read(&whole(49200, [8, 8, 8, 8]), HOME).unwrap();
        assert_eq!(heard.found(), [], "not on the home network");
        let mut heard = Heard::default();
        heard.read(&whole(49200, [10, 0, 0, 5]), HOME).unwrap();
        heard.read(&answer(&[(&LIVING, TYPE_SRV, 0, place(49200))]), HOME).unwrap();
        assert_eq!(heard.found(), [], "it took itself back");
        let packet = whole(49200, [10, 0, 0, 5]);
        for cut in 0..packet.len() {
            Heard::default().read(&packet[..cut], HOME);
        }
        let mut looped = answer(&[]);
        looped[7] = 1;
        looped.extend([0xC0, HEADER as u8]);
        assert_eq!(Heard::default().read(&looped, HOME), None, "a name that points at itself");
        assert_eq!(Heard::default().read(&super::packet(&[], CLASS_IN), HOME), None, "a question is no answer");
    }

    #[tokio::test]
    async fn each_tv_is_told_of_as_it_answers_and_once() {
        let (own, tv) = (UdpSocket::bind("127.0.0.1:0").await.unwrap(), UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let to = tv.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = [0; 512];
            // The first question names both services; it is answered with the name alone, and then in full.
            let (len, from) = tv.recv_from(&mut packet).await.unwrap();
            assert_eq!(packet[..len], super::packet(&SERVICES.map(|(s, _)| Question { name: service(s), kind: TYPE_PTR }), CLASS_IN_UNICAST)[..]);
            tv.send_to(&answer(&[(&APPLE, TYPE_PTR, 4500, labels(&LIVING))]), from).await.unwrap();
            tv.recv_from(&mut packet).await.unwrap();
            for _ in 0..2 {
                tv.send_to(&whole(49200, [127, 0, 0, 1]), from).await.unwrap();
            }
            tv.send_to(&whole(49201, [127, 0, 0, 1]), from).await.unwrap();
        });
        let start = Instant::now();
        let (tell, mut found) = mpsc::unbounded_channel::<Found>();
        let hear = async {
            let ports = [found.recv().await.unwrap().at.port(), found.recv().await.unwrap().at.port()];
            drop(found);
            ports
        };
        let (_, ports) = tokio::join!(tokio::time::timeout(ASK_AGAIN, listen(&own, None, to, tell)), hear);
        assert_eq!(ports, [49200, 49201]);
        assert!(start.elapsed() < WITHIN, "no waiting for others");
    }
}
