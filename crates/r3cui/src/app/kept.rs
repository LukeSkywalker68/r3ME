//! The pictures the user uploads in the web configurator: read, whatever kind they are, and kept as files in the data
//! folder, each named after what is in it.

use std::io::Cursor;
use std::path::{Path, PathBuf};

const LONGEST_SIDE: u32 = 4096;
const LONGEST_NAME: usize = 32;

/// Where the pictures for one use are.
pub(crate) struct Folder {
    pub(crate) name: &'static str,
    /// What its files end in.
    pub(crate) ending: &'static str,
}

impl Folder {
    pub(crate) fn keep(&self, dir: &Path, id: &str, picture: &[u8]) -> std::io::Result<()> {
        let path = self.file(dir, id).ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir.join(self.name))?;
        // Whole or not at all: the remote may be switched off at any time.
        let half = path.with_extension("tmp");
        std::fs::write(&half, picture)?;
        std::fs::rename(half, path)
    }

    pub(crate) fn forget(&self, dir: &Path, id: &str) {
        if let Some(Err(e)) = self.file(dir, id).map(|path| crate::app::session::forget(&path)) {
            tracing::warn!("{}/{id}: {e}", self.name);
        }
    }

    /// The ids of all that are kept there.
    pub(crate) fn all(&self, dir: &Path) -> Vec<String> {
        let files = std::fs::read_dir(dir.join(self.name)).into_iter().flatten().flatten();
        files.filter_map(|file| Some(file.file_name().to_str()?.strip_suffix(self.ending)?.strip_suffix('.')?.to_string())).filter(|id| self.file(dir, id).is_some()).collect()
    }

    pub(crate) fn read(&self, dir: &Path, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.file(dir, id)?).ok()
    }

    /// Only what `id_of` makes leads to a file.
    pub(crate) fn file(&self, dir: &Path, id: &str) -> Option<PathBuf> {
        let is_one = id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit());
        is_one.then(|| dir.join(self.name).join(format!("{id}.{}", self.ending)))
    }
}

/// What tells one picture from another: FNV-1a.
pub(crate) fn id_of(picture: &[u8]) -> String {
    let hash = picture.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// Reads an uploaded picture. Takes a moment.
pub(crate) fn decode(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(LONGEST_SIDE), Some(LONGEST_SIDE));
    reader.limits(limits);
    reader.decode().map_err(|_| "The remote cannot read this picture. Use a PNG, JPG or WebP file.".to_string())
}

/// The name of an uploaded file as the name of its picture: "apple-tv_4k.png" is "apple tv 4k". One that has none is
/// `unnamed`.
pub(crate) fn named(file: &str, unnamed: &str) -> String {
    let stem = file.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = stem.rsplit_once('.').map_or(stem, |(name, _)| name);
    let words = stem.replace(['-', '_', '.'], " ");
    let name: String = words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST_NAME).collect();
    if name.is_empty() { unnamed.into() } else { name.trim_end().into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_kept_under_what_is_in_it_and_nothing_else_leads_to_a_file() {
        let dir = std::env::temp_dir().join(format!("r3cui-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (folder, id) = (Folder { name: "pictures", ending: "jpg" }, id_of(b"a picture"));
        assert_eq!((id.len(), id == id_of(b"a picture"), id == id_of(b"another")), (16, true, false));
        assert_eq!(folder.read(&dir, &id), None);
        folder.keep(&dir, &id, b"a picture").unwrap();
        assert_eq!(folder.read(&dir, &id).as_deref(), Some(&b"a picture"[..]));
        assert_eq!(folder.file(&dir, &id), Some(dir.join("pictures").join(format!("{id}.jpg"))));
        for bad in ["../../modules", "", "0123", "own:0123456789abcdef"] {
            assert!(folder.file(&dir, bad).is_none() && folder.keep(&dir, bad, b"x").is_err(), "{bad}");
        }
        folder.forget(&dir, &id);
        folder.forget(&dir, &id);
        assert_eq!(std::fs::read_dir(dir.join("pictures")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_picture_is_named_after_its_file() {
        for (file, name) in [("apple-tv_4k.png", "apple tv 4k"), ("C:\\logos\\Sony.Bravia.svg", "Sony Bravia"), ("shield", "shield"), (".png", "Logo"), ("", "Logo")] {
            assert_eq!(named(file, "Logo"), name);
        }
        assert_eq!(named(&"é".repeat(90), "Logo").chars().count(), LONGEST_NAME);
    }

    #[test]
    fn what_is_no_picture_or_far_too_large_is_refused_in_words() {
        assert!(decode(b"GIF89a, or so it says").unwrap_err().contains("PNG, JPG or WebP"));
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(LONGEST_SIDE + 1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert!(decode(png.get_ref()).is_err());
    }
}
