//! AI and BREAK on the stream ("button for ai and for break, keep it simple minimalistic just AI and
//! just BREAK ... make the wording adjustable"). AI shows the AI card on top of the stream. BREAK covers the stream
//! in black, puts the break card in the middle and starts the break music; ending the break stops the music again
//! when the break started it. New words redraw the card OBS already shows (`banner_card.py`);
//! OBS reloads a changed picture by itself. each card can be dragged and resized on the stream picture,
//! its area is the card's box on the canvas (fractions), OBS keeps the place, BREAK remembers its own.

use super::scenes::obs_err;
use super::{music, LiveState};
use crate::api::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

const SCENE: &str = "Stream";
pub const AI: &str = "OV AI Workshop";
pub const CARD: &str = "OV Be right back";
pub const BLACK: &str = "Break black";
const FILE: &str = "banners.json";
const MAKER: &str = include_str!("banner_card.py");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    ai: String,
    #[serde(rename = "break")]
    brk: String,
    /// The break turned the music on, so its end turns it off again.
    music_by_break: bool,
    /// Where the user put the break card; None = the whole canvas.
    break_area: Option<Area>,
    /// What the break muted (it was on), so its end turns exactly that back on.
    break_muted: Vec<String>,
}

/// A card's box on the canvas, as fractions of its width and height (the picture is scaled to fit inside it).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

const FULL: Area = Area {
    x: 0.0,
    y: 0.0,
    w: 1.0,
    h: 1.0,
};

/// At least 5 % of the canvas, never past its edges.
pub(super) fn clamp(a: Area) -> Area {
    let (w, h) = (a.w.clamp(0.05, 1.0), a.h.clamp(0.05, 1.0));
    Area {
        x: a.x.clamp(0.0, 1.0 - w),
        y: a.y.clamp(0.0, 1.0 - h),
        w,
        h,
    }
}

/// The area OBS shows for a scene item transform on a w x h canvas (any alignment, with or without a bounds box).
fn area_of(t: &Value, cw: f64, ch: f64) -> Area {
    let f = |k: &str| t[k].as_f64().unwrap_or(0.0);
    let bounds = t["boundsType"]
        .as_str()
        .is_some_and(|b| b != "OBS_BOUNDS_NONE");
    let (w, h) = if bounds {
        (f("boundsWidth"), f("boundsHeight"))
    } else {
        (f("width"), f("height"))
    };
    let al = t["alignment"].as_i64().unwrap_or(5);
    // OBS alignment bits: 1 left, 2 right, 4 top, 8 bottom; none of a pair = centred
    let x = f("positionX")
        - if al & 1 != 0 {
            0.0
        } else if al & 2 != 0 {
            w
        } else {
            w / 2.0
        };
    let y = f("positionY")
        - if al & 4 != 0 {
            0.0
        } else if al & 8 != 0 {
            h
        } else {
            h / 2.0
        };
    Area {
        x: x / cw,
        y: y / ch,
        w: w / cw,
        h: h / ch,
    }
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            ai: "AI WORKSHOP".into(),
            brk: "BREAK".into(),
            music_by_break: false,
            break_area: None,
            break_muted: Vec::new(),
        }
    }
}

fn load(live: &LiveState) -> Saved {
    std::fs::read_to_string(live.state_dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(live: &LiveState, s: &Saved) {
    let _ = std::fs::write(
        live.state_dir.join(FILE),
        serde_json::to_string_pretty(s).unwrap_or_default(),
    );
}

/// The words as the card shows them: one line, capitals, 1 to 24 characters of the card font.
pub fn clean(text: &str) -> Result<String, ApiError> {
    let t = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    if t.is_empty() || t.chars().count() > 24 {
        return Err(ApiError::bad("Use 1 to 24 letters."));
    }
    if !t
        .chars()
        .all(|c| c.is_alphanumeric() || " .,!?&':-+#".contains(c))
    {
        return Err(ApiError::bad(
            "Letters, digits, spaces and . , ! ? & ' : - + # only.",
        ));
    }
    Ok(t)
}

#[derive(Debug, Deserialize)]
pub struct Set {
    pub which: String,
    pub on: Option<bool>,
    pub text: Option<String>,
    pub area: Option<Area>,
}

pub(super) async fn stream_items(live: &LiveState) -> Result<Vec<Value>, ApiError> {
    let r = live
        .obs
        .call("GetSceneItemList", json!({"sceneName": SCENE}))
        .await
        .map_err(obs_err)?;
    Ok(r["sceneItems"].as_array().cloned().unwrap_or_default())
}

pub(super) fn find<'a>(items: &'a [Value], name: &str) -> Option<&'a Value> {
    items.iter().find(|i| i["sourceName"] == name)
}

pub(super) async fn canvas(live: &LiveState) -> Result<(f64, f64), ApiError> {
    let v = live
        .obs
        .call("GetVideoSettings", json!({}))
        .await
        .map_err(obs_err)?;
    match (v["baseWidth"].as_f64(), v["baseHeight"].as_f64()) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Ok((w, h)),
        _ => Err(ApiError::bad("OBS gave no canvas size.")),
    }
}

/// On or off for each, the words, and where each card sits (null when OBS is closed or has no such card).
pub async fn view(live: &LiveState) -> Value {
    let s = load(live);
    let items = if live.obs.up() {
        stream_items(live).await.unwrap_or_default()
    } else {
        vec![]
    };
    let on = |n| find(&items, n).is_some_and(|i| i["sceneItemEnabled"] == true);
    let mut areas = json!({"ai": null, "break": null});
    if let (false, Ok((cw, ch))) = (items.is_empty(), canvas(live).await) {
        for (k, name) in [("ai", AI), ("break", CARD)] {
            let Some(i) = find(&items, name) else {
                continue;
            };
            let t = live
                .obs
                .call(
                    "GetSceneItemTransform",
                    json!({"sceneName": SCENE, "sceneItemId": i["sceneItemId"]}),
                )
                .await;
            if let Ok(t) = t {
                areas[k] = json!(area_of(&t["sceneItemTransform"], cw, ch));
            }
        }
    }
    json!({"ai": on(AI), "break": on(CARD), "words": {"ai": s.ai, "break": s.brk}, "areas": areas})
}

async fn enable(live: &LiveState, items: &[Value], name: &str, on: bool) -> Result<(), ApiError> {
    let Some(i) = find(items, name) else {
        return Err(ApiError::bad(format!(
            "OBS has no {name} in the Stream scene."
        )));
    };
    live.obs
        .call(
            "SetSceneItemEnabled",
            json!({"sceneName": SCENE, "sceneItemId": i["sceneItemId"], "sceneItemEnabled": on}),
        )
        .await
        .map_err(obs_err)?;
    Ok(())
}

/// Puts a card in its area: a box from the top left corner, the picture scaled to fit and centred in it.
/// Moving only the position can push a card's box off the screen, so the whole box is set.
async fn place(live: &LiveState, items: &[Value], name: &str, a: Area) -> Result<(), ApiError> {
    let Some(i) = find(items, name) else {
        return Err(ApiError::bad(format!(
            "OBS has no {name} in the Stream scene."
        )));
    };
    let (cw, ch) = canvas(live).await?;
    let px = |v: f64, s: f64| (v * s).round() as i64;
    live.obs
        .call(
            "SetSceneItemTransform",
            json!({"sceneName": SCENE, "sceneItemId": i["sceneItemId"],
                   "sceneItemTransform": {"positionX": px(a.x, cw), "positionY": px(a.y, ch), "alignment": 5,
                       "boundsType": "OBS_BOUNDS_SCALE_INNER", "boundsAlignment": 0,
                       "boundsWidth": px(a.w, cw).max(1), "boundsHeight": px(a.h, ch).max(1)}}),
        )
        .await
        .map_err(obs_err)?;
    Ok(())
}

/// Redraws the picture OBS shows for `input` with `text`.
async fn draw(live: &LiveState, input: &str, mode: &str, text: &str) -> Result<(), ApiError> {
    let r = live
        .obs
        .call("GetInputSettings", json!({"inputName": input}))
        .await
        .map_err(obs_err)?;
    let Some(file) = r["inputSettings"]["file"]
        .as_str()
        .filter(|f| f.ends_with(".png"))
    else {
        return Err(ApiError::bad(format!("{input} is not a picture in OBS.")));
    };
    let maker = live.state_dir.join("banner_card.py");
    if std::fs::read_to_string(&maker).ok().as_deref() != Some(MAKER) {
        std::fs::write(&maker, MAKER)
            .map_err(|e| ApiError::bad(format!("Cannot keep the card maker: {e}")))?;
    }
    let out = live
        .runner
        .run(&["python3", &maker.to_string_lossy(), file, text, mode])
        .await;
    if !out.ok || !out.stdout.starts_with("ok") {
        return Err(ApiError::bad("The card could not be drawn."));
    }
    Ok(())
}

/// One button press or one new wording.
/// The break is quiet on stream: the mics and the game (Desktop sound) go off while it lasts, and what was on comes
/// back on after. Only OBS's inputs: the user still hears the game themselves.
const QUIET: [&str; 3] = ["Mic", "Mic FX", "Desktop sound"];

async fn quiet(live: &LiveState, s: &mut Saved, on: bool) {
    let mute = |name: &str, m: bool| {
        live.obs
            .safe("SetInputMute", json!({"inputName": name, "inputMuted": m}))
    };
    if on {
        for name in QUIET {
            let was = live
                .obs
                .safe("GetInputMute", json!({"inputName": name}))
                .await;
            if was.is_some_and(|r| r["inputMuted"] == false) && mute(name, true).await.is_some() {
                s.break_muted.push(name.to_string());
            }
        }
    } else {
        for name in std::mem::take(&mut s.break_muted) {
            mute(&name, false).await;
        }
    }
}

pub async fn set(live: &Arc<LiveState>, req: Set) -> Result<Value, ApiError> {
    let (input, mode) = match req.which.as_str() {
        "ai" => (AI, "ai"),
        "break" => (CARD, "break"),
        _ => return Err(ApiError::bad("AI or break.")),
    };
    if !live.obs.up() {
        return Err(ApiError::bad("Start OBS first."));
    }
    let mut s = load(live);
    if let Some(t) = req.text.as_deref() {
        let t = clean(t)?;
        draw(live, input, mode, &t).await?;
        if mode == "ai" {
            s.ai = t;
        } else {
            s.brk = t;
        }
        save(live, &s);
    }
    if let Some(a) = req.area {
        let a = clamp(a);
        place(live, &stream_items(live).await?, input, a).await?;
        if mode == "break" {
            s.break_area = Some(a);
            save(live, &s);
        }
    }
    if let Some(on) = req.on {
        let items = stream_items(live).await?;
        if mode == "ai" {
            enable(live, &items, AI, on).await?;
        } else {
            if on && find(&items, CARD).is_some() {
                place(live, &items, CARD, s.break_area.unwrap_or(FULL)).await?;
            }
            enable(live, &items, BLACK, on).await?;
            enable(live, &items, CARD, on).await?;
            quiet(live, &mut s, on).await;
            // the music is a bonus: a break without music files still shows the card
            let playing = live.music.view().on;
            let turn = |on| {
                music::patch(
                    live,
                    music::Patch {
                        on: Some(on),
                        ..Default::default()
                    },
                )
            };
            if on && !playing {
                match turn(true).await {
                    Ok(_) => s.music_by_break = true,
                    Err(e) => tracing::warn!("live: break music: {}", e.message()),
                }
            } else if !on && s.music_by_break {
                if playing {
                    let _ = turn(false).await;
                }
                s.music_by_break = false;
            }
            save(live, &s);
        }
    }
    Ok(view(live).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_one_short_line_in_capitals() {
        assert_eq!(
            clean("  be   right\tback ").ok().as_deref(),
            Some("BE RIGHT BACK")
        );
        assert_eq!(
            clean("AI workshop #2").ok().as_deref(),
            Some("AI WORKSHOP #2")
        );
        assert_eq!(clean("Pauză scurtă").ok().as_deref(), Some("PAUZĂ SCURTĂ"));
        assert!(clean("").is_err());
        assert!(clean("   ").is_err());
        assert!(clean(&"A".repeat(25)).is_err());
        assert!(clean("rm -rf /; echo").is_err()); // / and ; are not card letters
        assert!(clean("line\none").is_ok()); // a new line is only white space
    }

    #[test]
    fn areas_stay_on_the_canvas_and_read_back_from_any_alignment() {
        let a = |x, y, w, h| Area { x, y, w, h };
        assert_eq!(clamp(a(0.9, -0.2, 0.3, 0.01)), a(0.7, 0.0, 0.3, 0.05));
        assert_eq!(clamp(a(0.0, 0.0, 4.0, 4.0)), FULL);
        // the AI card as an older setup left it: top left, a bounds box
        let t = json!({"positionX": 360.0, "positionY": 0.0, "alignment": 5, "boundsType": "OBS_BOUNDS_SCALE_INNER",
                       "boundsWidth": 1710.0, "boundsHeight": 418.0, "width": 1180.0, "height": 250.0});
        assert_eq!(
            area_of(&t, 2560.0, 1440.0),
            a(360.0 / 2560.0, 0.0, 1710.0 / 2560.0, 418.0 / 1440.0)
        );
        // centred, no bounds box: the scaled size counts
        let t = json!({"positionX": 1280.0, "positionY": 720.0, "alignment": 0, "boundsType": "OBS_BOUNDS_NONE",
                       "width": 640.0, "height": 360.0});
        assert_eq!(area_of(&t, 2560.0, 1440.0), a(0.375, 0.375, 0.25, 0.25));
    }
}
