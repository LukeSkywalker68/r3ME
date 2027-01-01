#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("no answer")]
    NoAnswer,
    #[error("{0}")]
    Io(String),
    /// It is in rest mode, or only just waking.
    #[error("it is not on")]
    NotOn,
    /// No code is on its screen.
    #[error("it shows no code")]
    NoCode,
    #[error("the code is not that on its screen")]
    WrongCode,
    /// What was typed for the account is neither its number nor what the sign-in ends at.
    #[error("no such account ID is known")]
    NoAccount,
    /// The account was never signed in on it.
    #[error("the account is not one of this PS5's")]
    NoSuchAccount,
    /// It does not know this remote any more.
    #[error("this remote is not linked to it any more")]
    Forgotten,
    #[error("Remote Play is in use by another device")]
    InUse,
    /// The user of it has a passcode, which a remote cannot type.
    #[error("its user has a passcode")]
    Passcode,
    #[error("it refused: {0}")]
    Refused(String),
    #[error("it said something unexpected: {0}")]
    Unexpected(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<tokio::time::error::Elapsed> for Error {
    fn from(_: tokio::time::error::Elapsed) -> Self {
        Self::NoAnswer
    }
}
