//! Everything the user has set up, in one file that their password locks: logins are in it. The web configurator hands it out and
//! takes it back; what was there before is kept beside, so that it can be undone.

use crate::app::{backgrounds, logos, prefs};
use crate::app::kept::Folder;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use host::config::KNOWN_FILE;
use host::Modules;
use ring::{aead, pbkdf2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::num::NonZeroU32;
use std::path::Path;

/// What was there before the last one was brought back.
pub(crate) const BEFORE: &str = "before-backup.json";
/// A password has to have so many characters.
pub(crate) const SHORTEST: usize = 8;

/// How the file begins, with the number of its form.
const MAGIC: &[u8] = b"R3ME backup 1\n";
const SALT: usize = 16;
/// How often the password goes through the mill. It is written in the file, and more than `MOST_ROUNDS` nobody waits for.
const ROUNDS: u32 = 600_000;
const MOST_ROUNDS: u32 = 10_000_000;
const HEAD: usize = MAGIC.len() + 4 + SALT + aead::NONCE_LEN;

/// The files as they are, and the folders with pictures in them.
const FILES: [&str; 3] = [KNOWN_FILE, prefs::FILE, clock::FILE];
const FOLDERS: [Folder; 2] = [logos::FOLDER, backgrounds::FOLDER];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Backup {
    /// The version of R3ME it was made with, and when, in seconds since 1970.
    pub(crate) version: String,
    pub(crate) made: u64,
    pub(crate) modules: Modules,
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// By folder and id, as base64.
    #[serde(default)]
    pictures: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Problem {
    NoBackup,
    Later,
    Password,
    Broken,
}

impl Problem {
    pub(crate) fn said(self) -> &'static str {
        match self {
            Self::NoBackup => "This is no backup of R3ME.",
            Self::Later => "This backup was made by a later version of R3ME. Update the remote first.",
            Self::Password => "That is not the password of this backup, or the file is damaged.",
            Self::Broken => "This backup cannot be read.",
        }
    }
}

/// What there is of each kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Count {
    /// In English, for the web configurator; the remote has it in its own language.
    pub(crate) name: &'static str,
    pub(crate) count: usize,
}

impl Backup {
    /// All that is set up now: `modules`, and what is kept beside them in `dir`.
    pub(crate) fn of(dir: &Path, modules: &Modules, version: &str) -> Self {
        let files = FILES.iter().filter_map(|name| Some((name.to_string(), std::fs::read_to_string(dir.join(name)).ok()?))).collect();
        let pictures = FOLDERS.iter().map(|folder| (folder.name.to_string(), folder.all(dir).into_iter().filter_map(|id| Some((id.clone(), BASE64.encode(folder.read(dir, &id)?)))).collect())).collect();
        let made = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Self { version: version.into(), made, modules: modules.clone(), files, pictures }
    }

    /// The file that holds it. Takes a moment.
    pub(crate) fn locked(&self, password: &str) -> Result<Vec<u8>, String> {
        let mut head = MAGIC.to_vec();
        head.extend(ROUNDS.to_be_bytes());
        let mut random = [0; SALT + aead::NONCE_LEN];
        getrandom::getrandom(&mut random).map_err(|e| e.to_string())?;
        head.extend(random);
        let mut all = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        key(password, &random[..SALT], ROUNDS).seal_in_place_append_tag(nonce(&random[SALT..]), aead::Aad::from(&head), &mut all).map_err(|_| "It could not be locked.".to_string())?;
        head.extend(all);
        Ok(head)
    }

    /// What is in such a file. Takes a moment.
    pub(crate) fn unlocked(file: &[u8], password: &str) -> Result<Self, Problem> {
        if !file.starts_with(MAGIC) {
            return Err(if file.starts_with(b"R3ME backup ") { Problem::Later } else { Problem::NoBackup });
        }
        if file.len() < HEAD + aead::AES_256_GCM.tag_len() {
            return Err(Problem::Broken);
        }
        let (head, locked) = file.split_at(HEAD);
        let (rounds, random) = head[MAGIC.len()..].split_at(4);
        let rounds = u32::from_be_bytes(rounds.try_into().expect("four of them"));
        if !(1..=MOST_ROUNDS).contains(&rounds) {
            return Err(Problem::Broken);
        }
        let mut all = locked.to_vec();
        let open = key(password, &random[..SALT], rounds).open_in_place(nonce(&random[SALT..]), aead::Aad::from(head), &mut all).map_err(|_| Problem::Password)?;
        serde_json::from_slice(open).map_err(|_| Problem::Broken)
    }

    /// Puts what is beside the modules in its place, in `dir`, and takes away those files it does not have. Pictures that are there
    /// and not in it stay for now: `forget_others`.
    pub(crate) fn put(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        for name in FILES {
            match self.files.get(name) {
                Some(text) => write(&dir.join(name), text.as_bytes())?,
                None => crate::app::session::forget(&dir.join(name))?,
            }
        }
        for folder in FOLDERS {
            for (id, picture) in self.pictures.get(folder.name).into_iter().flatten() {
                let picture = BASE64.decode(picture).map_err(std::io::Error::other)?;
                folder.keep(dir, id, &picture)?;
            }
        }
        Ok(())
    }

    /// Puts it in place of `now`, which is all there is in `dir`, and keeps that as what was there before. Where not all of it can
    /// be written, `now` is there again.
    pub(crate) fn replace(&self, now: &Self, dir: &Path) -> std::io::Result<()> {
        self.put(dir).and_then(|()| now.keep_as_before(dir)).inspect_err(|_| {
            if let Err(e) = now.put(dir) {
                tracing::error!("what was there before a backup: {e}");
            }
        })
    }

    /// Deletes the pictures `modules` does not list: nothing else would.
    pub(crate) fn forget_others(modules: &Modules, dir: &Path) {
        let listed: Vec<&str> = modules.logos.iter().filter_map(|l| l.id.strip_prefix(marks::OWN)).chain(modules.backgrounds.iter().map(|b| b.id.as_str())).collect();
        for folder in FOLDERS {
            folder.all(dir).iter().filter(|id| !listed.contains(&id.as_str())).for_each(|id| folder.forget(dir, id));
        }
    }

    /// Keeps it as what was there before. It stays in the folder that has all of it anyway, so it is not locked.
    pub(crate) fn keep_as_before(&self, dir: &Path) -> std::io::Result<()> {
        write(&dir.join(BEFORE), &serde_json::to_vec(self)?)
    }

    pub(crate) fn before(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join(BEFORE)).ok()?).ok()
    }

    pub(crate) fn counts(&self) -> [Count; 6] {
        let m = &self.modules;
        let (channels, apps): (Vec<_>, Vec<_>) = m.pins.values().flatten().partition(|p| p.target.starts_with(livetv::driver::CHANNEL));
        let count = |name, count| Count { name, count };
        [
            count("Devices and logins", m.drivers.len()),
            count("Activities, inputs and apps", m.inputs.len() + apps.len()),
            count("Your own pages", m.pages.len()),
            count("Favourite channels", channels.len()),
            count("Learned keys", m.drivers.values().map(|d| d.taught().count()).sum()),
            count("Logos and backgrounds", m.logos.len() + m.backgrounds.len()),
        ]
    }
}

/// Written beside and renamed over, so a power loss leaves the old file or the new one.
fn write(path: &Path, all: &[u8]) -> std::io::Result<()> {
    let mut half = path.as_os_str().to_owned();
    half.push(".tmp");
    let mut file = std::fs::File::create(&half)?;
    file.write_all(all)?;
    file.sync_all()?;
    std::fs::rename(half, path)
}

fn key(password: &str, salt: &[u8], rounds: u32) -> aead::LessSafeKey {
    let mut key = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds).expect("checked"), salt, password.as_bytes(), &mut key);
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).expect("as long as it is to be"))
}

/// Each file has a key of its own, by its salt, so none is used twice with it.
fn nonce(bytes: &[u8]) -> aead::Nonce {
    aead::Nonce::try_assume_unique_for_key(bytes).expect("as long as it is to be")
}

#[cfg(test)]
mod tests {
    use super::*;
    use host::config::MODULES_FILE;
    use host::{OwnPage, Pin};

    fn a_place(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("r3cui-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_up(dir: &Path) -> Modules {
        let mut m = Modules::default();
        m.add_driver("shield", serde_json::from_str(r#"{"host":"tv.local","key_pem":"a secret"}"#).unwrap());
        m.add_driver("livetv", Default::default());
        m.set_code("shield", "key.power", Some("code"));
        let pin = |target: &str| Pin { target: target.into(), name: "x".into() };
        m.set_pins("shield", vec![pin("app.a"), pin("app.b")]);
        m.set_pins("livetv", vec![pin("channel.News\u{1f}One")]);
        m.pages.push(OwnPage::default());
        m.add_logo("own:0123456789abcdef", "Mine");
        logos::FOLDER.keep(dir, "0123456789abcdef", b"a logo").unwrap();
        std::fs::write(dir.join(prefs::FILE), r#"{"sound":true}"#).unwrap();
        m
    }

    #[test]
    fn all_of_it_comes_back_with_the_password_and_nothing_without() {
        let (here, there) = (a_place("here"), a_place("there"));
        let all = Backup::of(&here, &set_up(&here), "0.25.0");
        let file = all.locked("correct horse").unwrap();
        for plain in ["tv.local", "a secret", "shield", "channel"] {
            assert!(!file.windows(plain.len()).any(|w| w == plain.as_bytes()), "{plain} can be read in it");
        }
        assert_ne!(file, all.locked("correct horse").unwrap(), "no two are alike");
        let back = Backup::unlocked(&file, "correct horse").unwrap();
        assert_eq!(back, all);
        back.put(&there).unwrap();
        assert_eq!(logos::FOLDER.read(&there, "0123456789abcdef").as_deref(), Some(&b"a logo"[..]));
        assert_eq!(std::fs::read_to_string(there.join(prefs::FILE)).unwrap(), r#"{"sound":true}"#);
        assert!(!there.join(MODULES_FILE).exists(), "the session saves those");
        assert_eq!(back.counts().map(|c| c.count), [2, 2, 1, 1, 1, 1]);

        let problem = |file: &[u8], password| Backup::unlocked(file, password).unwrap_err();
        assert_eq!(problem(&file, "correct horsf"), Problem::Password);
        let mut bent = file.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert_eq!(problem(&bent, "correct horse"), Problem::Password);
        let mut endless = file.clone();
        endless[MAGIC.len()..MAGIC.len() + 4].fill(0xFF);
        assert_eq!(problem(&endless, "correct horse"), Problem::Broken, "nobody waits for that");
        assert_eq!((problem(b"PK\x03\x04", "x"), problem(b"R3ME backup 2\n...", "x"), problem(&file[..40], "x")), (Problem::NoBackup, Problem::Later, Problem::Broken));
        [here, there].iter().for_each(|dir| std::fs::remove_dir_all(dir).unwrap());
    }

    #[test]
    fn a_file_leads_nowhere_else() {
        let dir = a_place("names");
        let mut odd = Backup { files: [("../out.json".to_string(), "x".to_string()), ("modules.json".into(), "x".into())].into(), ..Backup::default() };
        odd.put(&dir).unwrap();
        assert!(!dir.parent().unwrap().join("out.json").exists() && !dir.join(MODULES_FILE).exists());
        odd.pictures = [("logos".to_string(), [("../../x".to_string(), BASE64.encode("x"))].into())].into();
        assert!(odd.put(&dir).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_was_there_before_is_kept() {
        let dir = a_place("before");
        assert!(Backup::before(&dir).is_none());
        let all = Backup::of(&dir, &set_up(&dir), "0.25.0");
        // Brought back where there is more by now: what is not in it goes, and comes again with the one from before.
        let later = {
            let mut m = all.modules.clone();
            m.logos.clear();
            m.add_logo("own:fedcba9876543210", "Another");
            logos::FOLDER.keep(&dir, "fedcba9876543210", b"another logo").unwrap();
            std::fs::write(dir.join(KNOWN_FILE), "{}").unwrap();
            std::fs::write(dir.join(prefs::FILE), r#"{"sound":false}"#).unwrap();
            Backup::forget_others(&m, &dir);
            Backup::of(&dir, &m, "0.25.0")
        };
        assert_eq!(logos::FOLDER.all(&dir), ["fedcba9876543210"]);
        let is_there = |b: &Backup| { Backup::forget_others(&b.modules, &dir); let now = Backup::of(&dir, &b.modules, "0.25.0"); (now.files, now.pictures) == (b.files.clone(), b.pictures.clone()) };
        all.replace(&later, &dir).unwrap();
        assert!(is_there(&all) && !dir.join(KNOWN_FILE).exists());
        assert_eq!(Backup::before(&dir).as_ref(), Some(&later));
        later.replace(&all, &dir).unwrap();
        assert!(is_there(&later));
        // One that cannot be written whole changes nothing, and what was kept before stays.
        let mut bent = all.clone();
        bent.pictures = [("logos".to_string(), [("0123456789abcdef".to_string(), "no base64!".to_string())].into())].into();
        assert!(bent.replace(&later, &dir).is_err() && is_there(&later));
        assert_eq!(Backup::before(&dir), Some(all));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
