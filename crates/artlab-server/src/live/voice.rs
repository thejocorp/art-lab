//! The speech maker's text side: a text model writes a speech from an idea or polishes the user's own words
//!. One non-streaming OpenAI compatible call. The key is read from its
//! file at call time and never logged, stored or returned.

use super::LiveState;
use crate::api::ApiError;
use artlab_db::PromptHistory;
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const MODEL: &str = "MiniMax-M3.1-Flash";
/// USD per million tokens (input, output).
const PRICE: (f64, f64) = (0.15, 0.60);
const MAX_INPUT_CHARS: usize = 4000;

const STYLE: &str = "You write for a streamer who speaks live on stream. Style: short, plain, warm, a little dry \
humour. Their own words come first. No dashes, no hashtags, no emoji. Output only the spoken text: no title, no \
quotes, no notes, no stage directions.";

fn system_prompt(mode: &str, lang: &str) -> String {
    match mode {
        "write" => format!(
            "{STYLE} Write a speech of 40 to 120 words from the idea you are given. Language: {lang}."
        ),
        _ => format!(
            "{STYLE} You are given the streamer's own text. Fix grammar and flow. Keep its meaning, its voice (first \
             person) and its words wherever they work. Add no new facts. Keep the same language as the text ({lang} \
             unless the text is clearly in another language)."
        ),
    }
}

/// Text without `<think>` parts (older MiniMax models put their thinking there).
fn visible_text(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</think>") {
            Some(end) => rest = &rest[start + end + "</think>".len()..],
            None => return out.trim().to_string(), // thinking that never closes: nothing after it is speech
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

fn cost(usage: &Value) -> f64 {
    let n = |k: &str| usage[k].as_f64().unwrap_or(0.0);
    (n("prompt_tokens") * PRICE.0 + n("completion_tokens") * PRICE.1) / 1e6
}

fn unavailable(msg: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, msg)
}

/// `mode` is `write` or `improve`, `lang` is a code from `[live.languages]`. Returns the text and its cost in USD.
pub async fn speech_text(
    live: &LiveState,
    mode: &str,
    text: &str,
    lang: &str,
) -> Result<(String, f64), ApiError> {
    if !matches!(mode, "write" | "improve") {
        return Err(ApiError::bad("The mode is write or improve."));
    }
    let language = live
        .languages
        .get(lang)
        .ok_or_else(|| ApiError::bad("Pick a language from [live.languages] in artlab.toml."))?;
    let text = text.trim();
    if text.is_empty() {
        return Err(ApiError::bad("Type a few words first."));
    }
    if text.chars().count() > MAX_INPUT_CHARS {
        return Err(ApiError::bad(
            "That is too long. Keep it under 4000 characters.",
        ));
    }
    let db = live
        .db
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "No database."))?;
    let key = std::fs::read_to_string(&live.minimax_key_file)
        .map(|k| k.trim().to_string())
        .ok()
        .filter(|k| !k.is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "No MiniMax key found."))?;

    let mut body = json!({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": system_prompt(mode, language)},
            {"role": "user", "content": text},
        ],
        "reasoning_effort": "low",
        "max_completion_tokens": 2000,
        "stream": false,
    });
    let began = Instant::now();
    let mut answer = None;
    for attempt in 0..2 {
        let res = live
            .http
            .post(&live.minimax_url)
            .bearer_auth(&key)
            .timeout(Duration::from_secs(60))
            .json(&body)
            .send()
            .await
            .map_err(|_| unavailable("MiniMax did not answer. Try again in a moment."))?;
        let status = res.status();
        let v = res.json::<Value>().await.unwrap_or(Value::Null);
        // MiniMax can also report an error inside a 200
        let code = v["base_resp"]["status_code"].as_i64().unwrap_or(0);
        if status.is_success() && code == 0 {
            answer = Some(v);
            break;
        }
        // an older model or a changed API may not know reasoning_effort: once more without it
        if attempt == 0 && v.to_string().to_lowercase().contains("reasoning") {
            body.as_object_mut().map(|o| o.remove("reasoning_effort"));
            continue;
        }
        return Err(match status.as_u16() {
            401 | 403 => unavailable("MiniMax did not accept the key."),
            429 => unavailable("MiniMax is busy. Try again in a moment."),
            _ => unavailable("MiniMax is not answering right now. Try again in a moment."),
        });
    }
    let v = answer.ok_or_else(|| unavailable("MiniMax is not answering right now."))?;
    // reasoning_content is ignored: only the message content counts
    let out = visible_text(
        v["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default(),
    );
    if out.is_empty() {
        return Err(unavailable("MiniMax sent back nothing. Try again."));
    }
    let usd = cost(&v["usage"]);
    let row = PromptHistory {
        id: uuid::Uuid::new_v4().to_string(),
        kind: format!("speech_{mode}"),
        lang: lang.into(),
        input: text.into(),
        output: out.clone(),
        model: MODEL.into(),
        usd,
        seconds: began.elapsed().as_secs_f64(),
        created_at: artlab_core::now(),
    };
    if let Err(e) = db.insert_prompt_history(&row).await {
        tracing::warn!("live: prompt history not saved: {e:#}");
    }
    Ok((out, usd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn think_parts_are_stripped() {
        assert_eq!(visible_text("<think>hm</think>\n\nHello."), "Hello.");
        assert_eq!(
            visible_text("A <think>x</think>B<think>y</think> C"),
            "A B C"
        );
        assert_eq!(visible_text("Hi <think>never closes"), "Hi");
        assert_eq!(visible_text("plain"), "plain");
    }

    #[test]
    fn cost_uses_the_flash_prices() {
        let c = cost(&json!({"prompt_tokens": 1000, "completion_tokens": 500}));
        assert!((c - 0.00045).abs() < 1e-12);
        assert_eq!(cost(&Value::Null), 0.0);
    }
}
