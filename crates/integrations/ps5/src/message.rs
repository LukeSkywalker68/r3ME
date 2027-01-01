//! What is said in the packets of a session, in Protocol Buffers: the few of its messages a remote needs, after `takion.proto` of
//! pyremoteplay.

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Takion {
    #[prost(enumeration = "Said", required, tag = "1")]
    pub(crate) kind: i32,
    #[prost(message, optional, tag = "2")]
    pub(crate) big: Option<Big>,
    #[prost(message, optional, tag = "3")]
    pub(crate) bang: Option<Bang>,
    #[prost(message, optional, tag = "10")]
    pub(crate) disconnect: Option<Disconnect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub(crate) enum Said {
    Big = 0,
    Bang = 1,
    Heartbeat = 3,
    Disconnect = 8,
    StreamInfo = 13,
    StreamInfoAck = 14,
}

/// The remote's half of the handshake.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Big {
    #[prost(uint32, required, tag = "1")]
    pub(crate) client_version: u32,
    #[prost(string, required, tag = "2")]
    pub(crate) session_key: String,
    #[prost(string, required, tag = "3")]
    pub(crate) launch_spec: String,
    #[prost(bytes = "vec", required, tag = "4")]
    pub(crate) encrypted_key: Vec<u8>,
    #[prost(bytes = "vec", optional, tag = "5")]
    pub(crate) public_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "6")]
    pub(crate) signature: Option<Vec<u8>>,
}

/// The console's.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Bang {
    #[prost(bool, required, tag = "3")]
    pub(crate) encrypted_key_accepted: bool,
    #[prost(bool, required, tag = "4")]
    pub(crate) version_accepted: bool,
    #[prost(bytes = "vec", optional, tag = "8")]
    pub(crate) public_key: Option<Vec<u8>>,
    #[prost(bytes = "vec", optional, tag = "9")]
    pub(crate) signature: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Disconnect {
    #[prost(string, required, tag = "1")]
    pub(crate) reason: String,
}
