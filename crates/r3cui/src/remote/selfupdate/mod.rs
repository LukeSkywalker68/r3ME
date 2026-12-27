//! r3cui's own updates: what GitHub says the latest release is, fetching its archive and checking it. Putting the
//! archive on the remote is `remote::rest`.

use anyhow::{anyhow, bail, Context, Result};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Where this build's own releases are. Not r3cui's: its next release would take the Silo integration away again.
pub(crate) const REPO_PATH: &str = "github.com/LukeSkywalker68/r3ME";
/// The file in a release that the remote installs: `r3cui-<version>.tar.gz`, as `packaging/pack.sh` names it.
pub(crate) fn asset_name(version: &Version) -> String {
    format!("r3cui-{version}.tar.gz")
}
/// Overrides `LATEST_URL`: a stand-in for it in tests and on the desktop.
pub(crate) const LATEST_URL_ENV: &str = "UC_RELEASES_URL";
/// What the latest release says of itself (`packaging/latest.sh`), among its downloads: those are for anybody, as often
/// as they like.
const LATEST_URL: &str = "https://github.com/LukeSkywalker68/r3ME/releases/latest/download/latest.json";
/// GitHub's API says the same, and of a release without that file too. But it answers only 60 questions an hour from one
/// home network, whatever there asks them, so it comes second.
const API_URL: &str = "https://api.github.com/repos/LukeSkywalker68/r3ME/releases/latest";
const USER_AGENT: &str = "r3cui";
/// The longest pause GitHub asks for is an hour; anything beyond is the remote's clock being off.
const PAUSE_MOST: Duration = Duration::from_secs(3600);
/// Asked again no sooner than this, however short a pause it wants.
const PAUSE_LEAST: Duration = Duration::from_secs(60);
const DIGEST_PREFIX: &str = "sha256:";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const CHUNK: usize = 64 << 10;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Release {
    pub(crate) version: Version,
    /// The release's page, which the update screen shows as a QR code.
    pub(crate) page_url: String,
    pub(crate) published_at: String,
    pub(crate) size: u64,
    pub(crate) download_url: String,
    /// Lower-case hex.
    pub(crate) sha256: String,
}

/// Why it is not known which release is the latest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// GitHub is not to be reached from here.
    Unreachable,
    /// It got too many questions from this home network, and answers none for so long, if it says.
    TooMany(Option<Duration>),
    /// It answered, and not as it should.
    Odd,
}

#[derive(Deserialize)]
struct LatestJson {
    version: String,
    #[serde(default)]
    published_at: String,
    file: String,
    #[serde(default)]
    size: u64,
    sha256: String,
}

/// Reads a release's own `latest.json`.
fn parse_latest(json: &str) -> Result<Release> {
    let r: LatestJson = serde_json::from_str(json).context("latest.json is not what packaging/latest.sh writes")?;
    let version = tag_version(&r.version)?;
    let name = asset_name(&version);
    if r.file != name {
        bail!("the release's archive is {:?}, not {name}", r.file);
    }
    if r.sha256.len() != 64 || !r.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{name} has no checksum to check it against");
    }
    let page = |what: &str| format!("https://{REPO_PATH}/releases/{what}/v{version}");
    Ok(Release { page_url: page("tag"), download_url: format!("{}/{name}", page("download")), published_at: r.published_at, size: r.size, sha256: r.sha256.to_ascii_lowercase(), version })
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    #[serde(default)]
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

/// The version a tag names: `v0.2.0` or `0.2.0`.
pub(crate) fn tag_version(tag: &str) -> Result<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).with_context(|| format!("release tag {tag:?} is not a version"))
}

pub(crate) fn parse_release(json: &str) -> Result<Release> {
    let r: ReleaseJson = serde_json::from_str(json).context("the release is not what GitHub's API describes")?;
    if r.draft || r.prerelease {
        bail!("the latest release is a {}", if r.draft { "draft" } else { "prerelease" });
    }
    let version = tag_version(&r.tag_name)?;
    let name = asset_name(&version);
    let asset = r.assets.into_iter().find(|a| a.name == name).ok_or_else(|| anyhow!("the release has no {name}"))?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix(DIGEST_PREFIX))
        .ok_or_else(|| anyhow!("{name} has no checksum to check it against"))?
        .to_ascii_lowercase();
    Ok(Release { version, page_url: r.html_url, published_at: r.published_at, size: asset.size, download_url: asset.browser_download_url, sha256 })
}

/// The commit this build came from, 7 hex digits (`scripts/version.sh --commit`); empty outside a git checkout.
pub(crate) const COMMIT: &str = env!("R3CUI_COMMIT");

/// The version this build is, from `scripts/version.sh`: a release's own, or one with the commit after a `+`.
pub(crate) fn current_version() -> Version {
    Version::parse(env!("R3CUI_VERSION")).expect("scripts/version.sh gives semver")
}

/// The latest release, and whether it is newer than `running`. The commit after a `+` doesn't count: a build of a
/// release's own version is not behind it.
pub(crate) fn newer(release: Release, running: &Version) -> Option<Release> {
    release.version.cmp_precedence(running).is_gt().then_some(release)
}

/// Blocking: call from `spawn_blocking`.
pub(crate) fn fetch_latest() -> Result<Release, NoAnswer> {
    fetch_latest_from(&std::env::var(LATEST_URL_ENV).unwrap_or_else(|_| LATEST_URL.to_string()), API_URL)
}

fn fetch_latest_from(file: &str, api: &str) -> Result<Release, NoAnswer> {
    let release = match ask(file)? {
        Some(own_word) => parse_latest(&own_word),
        None => ask(api)?.ok_or_else(|| anyhow!("there is no release")).and_then(|json| parse_release(&json)),
    };
    release.map_err(|e| {
        tracing::warn!("the latest release: {e:#}");
        NoAnswer::Odd
    })
}

/// What is at `url`; `None` where there is nothing.
fn ask(url: &str) -> Result<Option<String>, NoAnswer> {
    let answer = ureq::get(url).set("User-Agent", USER_AGENT).timeout(CHECK_TIMEOUT).call();
    let unreachable = |e: &dyn std::fmt::Display| {
        tracing::warn!("asking {url}: {e}");
        NoAnswer::Unreachable
    };
    match answer {
        Ok(r) => r.into_string().map(Some).map_err(|e| unreachable(&e)),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(status, r)) => {
            tracing::warn!("asking {url}: HTTP {status}");
            let too_many = status == 429 || status == 403 && (r.header("x-ratelimit-remaining") == Some("0") || r.header("retry-after").is_some());
            Err(if too_many { NoAnswer::TooMany(pause(&r)) } else { NoAnswer::Odd })
        }
        Err(e @ ureq::Error::Transport(_)) => Err(unreachable(&e)),
    }
}

/// How long GitHub is to be left alone: it says for how long, or until when.
fn pause(answer: &ureq::Response) -> Option<Duration> {
    let number = |header: &str| answer.header(header)?.trim().parse::<u64>().ok();
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let wait = number("retry-after").or_else(|| number("x-ratelimit-reset").map(|at| at.saturating_sub(now())))?;
    Some(Duration::from_secs(wait)).filter(|wait| *wait <= PAUSE_MOST).map(|wait| wait.max(PAUSE_LEAST))
}

/// Writes the release's archive to `dest`, reporting (bytes so far, total) as it goes, and removes it again if its
/// checksum is not the one GitHub published. Blocking.
pub(crate) fn download(release: &Release, dest: &Path, mut progress: impl FnMut(u64, u64)) -> Result<()> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).with_context(|| i18n::trf("making {}", &[&dir.display()]))?;
    }
    let result = fetch_to(&release.download_url, dest, release.size, &mut progress).and_then(|sum| {
        if sum.eq_ignore_ascii_case(&release.sha256) {
            Ok(())
        } else {
            Err(anyhow!(i18n::trf("the download is damaged (checksum {}, expected {})", &[&sum, &release.sha256])))
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn fetch_to(url: &str, dest: &Path, expected: u64, progress: &mut impl FnMut(u64, u64)) -> Result<String> {
    let response = ureq::get(url).set("User-Agent", USER_AGENT).timeout(DOWNLOAD_TIMEOUT).call().with_context(|| i18n::trf("downloading {}", &[&url]))?;
    let total = response.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(expected);
    let mut reader = response.into_reader();
    let mut file = std::fs::File::create(dest).with_context(|| i18n::trf("writing {}", &[&dest.display()]))?;
    let (mut hash, mut done, mut buf) = (Sha256::new(), 0u64, vec![0u8; CHUNK]);
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress(done, total);
    }
    file.flush()?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Empties r3cui's own config and data folders (never the state folder, which the stock UI shares), leaving the
/// folders. What could not be removed is returned: the UI is on its way out, so that is no reason to stop.
pub(crate) fn wipe_own_files(folders: &[&Path]) -> Vec<String> {
    let mut failed = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let gone = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            if let Err(e) = gone {
                failed.push(format!("{}: {e}", path.display()));
            }
        }
    }
    failed
}

#[cfg(test)]
pub(crate) mod fake_http;

#[cfg(test)]
mod tests {
    use super::fake_http::{Canned, FakeHttp};
    use super::*;
    use serde_json::json;

    fn release_json(tag: &str, digest: Option<&str>, download: &str) -> String {
        json!({
            "tag_name": tag, "html_url": format!("https://github.com/jackhric/r3cui/releases/tag/{tag}"), "published_at": "2026-11-20T09:00:00Z",
            "assets": [
                {"name": "other.zip", "size": 1, "browser_download_url": "https://example.invalid/other.zip"},
                {"name": asset_name(&tag_version(tag).unwrap()), "size": 11, "browser_download_url": download, "digest": digest},
            ],
        })
        .to_string()
    }

    const HELLO_SHA: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

    #[test]
    fn tags_compare_as_semver() {
        let v = |s| tag_version(s).unwrap();
        assert!(v("v0.2.0") > v("0.1.9"));
        assert!(v("v0.10.0") > v("v0.9.0"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert_eq!(v("v1.2.3"), Version::new(1, 2, 3));
        assert!(tag_version("nightly").is_err());
    }

    #[test]
    fn a_release_is_read_for_its_archive_and_checksum() {
        let r = parse_release(&release_json("v0.2.0", Some(&format!("sha256:{}", HELLO_SHA.to_uppercase())), "https://x/r3cui-0.2.0.tar.gz")).unwrap();
        assert_eq!((r.version.to_string().as_str(), r.size, r.sha256.as_str()), ("0.2.0", 11, HELLO_SHA));
        assert_eq!(r.page_url, "https://github.com/jackhric/r3cui/releases/tag/v0.2.0");
        assert!(newer(r.clone(), &Version::new(0, 1, 0)).is_some());
        assert!(newer(r.clone(), &Version::new(0, 2, 0)).is_none());
        assert!(newer(r.clone(), &Version::new(0, 3, 0)).is_none());
        assert!(newer(r.clone(), &Version::parse("0.2.0+g1eb1474").unwrap()).is_none(), "a build of the release itself");
        assert!(newer(r, &Version::parse("0.1.0+g1eb1474").unwrap()).is_some());
    }

    #[test]
    fn this_build_knows_its_version_and_the_archive_is_named_for_it() {
        assert_eq!(current_version().to_string(), env!("R3CUI_VERSION"));
        assert_eq!(asset_name(&Version::new(0, 2, 0)), "r3cui-0.2.0.tar.gz");
    }

    #[test]
    fn a_release_that_cannot_be_installed_is_an_error() {
        assert!(parse_release(&release_json("v0.2.0", None, "u")).unwrap_err().to_string().contains("checksum"));
        assert!(parse_release(r#"{"tag_name":"v1.0.0","html_url":"u","assets":[]}"#).unwrap_err().to_string().contains("r3cui-1.0.0.tar.gz"));
        assert!(parse_release(r#"{"tag_name":"v1.0.0","html_url":"u","prerelease":true,"assets":[]}"#).is_err());
        assert!(parse_release("not json").is_err());
    }

    fn latest_json(version: &str, sha256: &str) -> String {
        json!({ "version": version, "published_at": "2026-12-28T09:00:00Z", "file": format!("r3cui-{version}.tar.gz"), "size": 11, "sha256": sha256 }).to_string()
    }

    #[test]
    fn a_releases_own_file_says_all_there_is_to_know() {
        let r = parse_latest(&latest_json("0.9.0", &HELLO_SHA.to_uppercase())).unwrap();
        assert_eq!((r.version.clone(), r.size, r.sha256.as_str(), r.published_at.as_str()), (Version::new(0, 9, 0), 11, HELLO_SHA, "2026-12-28T09:00:00Z"));
        assert_eq!(r.page_url, format!("https://{REPO_PATH}/releases/tag/v0.9.0"));
        assert_eq!(r.download_url, format!("https://{REPO_PATH}/releases/download/v0.9.0/r3cui-0.9.0.tar.gz"));
        for (broken, why) in [(latest_json("0.9.0", "ab"), "checksum"), (latest_json("nightly", HELLO_SHA), "not a version"), (latest_json("0.9.0", HELLO_SHA).replace("r3cui-", "../"), "archive"), ("<html>".into(), "latest.sh")] {
            assert!(parse_latest(&broken).unwrap_err().to_string().contains(why), "{broken}");
        }
    }

    /// The script that the release workflow runs, on an archive of eleven bytes.
    #[cfg(unix)]
    #[test]
    fn the_file_is_the_one_the_release_workflow_writes() {
        let dir = std::env::temp_dir().join(format!("r3cui-latest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("r3cui-0.9.0.tar.gz"), "hello world").unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/latest.sh");
        let run = |version: &str| std::process::Command::new(&script).arg(&dir).arg(version).output().unwrap();
        let written = run("0.9.0");
        let r = parse_latest(&String::from_utf8(written.stdout).unwrap()).unwrap();
        assert_eq!((r.size, r.sha256.as_str(), r.published_at.len()), (11, HELLO_SHA, "2026-12-28T09:00:00Z".len()));
        assert!(!run("1.0.0").status.success(), "there is no such archive");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_api_is_asked_only_about_a_release_without_the_file() {
        let http = FakeHttp::start(vec![
            // Where GitHub's own address for the latest release leads.
            Canned::answer("GET", "/latest.json", 302, "").with("Location", "/v0.9.0/latest.json"),
            Canned::ok("/v0.9.0/latest.json", latest_json("0.9.0", HELLO_SHA)),
            Canned::ok("/api", release_json("v0.3.0", Some("sha256:ab"), "u")),
        ]);
        assert_eq!(fetch_latest_from(&http.url("/latest.json"), &http.url("/api")).unwrap().version, Version::new(0, 9, 0));
        assert_eq!(http.requests().iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), ["/latest.json", "/v0.9.0/latest.json"]);
        assert_eq!(http.requests()[1].header("user-agent"), Some(USER_AGENT));
        assert_eq!(fetch_latest_from(&http.url("/none"), &http.url("/api")).unwrap().version, Version::new(0, 3, 0));
        assert_eq!(fetch_latest_from(&http.url("/none"), &http.url("/none")), Err(NoAnswer::Odd));
    }

    #[test]
    fn why_there_is_no_answer_and_for_how_long() {
        let soon = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 540;
        let limited = |name: &'static str| Canned::answer("GET", name, 403, "{}").with("X-RateLimit-Remaining", "0");
        let http = FakeHttp::start(vec![
            limited("/until").with("X-RateLimit-Reset", soon.to_string()),
            limited("/clock-off").with("X-RateLimit-Reset", (soon + 90_000).to_string()),
            limited("/over").with("X-RateLimit-Reset", (soon - 600).to_string()),
            Canned::answer("GET", "/for", 429, "").with("Retry-After", "120"),
            Canned::answer("GET", "/refused", 403, ""),
            Canned::answer("GET", "/down", 502, ""),
            Canned::ok("/page", "<html>"),
        ]);
        let why = |path: &str| fetch_latest_from(&http.url(path), &http.url("/none")).unwrap_err();
        let NoAnswer::TooMany(Some(wait)) = why("/until") else { panic!("it says until when") };
        assert!((530..=540).contains(&wait.as_secs()), "{wait:?}");
        assert_eq!([why("/clock-off"), why("/over"), why("/for")], [NoAnswer::TooMany(None), NoAnswer::TooMany(Some(PAUSE_LEAST)), NoAnswer::TooMany(Some(Duration::from_secs(120)))]);
        assert_eq!([why("/refused"), why("/down"), why("/page")], [NoAnswer::Odd; 3]);
        let gone = http.url("/until");
        drop(http);
        assert_eq!(fetch_latest_from(&gone, &gone), Err(NoAnswer::Unreachable));
    }

    #[test]
    fn wiping_empties_the_folders_and_keeps_them() {
        let root = std::env::temp_dir().join(format!("r3cui-wipe-{}", std::process::id()));
        let (config, data, state) = (root.join("config"), root.join("data"), root.join("state"));
        for dir in [&config, &data, &state] {
            std::fs::create_dir_all(dir.join("nested")).unwrap();
            std::fs::write(dir.join("file"), "x").unwrap();
            std::fs::write(dir.join("nested/file"), "x").unwrap();
        }
        assert!(wipe_own_files(&[&config, &data, &root.join("missing")]).is_empty());
        assert_eq!(std::fs::read_dir(&config).unwrap().count() + std::fs::read_dir(&data).unwrap().count(), 0);
        assert!(state.join("nested/file").exists(), "the state folder is not r3cui's to empty");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_download_is_checked_against_the_published_checksum() {
        let http = FakeHttp::start(vec![Canned::ok("/a.tar.gz", "hello world")]);
        let dir = std::env::temp_dir().join(format!("r3cui-dl-{}", std::process::id()));
        let dest = dir.join("a.tar.gz");
        let release = Release {
            version: Version::new(0, 2, 0),
            page_url: String::new(),
            published_at: String::new(),
            size: 11,
            download_url: http.url("/a.tar.gz"),
            sha256: HELLO_SHA.into(),
        };
        let mut last = (0, 0);
        download(&release, &dest, |done, total| last = (done, total)).unwrap();
        assert_eq!((std::fs::read(&dest).unwrap(), last), (b"hello world".to_vec(), (11, 11)));

        let tampered = Release { sha256: "0".repeat(64), ..release };
        let err = download(&tampered, &dest, |_, _| {}).unwrap_err();
        assert!(err.to_string().contains("damaged"), "{err}");
        assert!(!dest.exists(), "a damaged archive is not kept");
        let _ = std::fs::remove_dir_all(dir);
    }
}
