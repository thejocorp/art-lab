//! Stock search ("user have the choice to first use a quick search for stock images before they use AI
//! to generate"). One route asks the free picture sites at once, from the server, and mixes what they send. A site
//! that needs a key and has none is skipped; one that fails does not stop the others. "Save to the gallery"
//! downloads the full picture into the picture store, as an upload does, and keeps the credit beside it.
//! Each site's rules (docs read 11 Nov 2026) are noted where its call is made. The thumbnails load in the browser
//! straight from each site, as Unsplash requires and the others allow for showing results.

use crate::api::ApiError;
use crate::state::Shared;
use artlab_core::{Licence, Provenance, SourceKind};
use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Results per site and page: Openverse gives anonymous callers 20 at most, the others follow.
const PER: usize = 20;
/// The app's own name, nothing about the user (Poly Haven and Wikimedia want a name that is not a library's default).
const UA: &str = concat!(
    "ArtLab/",
    env!("CARGO_PKG_VERSION"),
    " (self-hosted picture search) reqwest"
);
/// Pixabay wants every answer kept 24 hours; the others are asked less often that way too.
const KEEP: Duration = Duration::from_secs(24 * 3600);
/// The upload's own limit.
const MAX_BYTES: usize = 40 * 1024 * 1024;
/// Unsplash: every link back to it carries these.
const UTM: &str = "utm_source=art_lab&utm_medium=referral";

pub struct Service {
    pub key: &'static str,
    pub name: &'static str,
    /// The field of its saved key (live/keys.rs); None: no key needed.
    pub needs: Option<&'static str>,
    /// The area whose Search room asks it.
    pub area: &'static str,
}

pub const SERVICES: &[Service] = &[
    Service {
        key: "openverse",
        name: "Openverse",
        needs: None,
        area: "images",
    },
    Service {
        key: "met",
        name: "The Met",
        needs: None,
        area: "images",
    },
    Service {
        key: "wikimedia",
        name: "Wikimedia Commons",
        needs: None,
        area: "images",
    },
    Service {
        key: "unsplash",
        name: "Unsplash",
        needs: Some("access_key"),
        area: "images",
    },
    Service {
        key: "pexels",
        name: "Pexels",
        needs: Some("api_key"),
        area: "images",
    },
    Service {
        key: "pixabay",
        name: "Pixabay",
        needs: Some("api_key"),
        area: "images",
    },
    Service {
        key: "polyhaven",
        name: "Poly Haven",
        needs: None,
        area: "3d",
    },
];

/// One picture found. `full` is what "Save to the gallery" downloads (empty: nothing to save).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Hit {
    pub service: String,
    pub site: String,
    pub id: String,
    pub title: String,
    pub author: String,
    pub author_url: String,
    pub page: String,
    pub thumb: String,
    pub full: String,
    /// The licence in plain words.
    pub licence: String,
    pub licence_url: String,
    pub commercial: bool,
    /// A ready credit line when the site gives one (Openverse).
    #[serde(skip)]
    pub credit: String,
    /// Unsplash: the download ping, called when a picture is saved.
    #[serde(skip)]
    pub track: String,
}

fn hit(service: &str, site: &str) -> Hit {
    Hit {
        service: service.into(),
        site: site.into(),
        ..Default::default()
    }
}

// ---- reading the answers ------------------------------------------------------------------------------

fn s(v: &Value, path: &[&str]) -> String {
    let at = path.iter().fold(v, |v, p| &v[*p]);
    match at {
        Value::String(x) => x.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn arr<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn usable(h: &Hit) -> bool {
    !h.id.is_empty() && h.thumb.starts_with("https://")
}

fn first(a: String, b: String) -> String {
    if a.is_empty() {
        b
    } else {
        a
    }
}

/// Text out of a bit of HTML (Wikimedia's artist field is a link).
/// Commons puts whole paragraphs into the author field; a name fits in 60 letters.
fn short(name: &str) -> String {
    let name = name.trim();
    if name.chars().count() <= 60 {
        return name.to_string();
    }
    let cut: String = name.chars().take(60).collect();
    format!("{}...", cut.trim_end())
}

fn strip_tags(h: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in h.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A licence's short name ("CC BY-SA 4.0", "CC0", "Public domain") in plain words, and whether it allows selling.
pub fn plain(name: &str) -> (String, bool) {
    let name = name.trim();
    if name.is_empty() {
        return ("Read the licence on the page".into(), false);
    }
    let low = name.to_lowercase();
    let w: Vec<&str> = low
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|x| !x.is_empty())
        .collect();
    let has = |t: &str| w.contains(&t);
    let nc = has("nc");
    let what = if has("cc0") || has("pdm") || low.contains("public domain") {
        "Free for any use"
    } else if has("by") {
        match (nc, has("sa"), has("nd")) {
            (false, false, false) => "Free to use with credit",
            (false, true, _) => "Free to use with credit, and changes are shared under the same licence",
            (false, false, true) => "Free to use with credit, without changes",
            (true, true, _) => "Free for non-commercial use with credit, and changes are shared under the same licence",
            (true, false, true) => "Free for non-commercial use with credit, without changes",
            (true, false, false) => "Free for non-commercial use with credit",
        }
    } else {
        // shortcut: only Creative Commons and public domain are put in words, the rest is named; add more when seen
        return (format!("Read the licence on the page ({name})"), false);
    };
    (format!("{what} ({name})"), !nc)
}

/// Openverse, GET https://api.openverse.org/v1/images/ (no key): `results[]` with title, creator, creator_url,
/// foreign_landing_url, url, thumbnail, license, license_version, license_url and a ready `attribution`.
pub fn openverse(v: &Value) -> Vec<Hit> {
    arr(v, "results")
        .map(|r| {
            let code = s(r, &["license"]);
            let short = match code.as_str() {
                "cc0" => "CC0".to_string(),
                "pdm" => "Public Domain Mark".to_string(),
                c => format!("CC {}", c.to_uppercase()),
            };
            let (licence, commercial) = plain(&format!("{short} {}", s(r, &["license_version"])));
            Hit {
                id: s(r, &["id"]),
                title: s(r, &["title"]),
                author: s(r, &["creator"]),
                author_url: s(r, &["creator_url"]),
                page: s(r, &["foreign_landing_url"]),
                thumb: s(r, &["thumbnail"]),
                full: s(r, &["url"]),
                licence,
                licence_url: s(r, &["license_url"]),
                commercial,
                credit: s(r, &["attribution"]),
                ..hit("openverse", "Openverse")
            }
        })
        .filter(usable)
        .collect()
}

/// The Met, GET /public/collection/v1.1/search (v1 was retired on 1 Oct 2026): only `objectIDs`.
pub fn met_ids(v: &Value) -> Vec<u64> {
    arr(v, "objectIDs")
        .filter_map(Value::as_u64)
        .take(PER)
        .collect()
}

/// The Met, GET /public/collection/v1/objects/{id}: only public domain works with a picture are kept.
pub fn met_object(v: &Value) -> Option<Hit> {
    let h = Hit {
        id: s(v, &["objectID"]),
        title: s(v, &["title"]),
        author: s(v, &["artistDisplayName"]),
        author_url: s(v, &["artistULAN_URL"]),
        page: s(v, &["objectURL"]),
        thumb: s(v, &["primaryImageSmall"]),
        full: first(s(v, &["primaryImage"]), s(v, &["primaryImageSmall"])),
        licence: "Free for any use (public domain)".into(),
        commercial: true,
        ..hit("met", "The Met")
    };
    (v["isPublicDomain"] == json!(true) && usable(&h)).then_some(h)
}

/// Wikimedia Commons, the Action API with generator=search in the file namespace and prop=imageinfo with
/// extmetadata. `query.pages` is not in search order: `index` is. Only pictures the gallery takes are kept.
pub fn wikimedia(v: &Value) -> Vec<Hit> {
    let mut pages: Vec<&Value> = arr(&v["query"], "pages").collect();
    pages.sort_by_key(|p| p["index"].as_i64().unwrap_or(i64::MAX));
    pages
        .into_iter()
        .filter_map(|p| {
            let i = &p["imageinfo"][0];
            if !matches!(
                s(i, &["mime"]).as_str(),
                "image/jpeg" | "image/png" | "image/webp" | "image/gif"
            ) {
                return None;
            }
            let m = &i["extmetadata"];
            let (licence, commercial) = plain(&s(m, &["LicenseShortName", "value"]));
            let file = s(p, &["title"]);
            let file = file.trim_start_matches("File:");
            let file = file.rsplit_once('.').map_or(file, |(n, _)| n);
            Some(Hit {
                id: s(p, &["pageid"]),
                title: first(
                    strip_tags(&s(m, &["ObjectName", "value"])),
                    file.to_string(),
                ),
                author: short(&strip_tags(&s(m, &["Artist", "value"]))),
                page: s(i, &["descriptionurl"]),
                thumb: s(i, &["thumburl"]),
                full: s(i, &["url"]),
                licence,
                licence_url: s(m, &["LicenseUrl", "value"]),
                commercial,
                ..hit("wikimedia", "Wikimedia Commons")
            })
        })
        .filter(usable)
        .collect()
}

fn utm(u: &str) -> String {
    if u.is_empty() {
        String::new()
    } else {
        format!("{u}{}{UTM}", if u.contains('?') { '&' } else { '?' })
    }
}

/// Unsplash, GET https://api.unsplash.com/search/photos with "Authorization: Client-ID <key>".
pub fn unsplash(v: &Value) -> Vec<Hit> {
    arr(v, "results")
        .map(|r| {
            let id = s(r, &["id"]);
            let ping = s(r, &["links", "download_location"]);
            Hit {
                title: first(s(r, &["description"]), s(r, &["alt_description"])),
                author: s(r, &["user", "name"]),
                author_url: utm(&s(r, &["user", "links", "html"])),
                page: utm(&s(r, &["links", "html"])),
                thumb: s(r, &["urls", "small"]),
                full: s(r, &["urls", "full"]),
                licence: "Free to use under the Unsplash License".into(),
                commercial: true,
                // the documented endpoint when the answer does not carry its own address
                track: if ping.starts_with("https://api.unsplash.com/") {
                    ping
                } else {
                    format!("https://api.unsplash.com/photos/{id}/download")
                },
                id,
                ..hit("unsplash", "Unsplash")
            }
        })
        .filter(usable)
        .collect()
}

/// Pexels, GET https://api.pexels.com/v1/search with "Authorization: <key>".
pub fn pexels(v: &Value) -> Vec<Hit> {
    arr(v, "photos")
        .map(|r| Hit {
            id: s(r, &["id"]),
            title: s(r, &["alt"]),
            author: s(r, &["photographer"]),
            author_url: s(r, &["photographer_url"]),
            page: s(r, &["url"]),
            thumb: s(r, &["src", "medium"]),
            full: s(r, &["src", "original"]),
            licence: "Free to use under the Pexels License".into(),
            commercial: true,
            ..hit("pexels", "Pexels")
        })
        .filter(usable)
        .collect()
}

/// Pixabay, GET https://pixabay.com/api/?key=<key>. webformatURL may be shown for a while, never kept;
/// largeImageURL is the biggest picture without Pixabay's approval and is downloaded when the user saves one.
pub fn pixabay(v: &Value) -> Vec<Hit> {
    arr(v, "hits")
        .map(|r| Hit {
            id: s(r, &["id"]),
            title: s(r, &["tags"]),
            author: s(r, &["user"]),
            page: s(r, &["pageURL"]),
            thumb: s(r, &["webformatURL"]),
            full: s(r, &["largeImageURL"]),
            licence: "Free to use under the Pixabay Content License".into(),
            commercial: true,
            ..hit("pixabay", "Pixabay")
        })
        .filter(usable)
        .collect()
}

/// Poly Haven, GET https://api.polyhaven.com/search: slugs and scores only.
pub fn polyhaven_slugs(v: &Value) -> Vec<String> {
    arr(v, "results")
        .map(|r| s(r, &["slug"]))
        .filter(|x| {
            !x.is_empty()
                && x.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .take(PER)
        .collect()
}

/// Poly Haven, GET https://api.polyhaven.com/info/{slug}. Textures, skies and models: nothing for the picture
/// gallery, so `full` stays empty and the page link is the way to them.
pub fn polyhaven_info(slug: &str, v: &Value) -> Hit {
    let authors = v["authors"]
        .as_object()
        .map(|a| a.keys().cloned().collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    Hit {
        id: slug.into(),
        title: first(s(v, &["name"]), slug.into()),
        author: authors,
        page: format!("https://polyhaven.com/a/{slug}"),
        thumb: s(v, &["thumbnail_url"]),
        licence: "Free for any use (CC0)".into(),
        commercial: true,
        ..hit("polyhaven", "Poly Haven")
    }
}

/// One from each site in turn, so the grid mixes them instead of showing one site's block after another.
pub fn merge(lists: Vec<Vec<Hit>>) -> Vec<Hit> {
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut its: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut out = Vec::new();
    for _ in 0..longest {
        for it in its.iter_mut() {
            out.extend(it.next());
        }
    }
    out
}

// ---- asking -------------------------------------------------------------------------------------------

/// Asks every site of the area at once. `key` gives a site's saved key, `fetch` asks it. A site that needs a key
/// and has none is not asked; one that fails is reported, and the others still count.
pub async fn run<K, F, Fut>(area: &str, key: K, fetch: F) -> (Vec<Hit>, Vec<Value>)
where
    K: Fn(&'static Service) -> Option<String>,
    F: Fn(&'static Service, String) -> Fut,
    Fut: Future<Output = Result<Vec<Hit>, String>>,
{
    let mine: Vec<&'static Service> = SERVICES.iter().filter(|s| s.area == area).collect();
    let calls = mine.iter().map(|&s| {
        let k = key(s).filter(|k| !k.is_empty());
        let call = match (s.needs, k) {
            (Some(_), None) => None,
            (_, k) => Some(fetch(s, k.unwrap_or_default())),
        };
        async move {
            match call {
                Some(c) => Some(c.await),
                None => None,
            }
        }
    });
    let outs = futures_util::future::join_all(calls).await;
    let mut lists = Vec::new();
    let mut said = Vec::new();
    for (s, out) in mine.into_iter().zip(outs) {
        let state = match out {
            None => "off",
            Some(Err(e)) => {
                tracing::warn!("stock search, {}: {e}", s.name);
                "failed"
            }
            Some(Ok(h)) => {
                lists.push(h);
                "ok"
            }
        };
        said.push(json!({"service": s.key, "name": s.name, "state": state}));
    }
    (merge(lists), said)
}

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    // Openverse takes about 7 s for words it has not seen before
    reqwest::Client::builder()
        .user_agent(UA)
        .timeout(Duration::from_secs(20))
        .build()
        .expect("http client")
});

/// The error and its causes, without the address (Pixabay's key travels in it).
fn why(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut out = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        out = format!("{out}: {c}");
        cause = c.source();
    }
    out
}

type Cache = HashMap<(String, String, u32), (Instant, Vec<Hit>)>;
/// What each site said for (site, words, page), for a day. "Save to the gallery" finds its picture here, so the
/// page only names a site and an id and the server never fetches an address the browser sent.
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

async fn get(r: reqwest::RequestBuilder) -> reqwest::Result<Value> {
    r.send().await?.error_for_status()?.json().await
}

async fn ask(s: &Service, key: &str, q: &str, page: u32) -> reqwest::Result<Vec<Hit>> {
    let (per, pg, off) = (
        PER.to_string(),
        page.to_string(),
        ((page as usize - 1) * PER).to_string(),
    );
    let (per, pg, off) = (per.as_str(), pg.as_str(), off.as_str());
    Ok(match s.key {
        // anonymous: 20 a page, about 20 calls a minute and 200 a day (its answer headers)
        "openverse" => openverse(
            &get(HTTP.get("https://api.openverse.org/v1/images/").query(&[
                ("q", q),
                ("page", pg),
                ("page_size", per),
            ]))
            .await?,
        ),
        // no key, 80 calls a second: one search, then one call per work, all at once
        "met" => {
            let base = "https://collectionapi.metmuseum.org/public/collection";
            let ids = met_ids(
                &get(HTTP.get(format!("{base}/v1.1/search")).query(&[
                    ("q", q),
                    ("hasImages", "true"),
                    ("offset", off),
                    ("limit", per),
                ]))
                .await?,
            );
            let objects = futures_util::future::join_all(
                ids.iter()
                    .map(|id| get(HTTP.get(format!("{base}/v1/objects/{id}")))),
            )
            .await;
            objects
                .into_iter()
                .filter_map(|o| o.ok().and_then(|v| met_object(&v)))
                .collect()
        }
        // one call per search; maxlag asks to be turned away while the wiki's servers lag behind
        "wikimedia" => wikimedia(
            &get(HTTP.get("https://commons.wikimedia.org/w/api.php").query(&[
                ("action", "query"),
                ("format", "json"),
                ("formatversion", "2"),
                ("generator", "search"),
                ("gsrsearch", q),
                ("gsrnamespace", "6"),
                ("gsrlimit", per),
                ("gsroffset", off),
                ("prop", "imageinfo"),
                ("iiprop", "url|size|mime|extmetadata"),
                (
                    "iiextmetadatafilter",
                    "Artist|LicenseShortName|LicenseUrl|ObjectName",
                ),
                ("iiurlwidth", "320"),
                ("maxlag", "5"),
            ]))
            .await?,
        ),
        // a new app may call 50 times an hour
        "unsplash" => unsplash(
            &get(HTTP
                .get("https://api.unsplash.com/search/photos")
                .query(&[("query", q), ("page", pg), ("per_page", per)])
                .header("Authorization", format!("Client-ID {key}")))
            .await?,
        ),
        // 200 calls an hour, 20,000 a month
        "pexels" => pexels(
            &get(HTTP
                .get("https://api.pexels.com/v1/search")
                .query(&[("query", q), ("page", pg), ("per_page", per)])
                .header("Authorization", key))
            .await?,
        ),
        // 100 calls a minute per key; the key travels in the address, so errors are logged without it
        "pixabay" => pixabay(
            &get(HTTP.get("https://pixabay.com/api/").query(&[
                ("key", key),
                ("q", q),
                ("image_type", "all"),
                ("safesearch", "true"),
                ("page", pg),
                ("per_page", per),
            ]))
            .await?,
        ),
        // its search has no pages; the details come from one call per asset
        "polyhaven" if page == 1 => {
            let slugs = polyhaven_slugs(
                &get(HTTP.get("https://api.polyhaven.com/search").query(&[
                    ("q", q.to_lowercase().as_str()),
                    ("t", "all"),
                    ("limit", per),
                ]))
                .await?,
            );
            let infos = futures_util::future::join_all(
                slugs
                    .iter()
                    .map(|sl| get(HTTP.get(format!("https://api.polyhaven.com/info/{sl}")))),
            )
            .await;
            slugs
                .iter()
                .zip(infos)
                .filter_map(|(sl, i)| i.ok().map(|v| polyhaven_info(sl, &v)))
                .filter(usable)
                .collect()
        }
        _ => vec![],
    })
}

async fn cached(s: &'static Service, key: String, q: &str, page: u32) -> Result<Vec<Hit>, String> {
    let k = (s.key.to_string(), q.to_lowercase(), page);
    let kept = CACHE
        .lock()
        .unwrap()
        .get(&k)
        .filter(|(at, _)| at.elapsed() < KEEP)
        .map(|(_, h)| h.clone());
    if let Some(h) = kept {
        return Ok(h);
    }
    let hits = ask(s, &key, q, page).await.map_err(why)?;
    let mut c = CACHE.lock().unwrap();
    if c.len() >= 400 {
        c.retain(|_, (at, _)| at.elapsed() < KEEP);
        if c.len() >= 400 {
            c.clear(); // shortcut: a full cache starts over, fine for one person's searches
        }
    }
    c.insert(k, (Instant::now(), hits.clone()));
    Ok(hits)
}

fn key_of(state: &Shared, s: &Service) -> Option<String> {
    let field = s.needs?;
    let live = state.live.as_ref()?;
    crate::live::keys::load(live, s.key).get(field).cloned()
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
    page: Option<u32>,
    area: Option<String>,
}

pub async fn search(
    State(state): State<Shared>,
    Query(sq): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let q = sq.q.split_whitespace().collect::<Vec<_>>().join(" ");
    if q.is_empty() {
        return Err(ApiError::bad("Type a few words to search for."));
    }
    if q.chars().count() > 100 {
        return Err(ApiError::bad(
            "Use fewer words. A search holds 100 letters at most.",
        ));
    }
    let page = sq.page.unwrap_or(1).clamp(1, 25);
    let area = if sq.area.as_deref() == Some("3d") {
        "3d"
    } else {
        "images"
    };
    let words = q.as_str();
    let (results, services) = run(
        area,
        |s| key_of(&state, s),
        |s, k| cached(s, k, words, page),
    )
    .await;
    Ok(Json(
        json!({"results": results, "services": services, "page": page}),
    ))
}

fn find(service: &str, id: &str) -> Option<Hit> {
    let c = CACHE.lock().unwrap();
    c.iter()
        .filter(|((s, _, _), (at, _))| s == service && at.elapsed() < KEEP)
        .flat_map(|(_, (_, hits))| hits.iter())
        .find(|h| h.id == id)
        .cloned()
}

async fn download(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("its address is not a secure one".into());
    }
    let mut r = HTTP
        .get(url)
        .timeout(Duration::from_secs(90))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(why)?;
    if r.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("it is over 40 MB".into());
    }
    let mut out = Vec::new();
    while let Some(c) = r.chunk().await.map_err(why)? {
        out.extend_from_slice(&c);
        if out.len() > MAX_BYTES {
            return Err("it is over 40 MB".into());
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct SaveBody {
    service: String,
    id: String,
}

pub async fn save(
    State(state): State<Shared>,
    Json(b): Json<SaveBody>,
) -> Result<Json<Value>, ApiError> {
    let h = find(&b.service, &b.id).ok_or_else(|| {
        ApiError::bad(
            "Search again, then save the picture. Art Lab keeps search results for a day.",
        )
    })?;
    if h.full.is_empty() {
        return Err(ApiError::bad(format!(
            "{} has no picture file to save. Open its page instead.",
            h.site
        )));
    }
    if !h.track.is_empty() {
        // Unsplash API guidelines: a picture taken into an app is a download, so the ping goes first
        let svc = SERVICES.iter().find(|s| s.key == h.service);
        let key = svc.and_then(|s| key_of(&state, s)).unwrap_or_default();
        if let Err(e) = HTTP
            .get(&h.track)
            .header("Authorization", format!("Client-ID {key}"))
            .send()
            .await
            .and_then(|r| r.error_for_status())
        {
            tracing::warn!("stock save, the Unsplash download ping: {}", why(e));
        }
    }
    let bytes = download(&h.full).await.map_err(|e| {
        ApiError::bad(format!(
            "The picture from {} could not be saved: {e}.",
            h.site
        ))
    })?;
    let mime = crate::assets::sniff_mime(&bytes, "picture");
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(ApiError::bad(format!(
            "{} sent a file that is not a PNG, JPEG, WebP or GIF picture.",
            h.site
        )));
    }
    let by = if h.author.is_empty() {
        String::new()
    } else {
        format!(" by {}", h.author)
    };
    let credit = if h.credit.is_empty() {
        format!(
            "\"{}\"{by} on {}, {}",
            first(h.title.clone(), "Untitled".into()),
            h.site,
            h.page
        )
    } else {
        h.credit.clone()
    };
    let added = state
        .store
        .add(
            &state.db,
            &bytes,
            &format!("{}-{}", h.service, h.id),
            Provenance {
                asset_id: String::new(),
                source_kind: SourceKind::Uploaded,
                engine: Some(h.site.clone()),
                model: None,
                prompt: None,
                seed: None,
                params_json: Some(
                    json!({"from": "stock search", "service": h.service, "site": h.site, "title": h.title, "author": h.author,
                        "author_url": h.author_url, "page": h.page, "licence": h.licence, "licence_url": h.licence_url, "file": h.full})
                    .to_string(),
                ),
                parent_asset_ids: vec![],
            },
            Licence { asset_id: String::new(), text: h.licence.clone(), commercial_ok: h.commercial, note: Some(credit) },
            None,
        )
        .await?;
    Ok(Json(
        json!({"id": added.asset.id, "existed": added.existed}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = format!(
            "{}/tests/fixtures/stock/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn reads_openverse() {
        let h = openverse(&fixture("openverse"));
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].title, "Lanterns, Xi'an, China");
        assert_eq!(h[0].author, "Dimitry B");
        assert_eq!(
            h[0].page,
            "https://www.flickr.com/photos/61533954@N00/12132699044"
        );
        assert!(h[0]
            .thumb
            .starts_with("https://api.openverse.org/v1/images/"));
        assert_eq!(h[0].licence, "Free to use with credit (CC BY 2.0)");
        assert!(h[0].credit.contains("is licensed under CC BY 2.0"));
        assert_eq!(
            h[1].licence,
            "Free for non-commercial use with credit, without changes (CC BY-NC-ND 2.0)"
        );
        assert!(!h[1].commercial && h[0].commercial);
    }

    #[test]
    fn reads_the_met() {
        assert_eq!(met_ids(&fixture("met-search")), vec![4741, 16306, 4739]);
        let h = met_object(&fixture("met-object")).expect("a public domain work");
        assert_eq!(
            (h.id.as_str(), h.title.as_str(), h.author.as_str()),
            ("4741", "Lantern", "")
        );
        assert!(
            h.thumb.ends_with("/web-large/97175.jpg") && h.full.ends_with("/original/97175.jpg")
        );
        let mut not_free = fixture("met-object");
        not_free["isPublicDomain"] = json!(false);
        assert_eq!(met_object(&not_free), None);
    }

    #[test]
    fn reads_wikimedia_in_search_order_and_only_pictures() {
        let mut v = fixture("wikimedia");
        let pages = v["query"]["pages"].as_array_mut().unwrap();
        pages.reverse(); // the API sends them in any order
        let n = pages.len();
        pages[0]["imageinfo"][0]["mime"] = json!("application/pdf"); // the last by index: a PDF, left out
        let h = wikimedia(&v);
        assert_eq!(h.len(), n - 1);
        assert_eq!(
            h[0].title,
            "Torii path with lantern at Fushimi Inari Taisha Shrine, Kyoto, Japan"
        );
        assert_eq!(h[0].author, "Basile Morin"); // the link around the name is gone
        assert_eq!(
            h[0].licence,
            "Free to use with credit, and changes are shared under the same licence (CC BY-SA 4.0)"
        );
        assert!(h[0]
            .page
            .starts_with("https://commons.wikimedia.org/wiki/File:"));
        assert!(h[0].thumb.contains("/330px-"));
    }

    #[test]
    fn reads_unsplash_with_its_links_and_ping() {
        let h = unsplash(&fixture("unsplash"));
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].author, "Jeff Sheldon");
        assert_eq!(
            h[0].author_url,
            "http://unsplash.com/@ugmonk?utm_source=art_lab&utm_medium=referral"
        );
        assert_eq!(
            h[0].page,
            "http://unsplash.com/photos/eOLpJytrbsQ?utm_source=art_lab&utm_medium=referral"
        );
        assert!(h[0].thumb.contains("w=400"));
        // the sample's download_location is a note, not an address: the documented endpoint takes its place
        assert_eq!(
            h[0].track,
            "https://api.unsplash.com/photos/eOLpJytrbsQ/download"
        );
    }

    #[test]
    fn reads_pexels() {
        let h = pexels(&fixture("pexels"));
        assert_eq!(h.len(), 1, "the photo without pictures is left out");
        assert_eq!(
            (h[0].id.as_str(), h[0].author.as_str()),
            ("1001", "Ana Example")
        );
        assert!(h[0].thumb.contains("h=350") && h[0].full.ends_with("pexels-photo-1001.jpeg"));
    }

    #[test]
    fn reads_pixabay() {
        let h = pixabay(&fixture("pixabay"));
        assert_eq!(h.len(), 1);
        assert_eq!(
            (h[0].id.as_str(), h[0].author.as_str(), h[0].title.as_str()),
            ("195893", "Josch13", "blossom, bloom, flower")
        );
        assert!(h[0].thumb.ends_with("_640.jpg") && h[0].full.ends_with("_1280.jpg"));
    }

    #[test]
    fn reads_poly_haven() {
        let v = fixture("polyhaven");
        assert_eq!(
            polyhaven_slugs(&v["search_response"]),
            vec!["Lantern_01", "lantern_chandelier_01", "wooden_lantern_01"]
        );
        assert!(polyhaven_slugs(&json!({"results": [{"slug": "../x"}]})).is_empty());
        let h = polyhaven_info("Lantern_01", &v["info_per_slug"][0]);
        assert_eq!(
            (h.title.as_str(), h.author.as_str()),
            ("Lantern 01", "Rajil Jose Macatangay")
        );
        assert_eq!(h.page, "https://polyhaven.com/a/Lantern_01");
        assert!(h.full.is_empty() && usable(&h));
    }

    #[test]
    fn licences_in_plain_words() {
        assert_eq!(
            plain("CC0 1.0"),
            ("Free for any use (CC0 1.0)".into(), true)
        );
        assert_eq!(
            plain("Public domain"),
            ("Free for any use (Public domain)".into(), true)
        );
        assert_eq!(
            plain("CC BY-NC 4.0"),
            (
                "Free for non-commercial use with credit (CC BY-NC 4.0)".into(),
                false
            )
        );
        assert_eq!(
            plain("GFDL"),
            ("Read the licence on the page (GFDL)".into(), false)
        );
        assert_eq!(plain(" "), ("Read the licence on the page".into(), false));
    }

    fn one(service: &str, id: &str) -> Hit {
        Hit {
            id: id.into(),
            ..hit(service, service)
        }
    }

    #[test]
    fn merges_one_from_each_in_turn() {
        let ids = |h: Vec<Hit>| h.into_iter().map(|h| h.id).collect::<Vec<_>>();
        let got = merge(vec![
            vec![one("a", "a1"), one("a", "a2"), one("a", "a3")],
            vec![one("b", "b1")],
            vec![],
            vec![one("c", "c1"), one("c", "c2")],
        ]);
        assert_eq!(ids(got), vec!["a1", "b1", "c1", "a2", "c2", "a3"]);
    }

    #[tokio::test]
    async fn a_site_without_its_key_is_not_asked_and_a_failure_spares_the_others() {
        let asked = Mutex::new(Vec::new());
        let (hits, said) = run(
            "images",
            |s| match s.key {
                "pexels" => Some("pk".to_string()),
                "pixabay" => Some(String::new()), // an empty key is no key
                _ => None,
            },
            |s, k| {
                asked.lock().unwrap().push(s.key);
                async move {
                    match s.key {
                        "met" => Err("timed out".to_string()),
                        "pexels" if k == "pk" => Ok(vec![one("pexels", "p1")]),
                        "openverse" | "wikimedia" => Ok(vec![one(s.key, "x1"), one(s.key, "x2")]),
                        _ => Err(format!("{} should not be asked", s.key)),
                    }
                }
            },
        )
        .await;
        assert_eq!(
            *asked.lock().unwrap(),
            vec!["openverse", "met", "wikimedia", "pexels"]
        );
        let states: Vec<(String, String)> = said
            .iter()
            .map(|v| (s(v, &["service"]), s(v, &["state"])))
            .collect();
        let want = [
            ("openverse", "ok"),
            ("met", "failed"),
            ("wikimedia", "ok"),
            ("unsplash", "off"),
            ("pexels", "ok"),
            ("pixabay", "off"),
        ];
        assert_eq!(states, want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(
            hits.iter()
                .map(|h| format!("{}:{}", h.service, h.id))
                .collect::<Vec<_>>(),
            vec![
                "openverse:x1",
                "wikimedia:x1",
                "pexels:p1",
                "openverse:x2",
                "wikimedia:x2"
            ]
        );
        // Poly Haven belongs to the 3D area's search only
        assert!(said.iter().all(|v| v["service"] != "polyhaven"));
    }
}
