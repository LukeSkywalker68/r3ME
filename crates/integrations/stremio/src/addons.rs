//! Add-ons: where each is, and the lists and descriptions they give. An add-on's address may hold a key of the user's, so
//! none is ever logged: they go by name.

use crate::wire::{Catalog, Manifest, Meta, Metas, One};
use shelf::http::{escape, Error, Http, Request, Result};

/// The catalogue Stremio and Nuvio start with, which knows films and series by IMDb's numbers.
pub const CINEMETA: &str = "https://v3-cinemeta.strem.io/manifest.json";
const MANIFEST: &str = "/manifest.json";
/// A list is read this far: its best come first.
const ENOUGH: usize = 150;
const PAGES: usize = 4;

#[derive(Debug, Clone, Default)]
pub struct Addon {
    /// Its address, up to what is asked of it.
    pub base: String,
    pub manifest: Manifest,
}

/// The address of a manifest as people have it: copied from a page's button, it begins with `stremio://`.
pub fn manifest_url(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let (scheme, rest) = typed.split_once("://")?;
    let scheme = match scheme {
        "http" => "http",
        "https" | "stremio" | "nuvio" => "https",
        _ => return None,
    };
    let rest = rest.trim_end_matches('/');
    (!rest.is_empty()).then(|| if rest.contains(MANIFEST) { format!("{scheme}://{rest}") } else { format!("{scheme}://{rest}{MANIFEST}") })
}

impl Addon {
    pub fn new(manifest_url: &str, manifest: Manifest) -> Self {
        Self { base: manifest_url.split(MANIFEST).next().unwrap_or_default().to_string(), manifest }
    }

    pub async fn fetch(http: &Http, manifest_url: &str) -> Result<Self> {
        let manifest = http.json(Request::get(manifest_url)).await?;
        Ok(Self::new(manifest_url, manifest))
    }

    async fn page(&self, http: &Http, catalog: &Catalog, extra: &str) -> Result<Vec<Meta>> {
        let (kind, id) = (escape(&catalog.kind), escape(&catalog.id));
        let extra = if extra.is_empty() { String::new() } else { format!("/{extra}") };
        let answer = http.json::<Metas>(Request::get(format!("{}/catalog/{kind}/{id}{extra}.json", self.base))).await;
        // It is the key in the add-on's own address that is refused, and not the user's account.
        let answer = answer.map_err(|e| if e == Error::SignedOut { Error::Refused { status: 401, said: "This add-on refuses its key".into() } } else { e });
        Ok(answer?.metas)
    }

    /// The first titles of a list.
    pub async fn first(&self, http: &Http, catalog: &Catalog) -> Result<Vec<Meta>> {
        self.page(http, catalog, "").await
    }

    /// A list, as far as anybody goes in it.
    pub async fn list(&self, http: &Http, catalog: &Catalog) -> Result<Vec<Meta>> {
        let mut all = self.first(http, catalog).await?;
        for _ in 1..PAGES {
            if all.is_empty() || all.len() >= ENOUGH || !catalog.takes("skip") {
                break;
            }
            let more = self.page(http, catalog, &format!("skip={}", all.len())).await.unwrap_or_default();
            // One that does not know the wish gives the same again.
            let new: Vec<Meta> = more.into_iter().filter(|m| all.iter().all(|known| known.id != m.id)).collect();
            if new.is_empty() {
                break;
            }
            all.extend(new);
        }
        all.truncate(ENOUGH);
        Ok(all)
    }

    pub async fn search(&self, http: &Http, catalog: &Catalog, words: &str) -> Result<Vec<Meta>> {
        self.page(http, catalog, &format!("search={}", escape(words))).await
    }

    pub async fn meta(&self, http: &Http, kind: &str, id: &str) -> Result<Option<Meta>> {
        Ok(http.json::<One>(Request::get(format!("{}/meta/{}/{}.json", self.base, escape(kind), escape(id)))).await?.meta)
    }
}

/// Describes a title, by the first add-on that can.
pub async fn describe(http: &Http, addons: &[Addon], kind: &str, id: &str) -> Option<Meta> {
    for addon in addons.iter().filter(|a| a.manifest.describes(kind, id)) {
        match addon.meta(http, kind, id).await {
            Ok(Some(meta)) if !meta.id.is_empty() => return Some(meta),
            Ok(_) => {}
            Err(e) => tracing::debug!("{} on {id}: {e}", addon.manifest.name),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_add_ons_address_is_taken_as_people_copy_it() {
        for (typed, url) in [
            ("https://a.example/manifest.json", Some("https://a.example/manifest.json")),
            (" stremio://a.example/x=1/manifest.json ", Some("https://a.example/x=1/manifest.json")),
            ("http://192.168.1.5:7000/", Some("http://192.168.1.5:7000/manifest.json")),
            ("a.example", None),
            ("ftp://a", None),
            ("https://", None),
        ] {
            assert_eq!(manifest_url(typed).as_deref(), url, "{typed}");
        }
        assert_eq!(Addon::new("https://a.example/x=1/manifest.json", Manifest::default()).base, "https://a.example/x=1");
    }
}
