//! Which PlayStation account this remote is linked for: by its number, or by signing in at Sony, which tells that.

use crate::{Error, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use std::time::Duration;

/// Sony's own page for Remote Play. After the sign-in it leads to `REDIRECT`, with a code behind it that is good once.
pub const SIGN_IN: &str = "https://auth.api.sonyentertainmentnetwork.com/2.0/oauth/authorize?service_entity=urn:service-entity:psn&response_type=code&client_id=ba495a24-818c-472b-b12d-ff231c1b5745&redirect_uri=https://remoteplay.dl.playstation.net/remoteplay/redirect&scope=psn:clientapp&request_locale=en_US&ui=pr&service_logo=ps&layout_type=popup&smcid=remoteplay&prompt=always&PlatformPrivacyWs1=minimal&no_captcha=true&";
const REDIRECT: &str = "https://remoteplay.dl.playstation.net/remoteplay/redirect";
const TOKEN: &str = "https://auth.api.sonyentertainmentnetwork.com/2.0/oauth/token";
/// How every client of Remote Play says it is one; it opens no account.
const CLIENT: &str = "Basic YmE0OTVhMjQtODE4Yy00NzJiLWIxMmQtZmYyMzFjMWI1NzQ1Om12YWlaa1JzQXNJMUlCa1k=";
const WAIT: Duration = Duration::from_secs(10);

/// The account as a PS5 is told it: from that, from its number, or from the address the sign-in ended at.
pub async fn id_of(typed: &str) -> Result<String> {
    let typed = typed.trim();
    if let Some(known) = known(typed) {
        return Ok(known);
    }
    let code = code_in(typed).ok_or(Error::NoAccount)?;
    tokio::task::spawn_blocking(move || signed_in(&code)).await.map_err(|_| Error::Unexpected("the sign-in was given up"))?
}

fn known(typed: &str) -> Option<String> {
    if let Ok(number) = typed.parse::<u64>() {
        return Some(BASE64.encode(number.to_le_bytes()));
    }
    BASE64.decode(typed).ok().filter(|id| id.len() == 8).map(|id| BASE64.encode(id))
}

fn code_in(address: &str) -> Option<String> {
    let (_, asked) = address.strip_prefix(REDIRECT)?.split_once('?')?;
    let code = asked.split('&').find_map(|p| p.strip_prefix("code="))?;
    // It goes on as it is.
    Some(code).filter(|c| c.len() > 1 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~%".contains(&b))).map(String::from)
}

fn signed_in(code: &str) -> Result<String> {
    let agent = ureq::AgentBuilder::new().timeout(WAIT).redirects(0).build();
    // The code and the token are the user's: neither gets into an error.
    let told = |answer: std::result::Result<ureq::Response, ureq::Error>| -> Result<serde_json::Value> {
        let answer = answer.map_err(|e| match e {
            ureq::Error::Status(..) => Error::Refused("Sony does not take this sign-in any more, so sign in once more".into()),
            ureq::Error::Transport(_) => Error::Refused("Sony does not answer".into()),
        })?;
        answer.into_string().ok().and_then(|text| serde_json::from_str(&text).ok()).ok_or(Error::Unexpected("Sony's answer"))
    };
    let form = format!("grant_type=authorization_code&code={code}&redirect_uri={REDIRECT}&");
    let token = told(agent.post(TOKEN).set("Authorization", CLIENT).set("Content-Type", "application/x-www-form-urlencoded").send_string(&form))?;
    let token = token["access_token"].as_str().filter(|t| t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))).ok_or(Error::Unexpected("Sony's answer"))?;
    let account = told(agent.get(&format!("{TOKEN}/{token}")).set("Authorization", CLIENT).call())?;
    let id = account["user_id"].as_str().map(String::from).or_else(|| account["user_id"].as_u64().map(|n| n.to_string()));
    id.and_then(|id| known(&id)).ok_or(Error::Unexpected("Sony's answer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_account_is_known_by_its_number_in_either_form() {
        for typed in ["578437695752307201", " AQIDBAUGBwg= "] {
            assert_eq!(id_of(typed).await.unwrap(), "AQIDBAUGBwg=");
        }
        for typed in ["", "my name", "AQID", "https://example.com/?code=abc", "https://remoteplay.dl.playstation.net/remoteplay/redirect?cid=1"] {
            assert!(id_of(typed).await.is_err(), "{typed}");
        }
        assert_eq!(code_in("https://remoteplay.dl.playstation.net/remoteplay/redirect?code=v3.AbC-1&cid=2").as_deref(), Some("v3.AbC-1"));
        assert_eq!(code_in("https://remoteplay.dl.playstation.net/remoteplay/redirect?code=a b"), None);
    }

    /// The web configurator leads there.
    #[test]
    fn the_page_for_it_is_the_one_the_web_configurator_opens() {
        assert!(include_str!("../../../r3cui/src/webconfig/page.html").contains(SIGN_IN));
    }

    #[test]
    fn a_client_says_it_is_one_as_the_reference_does() {
        let said = String::from_utf8(BASE64.decode(CLIENT.strip_prefix("Basic ").unwrap()).unwrap()).unwrap();
        let (id, rest) = said.split_once(':').unwrap();
        assert!(SIGN_IN.contains(id));
        assert_eq!(BASE64.encode(rest), "bXZhaVprUnNBc0kxSUJrWQ==");
    }
}
