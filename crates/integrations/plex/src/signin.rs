//! Approving the remote for a Plex account: it shows a code of four letters, which the user enters at plex.tv/link. No
//! password is typed or kept.

use crate::api::headers;
use crate::driver::field;
use crate::wire::Pin;
use r3cui_sdk::api::{PairError, Paired, Pairer, ShownCode};
use shelf::http::{uuid, Error, Http, Request};
use std::future::Future;
use std::pin::Pin as Pinned;
use std::time::{Duration, Instant};

const ASK_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct SignIn {
    http: Http,
    plex_tv: String,
    client: String,
    pin: Pin,
}

fn failed(e: &Error) -> PairError {
    PairError::Failed(e.to_string())
}

impl SignIn {
    pub(crate) async fn start(plex_tv: String) -> Result<Self, PairError> {
        let (http, client) = (Http::default(), uuid());
        let pin: Pin = http.json(Request::post(format!("{plex_tv}/api/v2/pins")).headers(headers(&client))).await.map_err(|e| failed(&e))?;
        if pin.code.is_empty() {
            return Err(PairError::Failed("Plex gave no code".into()));
        }
        Ok(Self { http, plex_tv, client, pin })
    }

    async fn wait(&mut self) -> Result<Paired, PairError> {
        let until = Instant::now() + Duration::from_secs(self.pin.expires_in.clamp(60, 1800));
        let url = format!("{}/api/v2/pins/{}", self.plex_tv, self.pin.id);
        loop {
            tokio::time::sleep(ASK_EVERY).await;
            match self.http.json::<Pin>(Request::get(&url).headers(headers(&self.client))).await {
                Ok(Pin { auth_token: Some(token), .. }) if !token.is_empty() => return Ok(vec![(field::TOKEN, token), (field::CLIENT, self.client.clone())]),
                Ok(_) if Instant::now() < until => {}
                // Wi-Fi drops now and then, and the remote may sleep while the user is at their phone.
                Err(Error::Unreachable(_) | Error::Refused { status: 429 | 500.., .. }) if Instant::now() < until => {}
                Ok(_) | Err(Error::Refused { status: 404, .. }) => return Err(PairError::Failed("The code ran out".into())),
                Err(e) => return Err(failed(&e)),
            }
        }
    }
}

impl Pairer for SignIn {
    fn shown(&self) -> Option<ShownCode> {
        Some(ShownCode { code: self.pin.code.clone(), page: "https://plex.tv/link".into(), link: format!("https://plex.tv/link?pin={}", self.pin.code) })
    }

    fn finish<'a>(&'a mut self, _code: &'a str) -> Pinned<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(self.wait())
    }
}
