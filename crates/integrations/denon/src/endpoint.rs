use std::time::Duration;

/// Where the control protocol is spoken.
pub const CONTROL_PORT: u16 = 23;
/// The receiver's web server: 8080 on models from 2016 on, 80 on older ones.
pub const WEB_PORTS: [u16; 2] = [8080, 80];

/// Where a receiver is: an IP address or a name, and its ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub control_port: u16,
    /// Tried in this order.
    pub web_ports: Vec<u16>,
    pub(crate) pace: Pace,
}

impl Endpoint {
    /// `host` may end in a port for the control protocol, `192.168.1.20:2323`, where it is not at its own.
    pub fn new(host: impl Into<String>) -> Self {
        let host = host.into();
        let named = host.split_once(':').and_then(|(name, port)| Some((name.to_string(), port.parse().ok()?)));
        let (host, control_port) = named.unwrap_or((host, CONTROL_PORT));
        Self { host, control_port, web_ports: WEB_PORTS.to_vec(), pace: Pace::default() }
    }

    pub fn with_ports(mut self, control_port: u16, web_ports: Vec<u16>) -> Self {
        (self.control_port, self.web_ports) = (control_port, web_ports);
        self
    }

    /// With every wait a tenth as long, for tests.
    #[cfg(feature = "testing")]
    pub fn hurried(mut self) -> Self {
        self.pace = Pace::default().tenth();
        self
    }

    /// The address of a page on the receiver's web server.
    pub(crate) fn page(&self, port: u16, path: &str) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("http://{host}:{port}{path}")
    }
}

impl From<&str> for Endpoint {
    fn from(host: &str) -> Self {
        Self::new(host)
    }
}

impl From<String> for Endpoint {
    fn from(host: String) -> Self {
        Self::new(host)
    }
}

/// How long the connection waits for what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    /// Between two commands: receivers lose the ones that come faster.
    pub gap: Duration,
    /// How old a press may get waiting its turn, or for the connection, and still be sent.
    pub fresh: Duration,
    /// For the first answer on a new connection.
    pub answer: Duration,
    /// After a press that was met with silence: when the receiver is asked if it is there, and when it is given up.
    pub probe: Duration,
    pub lost: Duration,
    /// The same with nothing pressed.
    pub quiet: Duration,
    pub gone: Duration,
    /// After the receiver came on, before it takes anything else.
    pub settle: Duration,
    /// For a receiver that is to come on for an input picked while it was off.
    pub come_on: Duration,
    /// Between two looks at what the network player plays.
    pub look: Duration,
    /// After the last line of the player's screen, before it is taken as whole.
    pub whole: Duration,
    /// For the next line of a list of inputs, before the list is taken as it is.
    pub list: Duration,
    /// After a change to the inputs' names, before they are read again.
    pub renamed: Duration,
    /// Before trying again to find out the inputs' names.
    pub again: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Self { gap: ms(50), fresh: ms(1500), answer: ms(10_000), probe: ms(1500), lost: ms(10_000), quiet: ms(30_000), gone: ms(60_000), settle: ms(1000), come_on: ms(15_000), look: ms(5000), whole: ms(200), list: ms(3000), renamed: ms(1000), again: ms(30_000) }
    }
}

impl Pace {
    #[cfg(feature = "testing")]
    fn tenth(self) -> Self {
        let f = |d: Duration| d / 10;
        // A press is no older for being tested.
        Self { gap: f(self.gap), fresh: self.fresh, answer: f(self.answer), probe: f(self.probe), lost: f(self.lost), quiet: f(self.quiet), gone: f(self.gone), settle: f(self.settle), come_on: f(self.come_on), look: f(self.look), whole: f(self.whole), list: f(self.list), renamed: f(self.renamed), again: f(self.again) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_may_name_the_port() {
        let at = |host: &str| (Endpoint::new(host).host, Endpoint::new(host).control_port);
        assert_eq!(at("192.168.1.20"), ("192.168.1.20".into(), CONTROL_PORT));
        assert_eq!(at("denon.local:2323"), ("denon.local".into(), 2323));
        assert_eq!(at("fe80::1"), ("fe80::1".into(), CONTROL_PORT), "that is no port");
        assert_eq!(Endpoint::new("fe80::1").page(8080, "/x"), "http://[fe80::1]:8080/x");
    }
}
