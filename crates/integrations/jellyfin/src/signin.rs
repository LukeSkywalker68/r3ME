//! Signing in to Jellyfin with Quick Connect: the remote shows a code, and the user approves it where they are signed in
//! already. No password is typed or kept.

use crate::api::{kept, Api, Flavour, Login};
use crate::wire::{QuickConnect, SignedIn};
use r3cui_sdk::api::{PairError, Paired, Pairer, ShownCode};
use serde_json::json;
use shelf::http::Error;
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

/// Jellyfin forgets a code after ten minutes.
const LASTS: Duration = Duration::from_secs(600);
const ASK_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct SignIn {
    api: Api,
    code: QuickConnect,
}

fn failed(e: &Error) -> PairError {
    PairError::Failed(e.to_string())
}

impl SignIn {
    pub(crate) async fn start(base: String) -> Result<Self, PairError> {
        let api = Api::new(Flavour::Jellyfin, base, shelf::http::uuid(), None, Login::default(), None);
        match api.open::<bool>("GET", "/QuickConnect/Enabled", &[], None).await {
            Ok(true) => {}
            Ok(false) => return Err(PairError::Failed("Quick Connect is turned off on this server. Turn it on in Jellyfin's dashboard, or enter a user name and a password".into())),
            Err(Error::Strange(_)) => return Err(PairError::Failed("This is no Jellyfin server".into())),
            Err(e) => return Err(failed(&e)),
        }
        let code: QuickConnect = api.open("POST", "/QuickConnect/Initiate", &[], None).await.map_err(|e| failed(&e))?;
        if code.code.is_empty() || code.secret.is_empty() {
            return Err(failed(&Error::Strange("no code".into())));
        }
        Ok(Self { api, code })
    }

    async fn wait(&mut self) -> Result<Paired, PairError> {
        let until = Instant::now() + LASTS;
        loop {
            tokio::time::sleep(ASK_EVERY).await;
            match self.api.open::<QuickConnect>("GET", "/QuickConnect/Connect", &[("secret", &self.code.secret)], None).await {
                Ok(state) if state.authenticated => break,
                Ok(_) if Instant::now() < until => {}
                // Wi-Fi drops now and then, and the remote may sleep while the user is at their phone.
                Err(Error::Unreachable(_)) if Instant::now() < until => {}
                Ok(_) | Err(Error::Refused { status: 404, .. }) => return Err(PairError::Failed("The code ran out".into())),
                Err(e) => return Err(failed(&e)),
            }
        }
        let signed: SignedIn = self.api.open("POST", "/Users/AuthenticateWithQuickConnect", &[], Some(json!({ "Secret": self.code.secret }))).await.map_err(|e| failed(&e))?;
        let login = Login { token: signed.access_token, user: signed.user.id, account: String::new() };
        Ok(kept(&login, self.api.device()))
    }
}

/// "482177" is read more easily as "482 177".
fn spaced(code: &str) -> String {
    if code.len() == 6 && code.is_ascii() { format!("{} {}", &code[..3], &code[3..]) } else { code.to_string() }
}

impl Pairer for SignIn {
    fn shown(&self) -> Option<ShownCode> {
        // Jellyfin's page takes no code in its address, so the QR code only leads there.
        let page = format!("{}/web/#/quickconnect", self.api.base());
        Some(ShownCode { code: spaced(&self.code.code), page: page.clone(), link: page })
    }

    fn finish<'a>(&'a mut self, _code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(self.wait())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_read_in_threes() {
        assert_eq!((spaced("482177").as_str(), spaced("1234").as_str()), ("482 177", "1234"));
    }
}
