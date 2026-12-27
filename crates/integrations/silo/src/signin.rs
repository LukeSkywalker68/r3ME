//! Signing in with a code: the remote shows it, the user approves it where they are signed in to Silo already (a
//! browser or the phone app), and the remote collects the login session. No password is ever typed or kept here.

use crate::api::{self, Api, Error, DEVICE_NAME, DEVICE_PLATFORM};
use crate::driver::field;
use crate::wire::{Capabilities, DevicePoll, DeviceStart};
use r3cui_sdk::api::{PairError, Paired, Pairer, ShownCode};
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// The longest wait between two polls, whatever the server asks for.
const POLL_MOST: u64 = 30;

pub(crate) struct SignIn {
    api: Api,
    device: String,
    start: DeviceStart,
    open: bool,
}

fn failed(e: &Error) -> PairError {
    PairError::Failed(e.to_string())
}

impl SignIn {
    pub(crate) async fn start(base: String) -> Result<Self, PairError> {
        let device = api::uuid();
        let api = Api::new(base, device.clone(), String::new());
        let offered: Capabilities = api.ask("/auth/device/capability").await.map_err(|e| failed(&e))?;
        if !offered.usable() {
            return Err(PairError::Failed("This server does not let devices sign in with a code".into()));
        }
        let start: DeviceStart = api.open("/auth/device/start", &json!({ "device_name": DEVICE_NAME, "device_platform": DEVICE_PLATFORM })).await.map_err(|e| failed(&e))?;
        if start.device_code.is_empty() || start.user_code.is_empty() {
            return Err(failed(&Error::NotSilo("no code".into())));
        }
        Ok(Self { api, device, start, open: true })
    }

    async fn wait(&mut self) -> Result<Paired, PairError> {
        let until = Instant::now() + Duration::from_secs(self.start.expires_in.max(60));
        let mut wait = self.start.interval;
        loop {
            tokio::time::sleep(Duration::from_secs(wait.clamp(1, POLL_MOST))).await;
            let poll: DevicePoll = match self.api.open("/auth/device/poll", &json!({ "device_code": self.start.device_code })).await {
                Ok(poll) => poll,
                // Wi-Fi drops now and then, and the remote may sleep while the user is at their phone.
                Err(e) if Instant::now() < until && matches!(e, Error::Unreachable(_) | Error::Refused { status: 429 | 500.., .. }) => continue,
                Err(e) => return Err(failed(&e)),
            };
            wait = poll.poll_after.max(self.start.interval);
            match (poll.status.as_str(), poll.tokens) {
                ("approved", Some(tokens)) => {
                    self.open = false;
                    return Ok(vec![(field::SESSION, tokens.refresh_token), (field::DEVICE, self.device.clone())]);
                }
                ("pending", _) => {}
                ("denied", _) => return Err(PairError::Failed("Denied in Silo".into())),
                _ => return Err(PairError::Failed("The code ran out".into())),
            }
        }
    }
}

/// "48217730" and "4821-7730" as Silo's own apps show it.
fn spaced(code: &str) -> String {
    let digits: String = code.chars().filter(|c| c.is_alphanumeric()).collect();
    if digits.len() == 8 { format!("{} {}", &digits[..4], &digits[4..]) } else { code.to_string() }
}

impl Pairer for SignIn {
    fn shown(&self) -> Option<ShownCode> {
        let link = if self.start.verification_uri_complete.is_empty() { &self.start.verification_uri } else { &self.start.verification_uri_complete };
        Some(ShownCode { code: spaced(&self.start.user_code), page: self.start.verification_uri.clone(), link: link.clone() })
    }

    fn finish<'a>(&'a mut self, _code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(self.wait())
    }
}

/// Given up: the code is withdrawn, so nobody approves a remote that no longer asks.
impl Drop for SignIn {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        if std::mem::take(&mut self.open) {
            let (api, code) = (self.api.clone(), std::mem::take(&mut self.start.device_code));
            runtime.spawn(async move { drop(api.open::<Value>("/auth/device/cancel", &json!({ "device_code": code })).await) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_read_in_fours() {
        assert_eq!(spaced("4821-7730"), "4821 7730");
        assert_eq!(spaced("48217730"), "4821 7730");
        assert_eq!(spaced("ABC"), "ABC");
    }
}
