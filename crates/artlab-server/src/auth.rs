//! One password, argon2 hash, session cookie (HttpOnly, SameSite=Lax, 30 days).

use crate::state::Shared;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use rand::distr::Alphanumeric;
use rand::Rng;

pub const COOKIE: &str = "artlab_session";

pub fn generate_password() -> String {
    rand::rng()
        .sample_iter(Alphanumeric)
        .take(20)
        .map(char::from)
        .collect()
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let raw: [u8; 16] = rand::random();
    let salt = SaltString::encode_b64(&raw).map_err(|e| anyhow::anyhow!("salt: {e}"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hash: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(hash: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// A fresh session token (goes in the cookie) and its id (goes in the db).
pub fn new_session_token() -> (String, String) {
    let token: String = rand::rng()
        .sample_iter(Alphanumeric)
        .take(48)
        .map(char::from)
        .collect();
    let id = session_id(&token);
    (token, id)
}

pub fn session_id(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

pub fn cookie_value(headers: &header::HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == COOKIE).then(|| v.to_string())
    })
}

pub fn set_cookie_header(token: &str, max_age_secs: i64) -> String {
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}")
}

pub fn clear_cookie_header() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// Rejects requests without a valid session.
pub async fn require_session(State(state): State<Shared>, req: Request, next: Next) -> Response {
    // No password set = an open app with no login.
    if state.cfg.password_hash.is_empty() {
        return next.run(req).await;
    }
    let ok = match cookie_value(req.headers()) {
        Some(token) => state
            .db
            .session_valid(&session_id(&token), artlab_core::now())
            .await
            .unwrap_or(false),
        None => false,
    };
    if ok {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({"error": "Please log in first."})),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip() {
        let pw = generate_password();
        assert_eq!(pw.len(), 20);
        let h = hash_password(&pw).unwrap();
        assert!(h.starts_with("$argon2"));
        assert!(verify_password(&h, &pw));
        assert!(!verify_password(&h, "wrong"));
        assert!(!verify_password("", &pw));
    }

    #[test]
    fn cookie_parsing() {
        let mut h = header::HeaderMap::new();
        h.insert(
            header::COOKIE,
            "a=1; artlab_session=tok; b=2".parse().unwrap(),
        );
        assert_eq!(cookie_value(&h).as_deref(), Some("tok"));
        h.insert(header::COOKIE, "a=1".parse().unwrap());
        assert_eq!(cookie_value(&h), None);
        assert!(set_cookie_header("t", 5).contains("HttpOnly"));
        assert!(set_cookie_header("t", 5).contains("SameSite=Lax"));
    }
}
