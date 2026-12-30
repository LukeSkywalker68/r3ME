//! The core's REST API, for what the WebSocket cannot do: putting a new UI on the remote and taking this one off, and
//! installing and setting up the r3cui bridge. All need the web configurator's PIN (basic auth as
//! `web-configurator`).

use base64::Engine as _;
use serde::de::DeserializeOwned;
use std::fmt;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const USER: &str = "web-configurator";
const INSTALL_UI_PATH: &str = "/api/system/install/ui";
const BOUNDARY: &str = "r3cui-archive-boundary";
const FILE_FIELD: &str = "file";
/// The flag is already set on a remote that runs r3cui; the endpoint wants it spelled out all the same.
const ACKNOWLEDGE_WARRANTY: (&str, &str) = ("void_warranty", "yes");
const DISABLE: (&str, &str) = ("enable", "false");
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const JSON: &str = "application/json";
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// There is room for about four lines of it.
const LONGEST_REASON: usize = 160;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RestError {
    /// Nothing answered at any address tried.
    Unreachable(String),
    /// The answer was not what the API says it is.
    Unexpected(String),
    /// The core answered, and said no.
    Refused { status: u16, what: String },
    Local(String),
}

impl fmt::Display for RestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(why) => f.write_str(&i18n::trf("the remote's REST API did not answer: {}", &[why])),
            Self::Refused { status: 401, .. } => f.write_str(i18n::tr("the remote did not accept the PIN")),
            Self::Refused { status: 403, .. } => f.write_str(i18n::tr("the remote did not allow it (403)")),
            Self::Refused { status, what } => f.write_str(&i18n::trf("the remote refused it ({} {})", &[status, what])),
            Self::Unexpected(why) => f.write_str(&i18n::trf("the remote answered unexpectedly: {}", &[why])),
            Self::Local(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for RestError {}

/// Why one try at one address failed.
enum Attempt {
    Net(Box<ureq::Error>),
    Local(String),
}

impl From<ureq::Error> for Attempt {
    fn from(e: ureq::Error) -> Self {
        Self::Net(Box::new(e))
    }
}

pub(crate) struct Rest {
    bases: Vec<String>,
    auth: String,
}

impl Rest {
    /// For the core at `socket_url` (`UC_SOCKET_URL`): REST is on the same host, on the WebSocket's port, and failing
    /// that on the web's own.
    pub(crate) fn new(socket_url: &str, pin: &str) -> Self {
        Self::at(bases(socket_url), pin)
    }

    pub(crate) fn at(bases: Vec<String>, pin: &str) -> Self {
        let auth = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{pin}")));
        Self { bases, auth }
    }

    /// Whether the REST API answers and takes the PIN: asks after the installed UI.
    pub(crate) fn check(&self) -> Result<(), RestError> {
        self.try_each(|base| ureq::get(&format!("{base}{INSTALL_UI_PATH}")).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from)).map(drop)
    }

    /// Installs the archive as the remote's UI. The core restarts the UI when it succeeds, so there may be no answer.
    pub(crate) fn install(&self, archive: &Path) -> Result<(), RestError> {
        self.upload(INSTALL_UI_PATH, Some(ACKNOWLEDGE_WARRANTY), archive).map(drop)
    }

    /// Posts an archive as the form's one file.
    pub(crate) fn upload(&self, path: &str, query: Option<(&str, &str)>, archive: &Path) -> Result<String, RestError> {
        let length = std::fs::metadata(archive).map_err(|e| RestError::Local(format!("{}: {e}", archive.display())))?.len();
        let tail = multipart_tail();
        let answer = self.try_each(|base| {
            let head = multipart_head(&upload_name());
            let total = head.len() as u64 + length + tail.len() as u64;
            let file = File::open(archive).map_err(|e| Attempt::Local(format!("{}: {e}", archive.display())))?;
            let body = head.as_slice().chain(file).chain(tail.as_slice());
            let mut request = ureq::post(&format!("{base}{path}"));
            if let Some((k, v)) = query {
                request = request.query(k, v);
            }
            request
                .set("Authorization", &self.auth)
                .set("Content-Type", &format!("multipart/form-data; boundary={BOUNDARY}"))
                .set("Content-Length", &total.to_string())
                .timeout(UPLOAD_TIMEOUT)
                .send(body)
                .map_err(Attempt::from)
        })?;
        text(answer)
    }

    /// `None` when the core answers 404: there is no such thing.
    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, RestError> {
        match self.try_each(|base| ureq::get(&format!("{base}{path}")).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from)) {
            Err(RestError::Refused { status: 404, .. }) => Ok(None),
            answer => parse(&text(answer?)?).map(Some),
        }
    }

    /// For the few calls that answer with plain text, such as the log.
    pub(crate) fn get_text(&self, path: &str) -> Result<String, RestError> {
        text(self.try_each(|base| ureq::get(&format!("{base}{path}")).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from))?)
    }

    pub(crate) fn post<T: DeserializeOwned>(&self, path: &str, body: &serde_json::Value) -> Result<T, RestError> {
        self.send_json("POST", path, body)
    }

    pub(crate) fn put<T: DeserializeOwned>(&self, path: &str, body: &serde_json::Value) -> Result<T, RestError> {
        self.send_json("PUT", path, body)
    }

    fn send_json<T: DeserializeOwned>(&self, method: &str, path: &str, body: &serde_json::Value) -> Result<T, RestError> {
        let body = body.to_string();
        let answer = self.try_each(|base| {
            ureq::request(method, &format!("{base}{path}")).set("Authorization", &self.auth).set("Content-Type", JSON).timeout(CALL_TIMEOUT).send_string(&body).map_err(Attempt::from)
        })?;
        parse(&text(answer)?)
    }

    /// Deletes what is at `path`; there being nothing there is as good.
    pub(crate) fn remove(&self, path: &str) -> Result<(), RestError> {
        match self.try_each(|base| ureq::delete(&format!("{base}{path}")).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from)) {
            Err(RestError::Refused { status: 404, .. }) => Ok(()),
            answer => answer.map(drop),
        }
    }

    /// Removes the UI; when the core will not, switches to the stock one and leaves this one installed.
    pub(crate) fn uninstall(&self) -> Result<(), RestError> {
        let removed = self.try_each(|base| ureq::delete(&format!("{base}{INSTALL_UI_PATH}")).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from)).map(drop);
        match removed {
            Err(RestError::Refused { status, what }) if status != 401 => {
                tracing::warn!("removing the UI failed ({status} {what}); switching to the stock one");
                self.try_each(|base| ureq::put(&format!("{base}{INSTALL_UI_PATH}")).query(DISABLE.0, DISABLE.1).set("Authorization", &self.auth).timeout(CALL_TIMEOUT).call().map_err(Attempt::from)).map(drop)
            }
            other => other,
        }
    }

    fn try_each(&self, send: impl Fn(&str) -> Result<ureq::Response, Attempt>) -> Result<ureq::Response, RestError> {
        let mut last = RestError::Unreachable("no address to try".into());
        for base in &self.bases {
            match send(base) {
                Ok(answer) => return Ok(answer),
                Err(Attempt::Local(why)) => return Err(RestError::Local(why)),
                Err(Attempt::Net(e)) => match *e {
                    ureq::Error::Status(status, response) => return Err(RestError::Refused { status, what: reason(response) }),
                    ureq::Error::Transport(t) => last = RestError::Unreachable(format!("{base}: {t}")),
                },
            }
        }
        Err(last)
    }
}

/// Why the core says no, in its own words; without any, what its answer's number is called.
fn reason(answer: ureq::Response) -> String {
    let called = answer.status_text().to_string();
    let said = text(answer).ok().and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok());
    let said = said.as_ref().and_then(|body| body.get("message")?.as_str()).map(str::trim).filter(|m| !m.is_empty());
    said.map_or(called, |m| m.chars().take(LONGEST_REASON).collect())
}

fn text(answer: ureq::Response) -> Result<String, RestError> {
    answer.into_string().map_err(|e| RestError::Unexpected(e.to_string()))
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, RestError> {
    // Some calls answer with no body at all; to them, nothing is `null`.
    serde_json::from_str(if text.trim().is_empty() { "null" } else { text }).map_err(|e| RestError::Unexpected(e.to_string()))
}

/// The core keeps an upload under the name it comes with, and refuses one that is there already. One that broke off stays there,
/// so each has a name of its own.
fn upload_name() -> String {
    let n = std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("r3me-{n:016x}.tar.gz")
}

fn multipart_head(name: &str) -> Vec<u8> {
    format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{FILE_FIELD}\"; filename=\"{name}\"\r\nContent-Type: application/gzip\r\n\r\n").into_bytes()
}

fn multipart_tail() -> Vec<u8> {
    format!("\r\n--{BOUNDARY}--\r\n").into_bytes()
}

/// `http://host:port`, then `http://host`, for a socket URL such as `ws://127.0.0.1:8080/ws`.
fn bases(socket_url: &str) -> Vec<String> {
    let (scheme, rest) = match socket_url.split_once("://") {
        Some(("wss", rest)) => ("https", rest),
        Some((_, rest)) => ("http", rest),
        None => ("http", socket_url),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    let mut all = vec![format!("{scheme}://{authority}"), format!("{scheme}://{host}")];
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use crate::remote::selfupdate::fake_http::{Canned, FakeHttp};
    use super::*;

    fn rest(http: &FakeHttp) -> Rest {
        Rest::at(vec![format!("http://{}", http.addr())], "4827")
    }

    fn archive(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("r3cui-rest-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn the_core_is_found_by_the_socket_url() {
        assert_eq!(bases("ws://127.0.0.1:8080/ws"), ["http://127.0.0.1:8080", "http://127.0.0.1"]);
        assert_eq!(bases("ws://127.0.0.1/ws"), ["http://127.0.0.1"]);
        assert_eq!(bases("wss://remote.local:8443/ws"), ["https://remote.local:8443", "https://remote.local"]);
    }

    #[test]
    fn an_install_posts_the_archive_with_the_pin() {
        let http = FakeHttp::start(vec![Canned::answer("POST", INSTALL_UI_PATH, 200, "{}")]);
        let file = archive("install.tar.gz", b"ARCHIVE-BYTES");
        rest(&http).install(&file).unwrap();
        let seen = &http.requests()[0];
        assert_eq!((seen.method.as_str(), seen.target.as_str()), ("POST", "/api/system/install/ui?void_warranty=yes"));
        let expected = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("web-configurator:4827"));
        assert_eq!(seen.header("authorization"), Some(expected.as_str()));
        assert!(seen.header("content-type").unwrap().starts_with("multipart/form-data; boundary="));
        let body = String::from_utf8_lossy(&seen.body);
        assert!(body.contains("name=\"file\"; filename=\"r3me-") && body.contains(".tar.gz\"\r\n") && body.contains("ARCHIVE-BYTES") && body.trim_end().ends_with("--"), "{body}");
        let _ = std::fs::remove_file(file);
    }

    /// What broke off before is still there under its name.
    #[test]
    fn no_upload_has_the_name_of_another() {
        let http = FakeHttp::start(vec![Canned::answer("POST", INSTALL_UI_PATH, 201, "{}")]);
        let file = archive("again.tar.gz", b"x");
        (0..3).for_each(|_| rest(&http).install(&file).unwrap());
        let name = |body: &[u8]| String::from_utf8_lossy(body).split("filename=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap().to_string();
        let names: std::collections::HashSet<_> = http.requests().iter().map(|r| name(&r.body)).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn a_wrong_pin_and_a_full_disk_are_told_apart() {
        let http = FakeHttp::start(vec![Canned::answer("POST", INSTALL_UI_PATH, 401, "")]);
        let file = archive("denied.tar.gz", b"x");
        let err = rest(&http).install(&file).unwrap_err();
        assert_eq!(err.to_string(), "the remote did not accept the PIN");
        let http = FakeHttp::start(vec![Canned::answer("POST", INSTALL_UI_PATH, 507, "")]);
        assert!(matches!(rest(&http).install(&file), Err(RestError::Refused { status: 507, .. })));
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn why_the_core_says_no_is_told_in_its_own_words() {
        let file = archive("refused.tar.gz", b"x");
        let refused = |body: &str| {
            let http = FakeHttp::start(vec![Canned::answer("POST", INSTALL_UI_PATH, 422, body)]);
            rest(&http).install(&file).unwrap_err().to_string()
        };
        assert_eq!(refused(r#"{"code":"UNPROCESSABLE_ENTITY","message":" Battery too low "}"#), "the remote refused it (422 Battery too low)");
        for nothing in ["", "<html>", r#"{"code":"X"}"#, r#"{"message":""}"#, "[]"] {
            assert!(refused(nothing).starts_with("the remote refused it (422 ") && !refused(nothing).ends_with("(422 )"), "{nothing}: {}", refused(nothing));
        }
        assert_eq!(refused(&format!(r#"{{"message":"{}"}}"#, "é".repeat(500))).chars().filter(|c| *c == 'é').count(), LONGEST_REASON);
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn an_unreachable_first_address_falls_back_to_the_next() {
        let http = FakeHttp::start(vec![Canned::answer("DELETE", INSTALL_UI_PATH, 200, "")]);
        let dead = "http://127.0.0.1:1".to_string();
        Rest::at(vec![dead, format!("http://{}", http.addr())], "1").uninstall().unwrap();
        assert_eq!(http.requests()[0].method, "DELETE");
        assert!(matches!(Rest::at(vec!["http://127.0.0.1:1".into()], "1").uninstall(), Err(RestError::Unreachable(_))));
    }

    #[test]
    fn uninstalling_falls_back_to_switching_the_stock_ui_on() {
        let http = FakeHttp::start(vec![Canned::answer("DELETE", INSTALL_UI_PATH, 500, ""), Canned::answer("PUT", INSTALL_UI_PATH, 200, "")]);
        rest(&http).uninstall().unwrap();
        let methods: Vec<_> = http.requests().iter().map(|r| (r.method.clone(), r.target.clone())).collect();
        assert_eq!(methods, [("DELETE".into(), INSTALL_UI_PATH.to_string()), ("PUT".into(), format!("{INSTALL_UI_PATH}?enable=false"))]);
        let denied = FakeHttp::start(vec![Canned::answer("DELETE", INSTALL_UI_PATH, 401, "")]);
        assert!(rest(&denied).uninstall().is_err());
        assert_eq!(denied.requests().len(), 1, "a wrong PIN is not retried as another call");
    }
}
