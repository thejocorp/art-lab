//! The web page, embedded in the binary.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "web/"]
struct Web;

pub fn router() -> Router {
    Router::new()
        .route(
            "/",
            get(|h: HeaderMap| async move { serve("index.html", &h) }),
        )
        .route(
            "/{*path}",
            get(
                |axum::extract::Path(p): axum::extract::Path<String>, h: HeaderMap| async move {
                    serve(&p, &h)
                },
            ),
        )
}

/// Every file is checked before use (no-cache) against its content hash, so a page never runs old scripts or
/// styles after an update (max-age=3600 kept the old CSS for an hour); an unchanged file costs a 304.
fn serve(path: &str, h: &HeaderMap) -> Response {
    let Some(f) = Web::get(path) else {
        return (StatusCode::NOT_FOUND, "Not found. The app lives at /.").into_response();
    };
    let tag: String = f.metadata.sha256_hash()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let tag = format!("\"{tag}\"");
    let etag = HeaderValue::from_str(&tag).expect("hex is a valid header");
    let fresh = (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if h.get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == tag))
    {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag), fresh]).into_response();
    }
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_str(mime.as_ref())
                    .unwrap_or(HeaderValue::from_static("text/plain")),
            ),
            (header::ETAG, etag),
            fresh,
        ],
        f.data.into_owned(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_revalidated_by_their_hash() {
        let r = serve("app.css", &HeaderMap::new());
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-cache");
        let tag = r.headers()[header::ETAG].clone();
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, tag.clone());
        assert_eq!(serve("app.css", &h).status(), StatusCode::NOT_MODIFIED);
        h.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"0000\""));
        assert_eq!(serve("app.css", &h).status(), StatusCode::OK);
        assert_ne!(
            serve("app.js", &HeaderMap::new()).headers()[header::ETAG],
            tag
        );
        assert_eq!(
            serve("nope.css", &HeaderMap::new()).status(),
            StatusCode::NOT_FOUND
        );
    }
}
