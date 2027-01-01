/// Where a PS5 is. The ports are always the same, but for a test's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub ports: Ports,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    /// Tells how it is, and wakes it.
    pub discovery: u16,
    /// Pairs it, and holds a session.
    pub control: u16,
    /// Takes the buttons.
    pub stream: u16,
}

impl From<String> for Endpoint {
    fn from(host: String) -> Self {
        Self { host, ports: Ports { discovery: 9302, control: 9295, stream: 9296 } }
    }
}
