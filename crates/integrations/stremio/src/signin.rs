//! Signing in to Stremio with a code, as its TV app does: the remote shows it, and the user enters it where they are
//! signed in. No password is typed or kept.

use crate::account::Answer;
use crate::driver::field;
use r3cui_sdk::api::{PairError, Paired, Pairer, ShownCode};
use serde::Deserialize;
use shelf::http::{Error, Http, Request};
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

const LASTS: Duration = Duration::from_secs(600);
const ASK_EVERY: Duration = Duration::from_secs(3);

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Code {
    code: String,
    link: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Key {
    auth_key: String,
}

pub(crate) struct SignIn {
    http: Http,
    service: String,
    code: Code,
}

fn failed(e: &Error) -> PairError {
    PairError::Failed(e.to_string())
}

impl SignIn {
    pub(crate) async fn start(service: String) -> Result<Self, PairError> {
        let http = Http::default();
        let asked = Request::get(format!("{service}/api/v2/create")).query(&[("type", "Create")]);
        match http.json::<Answer<Code>>(asked).await.map_err(|e| failed(&e))? {
            Answer::Is { result } if !result.code.is_empty() => Ok(Self { http, service, code: result }),
            _ => Err(PairError::Failed("Stremio gave no code".into())),
        }
    }

    async fn wait(&mut self) -> Result<Paired, PairError> {
        let until = Instant::now() + LASTS;
        loop {
            tokio::time::sleep(ASK_EVERY).await;
            let asked = Request::get(format!("{}/api/v2/read", self.service)).query(&[("type", "Read"), ("code", &self.code.code)]);
            match self.http.json::<Answer<Key>>(asked).await {
                Ok(Answer::Is { result }) if !result.auth_key.is_empty() => return Ok(vec![(field::KEY, result.auth_key)]),
                // Nobody has entered it yet. Wi-Fi also drops now and then, and the remote may sleep meanwhile.
                Ok(_) | Err(Error::Unreachable(_) | Error::Refused { .. }) if Instant::now() < until => {}
                Ok(_) => return Err(PairError::Failed("The code ran out".into())),
                Err(e) => return Err(failed(&e)),
            }
        }
    }
}

impl Pairer for SignIn {
    fn shown(&self) -> Option<ShownCode> {
        let link = if self.code.link.is_empty() { format!("{}/{}", self.service, self.code.code) } else { self.code.link.clone() };
        Some(ShownCode { code: self.code.code.clone(), page: self.service.clone(), link })
    }

    fn finish<'a>(&'a mut self, _code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(self.wait())
    }
}
