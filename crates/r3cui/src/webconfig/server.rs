//! The listener: plain HTTP/1.1, one request per connection. The page and its fonts, then a JSON API behind a sign-in
//! with the configurator's key. What the API changes, the session does (`app::webconfig`); this only carries it there and back.

use crate::hardware::audio;
use crate::app::webconfig::{app_looks, Answer, BackgroundPatch, Call, InputPatch, NewInput, RoleName};
use crate::app::{backgrounds, icons, logos};
use crate::app::backup::{Backup, SHORTEST};
use crate::app::UiAction;
use crate::configurator::{cleared, local, locked, missed, same_key};
use host::{OwnPage, OwnTile};
use r3cui_sdk::api::{PairError, Pairer, TargetKind};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch, Mutex};

const PAGE: &str = include_str!("page.html");
/// Shaping the voice warm-up live on the remote: a tool for tuning, behind the same key.
const TUNE_PAGE: &str = include_str!("tune.html");
const SOUND_PAGE: &str = include_str!("sound.html");
const FONTS: [(&str, &[u8]); 3] = [
    ("/fonts/Inter-400.ttf", include_bytes!("../../ui/assets/fonts/Inter-400.ttf")),
    ("/fonts/Inter-500.ttf", include_bytes!("../../ui/assets/fonts/Inter-500.ttf")),
    ("/fonts/JetBrainsMono-500.ttf", include_bytes!("../../ui/assets/fonts/JetBrainsMono-500.ttf")),
];
/// The logos that are pictures: Silo's own file, unchanged, Nuvio's and Emby's.
const ART: [(&str, &str, &[u8]); 3] = [
    ("/art/silo-project-icon.svg", "image/svg+xml", include_bytes!("../../ui/assets/silo/silo-project-icon.svg")),
    ("/art/nuvio-mark.png", "image/png", include_bytes!("../../ui/assets/nuvio/nuvio-mark.png")),
    ("/art/emby-mark.svg", "image/svg+xml", include_bytes!("../../ui/assets/emby/emby-mark.svg")),
];
const MAX_HEAD: usize = 16 << 10;
/// Room for a MIDI file or a picture, the largest things a browser sends; but for a backup, which has all pictures in it.
const MAX_BODY: usize = 1 << 20;
const MAX_BACKUP: usize = 32 << 20;
/// What locks a backup is sent beside the file, coded as in an address.
const PASSWORD: &str = "x-backup-password";
const READ_WITHIN: Duration = Duration::from_secs(10);
/// A backup, also over a weak Wi-Fi.
const READ_BACKUP_WITHIN: Duration = Duration::from_secs(120);
/// Asking a driver for its targets or to start pairing goes out to the device.
const DEVICE_WITHIN: Duration = Duration::from_secs(30);
const TOKEN_BYTES: usize = 16;

/// Everything one key's sitting knows: who signed in, and pairings under way. A new key starts a new sitting.
struct Sitting {
    key: String,
    tokens: HashSet<String>,
    pairings: HashMap<String, Box<dyn Pairer>>,
}

type Shared = Arc<Mutex<Sitting>>;

/// Listens while there is a key, stops while there is none.
pub(crate) async fn run(mut listen: watch::Receiver<Option<String>>, port: u16, actions: mpsc::UnboundedSender<UiAction>) {
    loop {
        let key = listen.borrow_and_update().clone();
        let Some(key) = key else {
            if listen.changed().await.is_err() {
                return;
            }
            continue;
        };
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        let listener = match TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("web configurator: cannot listen on {addr}: {e}");
                if listen.changed().await.is_err() {
                    return;
                }
                continue;
            }
        };
        tracing::info!("web configurator: listening on {addr}");
        let sitting: Shared = Arc::new(Mutex::new(Sitting { key, tokens: HashSet::new(), pairings: HashMap::new() }));
        loop {
            tokio::select! {
                changed = listen.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    tracing::info!("web configurator: stopped listening");
                    break;
                }
                accepted = listener.accept() => {
                    let Ok((stream, peer)) = accepted else { continue };
                    if !local(peer.ip()) {
                        tracing::warn!("web configurator: refused {peer}: not on the local network");
                        continue;
                    }
                    let (sitting, actions) = (sitting.clone(), actions.clone());
                    tokio::spawn(async move {
                        if let Err(e) = connection(stream, sitting, actions).await {
                            tracing::info!("web configurator: {peer}: {e}");
                        }
                    });
                }
            }
        }
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
    token: Option<String>,
    password: Option<String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    kind: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: &impl serde::Serialize) -> Self {
        Self { status, kind: "application/json", body: serde_json::to_vec(value).unwrap_or_default() }
    }

    fn error(status: u16, why: impl Into<String>) -> Self {
        Self::json(status, &json!({ "error": why.into() }))
    }
}

async fn connection(mut stream: TcpStream, sitting: Shared, actions: mpsc::UnboundedSender<UiAction>) -> anyhow::Result<()> {
    let request = read(&mut stream, &sitting).await?;
    let response = match request {
        Some(r) => route(r, &sitting, &actions).await,
        None => Response::error(400, "Bad request"),
    };
    let reason = match response.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        response.status,
        response.kind,
        response.body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&response.body).await?;
    Ok(())
}

async fn read(stream: &mut TcpStream, sitting: &Shared) -> anyhow::Result<Option<Request>> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let by = tokio::time::Instant::now() + READ_WITHIN;
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if raw.len() > MAX_HEAD {
            return Ok(None);
        }
        let n = tokio::time::timeout_at(by, stream.read(&mut chunk)).await??;
        if n == 0 {
            return Ok(None);
        }
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let (method, target) = (first.next().unwrap_or_default().to_string(), first.next().unwrap_or_default().to_string());
    let header = |name: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string());
    let length: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let token = header("authorization").and_then(|v| v.strip_prefix("Bearer ").map(str::to_string));
    // So much is only taken from who is signed in.
    let is_backup = target.starts_with("/api/backup/") && is_signed_in(token.as_ref(), sitting).await;
    if length > if is_backup { MAX_BACKUP } else { MAX_BODY } {
        return Ok(None);
    }
    let by = if is_backup { by + READ_BACKUP_WITHIN } else { by };
    let mut body = raw[head_end..].to_vec();
    while body.len() < length {
        let n = tokio::time::timeout_at(by, stream.read(&mut chunk)).await??;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    let (path, query) = target.split_once('?').map_or((target.clone(), String::new()), |(p, q)| (p.to_string(), q.to_string()));
    let password = header(PASSWORD).map(|p| decode(&p));
    Ok(Some(Request { method, path, query, token, password, body }))
}

async fn route(r: Request, sitting: &Shared, actions: &mpsc::UnboundedSender<UiAction>) -> Response {
    if r.method == "GET" && ["/", "/tune", "/sound"].contains(&r.path.as_str()) {
        let page = match r.path.as_str() {
            "/" => PAGE,
            "/tune" => TUNE_PAGE,
            _ => SOUND_PAGE,
        };
        return Response { status: 200, kind: "text/html; charset=utf-8", body: page.as_bytes().to_vec() };
    }
    if r.method == "GET" {
        if let Some((_, font)) = FONTS.iter().find(|(path, _)| *path == r.path) {
            return Response { status: 200, kind: "font/ttf", body: font.to_vec() };
        }
        if let Some((_, kind, file)) = ART.iter().find(|(path, ..)| *path == r.path) {
            return Response { status: 200, kind, body: file.to_vec() };
        }
        // The signs of apps that have several colours: `/art/netflix.svg`.
        if let Some(svg) = r.path.strip_prefix("/art/").and_then(|name| marks::sign(&format!("art:{}", name.strip_suffix(".svg")?))) {
            return Response { status: 200, kind: "image/svg+xml", body: svg.to_vec() };
        }
    }
    if !r.path.starts_with("/api/") {
        return Response::error(404, "Not found");
    }
    if r.method == "POST" && r.path == "/api/login" {
        return login(&r.body, sitting).await;
    }
    if !is_signed_in(r.token.as_ref(), sitting).await {
        return Response::error(401, "Sign in with the key shown on the remote");
    }
    if let Some(what) = r.path.strip_prefix("/api/backup/").map(str::to_string) {
        return match what.as_str() {
            "now" if r.method == "GET" => backup(&what, r, actions).await,
            "save" | "look" | "restore" | "undo" if r.method == "POST" => backup(&what, r, actions).await,
            _ => Response::error(404, "Not found"),
        };
    }
    let segments: Vec<&str> = r.path.trim_start_matches("/api/").split('/').collect();
    let body = || serde_json::from_slice::<Value>(&r.body).unwrap_or(Value::Null);
    match (r.method.as_str(), segments.as_slice()) {
        ("GET", ["config"]) => ask(actions, Call::Config).await,
        ("GET", ["tune"]) => Response::json(200, &crate::view::voice::tuning()),
        ("PUT", ["tune"]) => match serde_json::from_slice(&r.body).map_err(|e| e.to_string()).and_then(crate::view::voice::tune) {
            Ok(t) => Response::json(200, &t),
            Err(why) => Response::error(400, why),
        },
        ("GET", ["targets"]) => targets(&r.query, actions).await,
        ("POST", ["midi"]) => {
            let percent = r.query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == "volume").and_then(|(_, v)| v.parse::<u8>().ok()).unwrap_or(60);
            let file = r.body.clone();
            match tokio::task::spawn_blocking(move || audio::play_midi(&file, f32::from(percent.min(100)) / 100.0)).await {
                Ok(Ok(played)) => Response::json(200, &played),
                Ok(Err(why)) => Response::error(400, why),
                Err(e) => Response::error(500, e.to_string()),
            }
        }
        ("DELETE", ["midi"]) => match tokio::task::spawn_blocking(audio::stop).await {
            Ok(Ok(())) => Response::json(200, &Value::Null),
            Ok(Err(why)) => Response::error(500, why),
            Err(e) => Response::error(500, e.to_string()),
        },
        ("POST", ["integrations"]) => match body()["kind"].as_str() {
            Some(kind) => ask(actions, Call::Add(kind.to_string())).await,
            None => Response::error(400, "Say which kind to add"),
        },
        ("PUT", ["integrations", id]) => match body()["fields"].as_object() {
            Some(fields) => ask(actions, Call::Update(id.to_string(), fields.clone())).await,
            None => Response::error(400, "Send the fields to change"),
        },
        ("DELETE", ["integrations", id]) => ask(actions, Call::Remove(id.to_string())).await,
        ("PUT", ["integrations", id, "apps"]) => match serde_json::from_value(body()["apps"].clone()) {
            Ok(pins) => ask(actions, Call::Apps(id.to_string(), pins)).await,
            Err(_) => Response::error(400, "Send the apps to pin"),
        },
        ("GET", ["app-looks"]) => Response::json(200, &app_looks()),
        // An app by its target and its name: `/api/app-logo/app.com.netflix.ninja?name=Netflix`.
        ("GET", ["app-logo", target]) => {
            let name = param(&r.query, "name").unwrap_or_default();
            if let Some(logo) = marks::wordmark(&name) {
                return Response { status: 200, kind: if marks::is_png(logo) { "image/png" } else { "image/svg+xml" }, body: logo.to_vec() };
            }
            match icons::logo_name(&decode(target), &name).and_then(|what| icons::kept(&crate::app::session::data_dir(), &what)) {
                Some(body) => Response { status: 200, kind: "image/png", body },
                None => Response::error(404, "Its logo is not known yet"),
            }
        }
        ("GET", ["app-icon", target]) => match icons::kept(&crate::app::session::data_dir(), &decode(target)) {
            Some(body) => Response { status: 200, kind: "image/png", body },
            None => Response::error(404, "Its icon is not known yet"),
        },
        ("POST", ["pages"]) => ask(actions, Call::AddPage(body()["name"].as_str().unwrap_or_default().to_string())).await,
        ("PUT", ["pages", id]) => match serde_json::from_slice::<OwnPage>(&r.body) {
            Ok(page) => ask(actions, Call::Page(OwnPage { id: decode(id), ..page })).await,
            Err(e) => Response::error(400, e.to_string()),
        },
        ("DELETE", ["pages", id]) => ask(actions, Call::RemovePage(decode(id))).await,
        ("PUT", ["pages", id, "place"]) => match body()["to"].as_u64() {
            Some(to) => ask(actions, Call::MovePage(decode(id), to as usize)).await,
            None => Response::error(400, "Say which place"),
        },
        ("POST", ["try"]) => match serde_json::from_slice::<OwnTile>(&r.body) {
            Ok(tile) => ask(actions, Call::Try(tile)).await,
            Err(e) => Response::error(400, e.to_string()),
        },
        ("POST", ["integrations", id, "pair"]) => pair(id, sitting, actions).await,
        ("POST", ["integrations", id, "pair", "code"]) => code(id, body()["code"].as_str().unwrap_or_default(), sitting, actions).await,
        ("PUT", ["global", role]) => {
            let Some(role) = RoleName::parse(role) else { return Response::error(404, format!("There is no role {role}")) };
            #[derive(Deserialize)]
            struct Bind {
                driver: Option<String>,
                #[serde(default)]
                target: String,
            }
            match serde_json::from_slice::<Bind>(&r.body) {
                Ok(b) => ask(actions, Call::Bind(role, b.driver, b.target)).await,
                Err(e) => Response::error(400, e.to_string()),
            }
        }
        ("POST", ["inputs"]) => match serde_json::from_slice::<NewInput>(&r.body) {
            Ok(new) => ask(actions, Call::AddInput(new)).await,
            Err(e) => Response::error(400, e.to_string()),
        },
        ("POST", ["inputs", id, "logo"]) => {
            let file = param(&r.query, "file").unwrap_or_default();
            let bytes = r.body.clone();
            match tokio::task::spawn_blocking(move || logos::read(&bytes)).await {
                Ok(Ok(picture)) => ask(actions, Call::AddLogo { input: decode(id), file, picture }).await,
                Ok(Err(why)) => Response::error(400, why),
                Err(e) => Response::error(500, e.to_string()),
            }
        }
        ("GET", ["logos", id]) => match logos::png(&crate::app::session::data_dir(), &decode(id)) {
            Some(body) => Response { status: 200, kind: "image/png", body },
            None => Response::error(404, "There is no such logo"),
        },
        ("DELETE", ["logos", id]) => ask(actions, Call::RemoveLogo(decode(id))).await,
        // The picture is the body; what is to be done with it is in the query, as a browser sends it: `?file=beach.jpg&darker=10&pages=home,apps`.
        ("POST", ["backgrounds"]) => {
            let bytes = r.body.clone();
            match tokio::task::spawn_blocking(move || backgrounds::read(&bytes)).await {
                Ok(Ok(picture)) => {
                    let pages = param(&r.query, "pages").map(|p| p.split(',').filter(|p| !p.is_empty()).map(str::to_string).collect());
                    let set = BackgroundPatch { darker: param(&r.query, "darker").and_then(|d| d.parse().ok()), pages };
                    ask(actions, Call::AddBackground { file: param(&r.query, "file").unwrap_or_default(), set, picture }).await
                }
                Ok(Err(why)) => Response::error(400, why),
                Err(e) => Response::error(500, e.to_string()),
            }
        }
        ("GET", ["backgrounds", id]) => match backgrounds::FOLDER.read(&crate::app::session::data_dir(), &decode(id)) {
            Some(body) => Response { status: 200, kind: "image/jpeg", body },
            None => Response::error(404, "There is no such picture"),
        },
        ("PUT", ["backgrounds", id]) => match serde_json::from_slice::<BackgroundPatch>(&r.body) {
            Ok(patch) => ask(actions, Call::Background(decode(id), patch)).await,
            Err(e) => Response::error(400, e.to_string()),
        },
        ("DELETE", ["backgrounds", id]) => ask(actions, Call::RemoveBackground(decode(id))).await,
        ("DELETE", ["inputs", id]) => ask(actions, Call::RemoveInput(decode(id))).await,
        ("PUT", ["inputs", id]) => match serde_json::from_slice::<InputPatch>(&r.body) {
            Ok(patch) => ask(actions, Call::Input(decode(id), patch)).await,
            Err(e) => Response::error(400, e.to_string()),
        },
        _ => Response::error(404, "Not found"),
    }
}

async fn is_signed_in(token: Option<&String>, sitting: &Shared) -> bool {
    let s = sitting.lock().await;
    token.is_some_and(|t| s.tokens.contains(t))
}

/// What is done with a backup: telling what would be in one, saving one, looking into one, bringing that back, and undoing that.
async fn backup(what: &str, r: Request, actions: &mpsc::UnboundedSender<UiAction>) -> Response {
    if what == "undo" {
        return ask(actions, Call::Undo).await;
    }
    let Some(Answer::Backup(now, can_undo)) = call(actions, Call::Backup).await else { return Response::error(503, "r3cui is busy; try again") };
    if what == "now" {
        return Response::json(200, &json!({ "counts": now.counts(), "can_undo": can_undo }));
    }
    let password = r.password.unwrap_or_default();
    if what == "save" {
        if password.chars().count() < SHORTEST {
            return Response::error(400, format!("The password needs at least {SHORTEST} characters."));
        }
        return match tokio::task::spawn_blocking(move || now.locked(&password)).await {
            Ok(Ok(file)) if file.len() > MAX_BACKUP => Response::error(400, "This is more than one file can hold. Delete some of your pictures first."),
            Ok(Ok(file)) => Response { status: 200, kind: "application/octet-stream", body: file },
            Ok(Err(why)) => Response::error(500, why),
            Err(e) => Response::error(500, e.to_string()),
        };
    }
    let found = match tokio::task::spawn_blocking(move || Backup::unlocked(&r.body, &password)).await {
        Ok(Ok(found)) => found,
        Ok(Err(problem)) => return Response::error(400, problem.said()),
        Err(e) => return Response::error(500, e.to_string()),
    };
    match what {
        "look" => Response::json(200, &json!({ "made": found.made, "version": found.version, "there": found.counts(), "now": now.counts() })),
        _ => ask(actions, Call::Restore(Box::new(found))).await,
    }
}

async fn login(body: &[u8], sitting: &Shared) -> Response {
    let typed = serde_json::from_slice::<Value>(body).ok().and_then(|v| v["key"].as_str().map(str::to_string)).unwrap_or_default();
    let mut s = sitting.lock().await;
    if locked() {
        return Response::error(429, "Too many wrong keys. Wait a minute, then try again.");
    }
    if !same_key(&typed, &s.key) {
        missed();
        return Response::error(401, "That key is not the one on the remote");
    }
    cleared();
    let mut bytes = [0u8; TOKEN_BYTES];
    if getrandom::getrandom(&mut bytes).is_err() {
        return Response::error(500, "No randomness for a sign-in");
    }
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    s.tokens.insert(token.clone());
    Response::json(200, &json!({ "token": token }))
}

/// Has the session answer `call`.
async fn call(actions: &mpsc::UnboundedSender<UiAction>, call: Call) -> Option<Answer> {
    let (reply, answer) = oneshot::channel();
    actions.send(UiAction::Web(call, reply)).ok()?;
    answer.await.ok()
}

async fn ask(actions: &mpsc::UnboundedSender<UiAction>, c: Call) -> Response {
    match call(actions, c).await {
        Some(Answer::Config(config)) => Response::json(200, &config),
        Some(Answer::Done | Answer::Driver(_) | Answer::Asked(_)) => Response::json(200, &json!({})),
        Some(Answer::Failed(why)) => Response::error(400, why),
        Some(Answer::Backup(..)) => Response::error(500, "That is for no browser"),
        None => Response::error(503, "r3cui is busy; try again"),
    }
}

async fn driver(actions: &mpsc::UnboundedSender<UiAction>, id: &str) -> Result<Arc<dyn r3cui_sdk::api::Driver>, Response> {
    match call(actions, Call::Driver(id.to_string())).await {
        Some(Answer::Driver(d)) => Ok(d),
        Some(Answer::Failed(why)) => Err(Response::error(404, why)),
        _ => Err(Response::error(503, "r3cui is busy; try again")),
    }
}

async fn targets(query: &str, actions: &mpsc::UnboundedSender<UiAction>) -> Response {
    let (Some(id), Some(kind)) = (param(query, "driver"), param(query, "kind")) else { return Response::error(400, "Say which driver and kind") };
    let Ok(kind) = serde_json::from_value::<TargetKind>(Value::String(kind.clone())) else { return Response::error(400, format!("There is no target kind {kind}")) };
    let asked = match call(actions, Call::Ask(id.clone(), kind)).await {
        Some(Answer::Asked(targets)) => targets,
        Some(Answer::Failed(why)) => return Response::error(404, why),
        _ => return Response::error(503, "r3cui is busy; try again"),
    };
    let Ok(found) = tokio::time::timeout(DEVICE_WITHIN, asked).await else { return Response::error(504, "The integration did not answer in time") };
    let _ = call(actions, Call::Targets { driver: id, kind, targets: found.clone() }).await;
    Response::json(200, &found)
}

async fn pair(id: &str, sitting: &Shared, actions: &mpsc::UnboundedSender<UiAction>) -> Response {
    let d = match driver(actions, id).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let Some(start) = d.pair() else { return Response::error(400, "This integration does not pair") };
    match tokio::time::timeout(DEVICE_WITHIN, start).await {
        Ok(Ok(pairer)) => {
            // A code to approve elsewhere goes to the browser, which then asks for the verdict with no code.
            let shown = pairer.shown().map_or_else(|| json!({}), |s| json!({ "code": s.code, "page": s.page, "link": s.link }));
            sitting.lock().await.pairings.insert(id.to_string(), pairer);
            Response::json(200, &shown)
        }
        Ok(Err(e)) => Response::error(400, failure(e)),
        Err(_) => Response::error(504, "The device did not answer in time"),
    }
}

async fn code(id: &str, code: &str, sitting: &Shared, actions: &mpsc::UnboundedSender<UiAction>) -> Response {
    let Some(mut pairer) = sitting.lock().await.pairings.remove(id) else { return Response::error(400, "Start pairing first") };
    match pairer.finish(code).await {
        Ok(fields) => ask(actions, Call::Paired(id.to_string(), fields)).await,
        Err(e) => {
            let wrong = matches!(e, PairError::WrongCode);
            if wrong {
                sitting.lock().await.pairings.insert(id.to_string(), pairer);
            }
            Response::error(400, failure(e))
        }
    }
}

fn failure(e: PairError) -> String {
    match e {
        PairError::WrongCode => "Wrong code. Check the screen and try again.".into(),
        PairError::Failed(why) => why,
    }
}

/// What a query says for `name`.
fn param(query: &str, name: &str) -> Option<String> {
    query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| decode(v))
}

/// `%xx` escapes in a path segment or query value; `+` is a space in a query.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sitting() -> Shared {
        Arc::new(Mutex::new(Sitting { key: "ABCDE-FGHJK".into(), tokens: HashSet::new(), pairings: HashMap::new() }))
    }

    #[tokio::test]
    async fn the_key_signs_in_however_it_is_typed() {
        for typed in ["ABCDE-FGHJK", "abcde-fghjk", " abcde fghjk ", "ABCDEFGHJK"] {
            let s = sitting();
            let r = login(json!({ "key": typed }).to_string().as_bytes(), &s).await;
            assert_eq!(r.status, 200, "{typed:?}");
            assert_eq!(s.lock().await.tokens.len(), 1);
        }
    }

    #[test]
    fn what_a_query_says_is_read_by_its_name() {
        let query = "file=our%20beach%26sea.jpg&pages=home,apps&darker=-30";
        assert_eq!(["file", "pages", "darker", "page"].map(|n| param(query, n)), [Some("our beach&sea.jpg".into()), Some("home,apps".into()), Some("-30".into()), None]);
    }

    #[test]
    fn escapes_are_decoded() {
        assert_eq!(decode("media_player.amp"), "media_player.amp");
        assert_eq!(decode("HDMI%201"), "HDMI 1");
        assert_eq!(decode("a+b"), "a b");
        assert_eq!(decode("50%"), "50%");
    }
}
