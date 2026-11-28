//! The stream layout: the game picture fitted to its frame, and whatever is added on the right, left, top or
//! bottom becomes an area attached to it. The game fills a rect of the canvas; in Right/Left/Top/Bottom the rest is a strip that the pieces
//! (windows) share; in On top (float) the pieces float over the game in boxes the user drags. Windows are screen captures
//! cut with the scene item crop, because OBS window capture stays black when OBS and the desktop draw on
//! different graphics cards. Nothing touches OBS until the user uses the layout (the user may be live).

use super::banners::{self, clamp, Area};
use super::scenes::{self, obs_err};
use super::{obs, LiveState};
use crate::api::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const SCENE: &str = "Stream";
const FILE: &str = "layout.json";
/// The game picture items that fill the game rect.
const GAME: [&str; 2] = ["Game Screen", "Game Capture"];
/// Items the pieces stay below, so the cards and the break black cover them.
const ABOVE: [&str; 3] = [banners::AI, banners::CARD, banners::BLACK];
/// OBS sources the user already has that can be a piece (placed and hidden, never made or deleted by Art Lab).
/// shortcut: three fixed source names (docs/SETUP.md), make it a config list when other sources should become pieces.
pub const INPUTS: [&str; 3] = ["AI Screen (VM)", "AI Screen 2 (VM)", "AI Screen 3 (VM)"];
const DEFAULT_SIZE: f64 = 0.25;
const MAKER: &str = include_str!("frame_card.py");
/// Canvas px the black panel, then the frame picture, reach outside a framed window.
const PANEL_OUT: i64 = 5;
const FRAME_OUT: i64 = 8;
/// Deep black, not pure: OBS colours are ABGR.
const PANEL_COLOR: i64 = 0xFF06_0502;
/// key, label, frame colour, chip text colour.
pub const STYLES: [(&str, &str, &str, &str); 7] = [
    ("agent", "AI AGENT", "#D97757", "#FFD9C7"),
    ("helper", "HELPER", "#7AA2FF", "#D6E2FF"),
    ("bot", "BOT", "#3DFFC0", "#CFFFEF"),
    ("gold", "AGENT \u{b7} GOLD", "#FFE58A", "#6EC8FF"),
    ("green", "AGENT \u{b7} GREEN", "#39FF14", "#B8FFA8"),
    ("red", "AGENT \u{b7} RED", "#FF1A3C", "#FFB3BE"),
    ("shell", "TERMINAL", "#3DFFC0", "#CFFFEF"),
];

/// (x, y, w, h) in canvas pixels.
pub type Rect = (i64, i64, i64, i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Float,
    Right,
    Left,
    Top,
    Bottom,
}

impl Mode {
    fn key(self) -> &'static str {
        match self {
            Mode::Float => "float",
            Mode::Right => "right",
            Mode::Left => "left",
            Mode::Top => "top",
            Mode::Bottom => "bottom",
        }
    }
}

/// What identifies the window: the X id while it lives, then the program.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    pub id: String,
    pub class: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Piece {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub target: Target,
    pub visible: bool,
    /// Where it floats in On top (canvas fractions).
    #[serde(rename = "box")]
    pub area: Area,
    /// Its own box per split mode, when the user dragged it there; else it takes a slot in the strip.
    pub boxes: BTreeMap<String, Area>,
    /// A key of `STYLES`: the terminal gets a black panel, a coloured frame and a label chip. None = plain.
    pub style: Option<String>,
    /// How solid it shows on the stream, 20 to 100 %; a styled
    /// piece's panel fades with it, its frame stays solid.
    pub opacity: u8,
    /// The user's own chip text and frame colour (#RRGGBB) over the style's; None = the style's.
    pub title: Option<String>,
    pub color: Option<String>,
    /// The side this window's strip sits on; None = the
    /// layout's own side. A window on another side gets its own strip there and the game fits between.
    pub side: Option<Mode>,
}

impl Default for Piece {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: "window".into(),
            name: String::new(),
            target: Target::default(),
            visible: true,
            area: Area {
                x: 0.6,
                y: 0.6,
                w: 0.35,
                h: 0.35,
            },
            boxes: BTreeMap::new(),
            style: None,
            opacity: 100,
            title: None,
            color: None,
            side: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub mode: Mode,
    /// None = fitted to the game screen's shape.
    pub size: Option<f64>,
    /// A strip's own size by its side ("left", "right", "top", "bottom"), as a fraction of the canvas.
    /// A side without one follows `size`.
    pub sizes: BTreeMap<String, f64>,
    pub pieces: Vec<Piece>,
    /// The game screen stays off the stream: only the windows and cards show (an AI night without the desktop).
    pub no_screen: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            mode: Mode::Float,
            size: None,
            sizes: BTreeMap::new(),
            pieces: vec![],
            no_screen: false,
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
    let _ = std::fs::create_dir_all(&live.state_dir);
    let _ = std::fs::write(
        live.state_dir.join(FILE),
        serde_json::to_string_pretty(s).unwrap_or_default(),
    );
}

/// True once the user has used the layout; before that OBS stays as it is.
pub fn used(live: &LiveState) -> bool {
    live.state_dir.join(FILE).exists()
}

fn to_px(b: &Area, w: i64, h: i64) -> Rect {
    let r = |v: f64, s: i64| (v * s as f64).round() as i64;
    (r(b.x, w), r(b.y, h), r(b.w, w), r(b.h, h))
}

/// The game rect and the rect of each piece on a w x h canvas. `boxes` = float boxes of the visible pieces; split
/// modes stack the pieces evenly in the strip, except those with an own box (`own`, the user dragged it in this mode).
pub fn plan(
    mode: Mode,
    size: f64,
    boxes: &[Area],
    own: &[Option<Area>],
    w: i64,
    h: i64,
) -> (Rect, Vec<Rect>) {
    plan_sides(mode, size, boxes, own, &[], w, h)
}

/// `plan` with a side per piece (`sides`; None or missing = the layout's side). The layout's side always keeps its
/// strip. Another side that holds a piece gets a strip too: two strips on one axis share that axis's room half and
/// half, so the game keeps its width; a strip across (top or bottom beside a left strip) spans the game's column.
pub fn plan_sides(
    mode: Mode,
    size: f64,
    boxes: &[Area],
    own: &[Option<Area>],
    sides: &[Option<Mode>],
    w: i64,
    h: i64,
) -> (Rect, Vec<Rect>) {
    plan_strips(mode, size, boxes, own, sides, &BTreeMap::new(), w, h)
}

/// `plan_sides` with a size of its own per strip (`sizes`, by side key). A strip with its own size takes exactly that;
/// then the layout's side keeps the whole `size` instead of sharing it. The game always keeps a fifth of the canvas.
#[allow(clippy::too_many_arguments)]
pub fn plan_strips(
    mode: Mode,
    size: f64,
    boxes: &[Area],
    own: &[Option<Area>],
    sides: &[Option<Mode>],
    sizes: &BTreeMap<String, f64>,
    w: i64,
    h: i64,
) -> (Rect, Vec<Rect>) {
    let own: Vec<Option<Area>> = if own.len() == boxes.len() {
        own.to_vec()
    } else {
        vec![None; boxes.len()]
    };
    // with every piece in its own box the game took the whole canvas again and the pieces covered it
    if mode == Mode::Float || boxes.is_empty() {
        let rects = boxes
            .iter()
            .zip(&own)
            .map(|(b, o)| {
                to_px(
                    if mode == Mode::Float {
                        b
                    } else {
                        o.as_ref().unwrap_or(b)
                    },
                    w,
                    h,
                )
            })
            .collect();
        return ((0, 0, w, h), rects);
    }
    let size = size.clamp(0.2, 0.5);
    let side_of = |i: usize| {
        sides
            .get(i)
            .copied()
            .flatten()
            .filter(|m| *m != Mode::Float)
            .unwrap_or(mode)
    };
    let count = |m: Mode| {
        (0..own.len())
            .filter(|&i| own[i].is_none() && side_of(i) == m)
            .count() as i64
    };
    let (nl, nr, nt, nb) = (
        count(Mode::Left),
        count(Mode::Right),
        count(Mode::Top),
        count(Mode::Bottom),
    );
    let used = |m: Mode, n: i64| m == mode || n > 0;
    let along = matches!(mode, Mode::Left | Mode::Right);
    let (wfrac, hfrac) = if along {
        (size, DEFAULT_SIZE)
    } else {
        (DEFAULT_SIZE, size)
    };
    let share = |frac: f64, total: i64, me: bool, other: bool| -> i64 {
        if !me {
            0
        } else {
            (total as f64 * frac / if other { 2.0 } else { 1.0 }).round() as i64
        }
    };
    let (ul, ur, ut, ub) = (
        used(Mode::Left, nl),
        used(Mode::Right, nr),
        used(Mode::Top, nt),
        used(Mode::Bottom, nb),
    );
    // one strip: its own size if it has one; else the whole room when its partner has its own; else the shared rule
    let strip = |m: Mode, partner: Mode, frac: f64, total: i64, me: bool, other: bool| -> i64 {
        if !me {
            return 0;
        }
        match sizes.get(m.key()) {
            Some(v) => (total as f64 * v.clamp(0.1, 0.5)).round() as i64,
            None if other && sizes.contains_key(partner.key()) => {
                (total as f64 * frac).round() as i64
            }
            None => share(frac, total, me, other),
        }
    };
    let fit2 = |a: i64, b: i64, total: i64| -> (i64, i64) {
        let max = total * 4 / 5;
        if a + b > max {
            (a * max / (a + b), b * max / (a + b))
        } else {
            (a, b)
        }
    };
    let (lw, rw) = fit2(
        strip(Mode::Left, Mode::Right, wfrac, w, ul, ur),
        strip(Mode::Right, Mode::Left, wfrac, w, ur, ul),
        w,
    );
    let (th, bh) = fit2(
        strip(Mode::Top, Mode::Bottom, hfrac, h, ut, ub),
        strip(Mode::Bottom, Mode::Top, hfrac, h, ub, ut),
        h,
    );
    let (gx, gw) = (lw, w - lw - rw);
    let game = (gx, th, gw, h - th - bh);
    let mut k = [0i64; 4];
    let rects = (0..own.len())
        .map(|i| match &own[i] {
            Some(b) => to_px(b, w, h),
            None => match side_of(i) {
                Mode::Left => {
                    let c = h / nl.max(1);
                    k[0] += 1;
                    (0, (k[0] - 1) * c, lw, c)
                }
                Mode::Right => {
                    let c = h / nr.max(1);
                    k[1] += 1;
                    (w - rw, (k[1] - 1) * c, rw, c)
                }
                Mode::Top => {
                    let c = gw / nt.max(1);
                    k[2] += 1;
                    (gx + (k[2] - 1) * c, 0, c, th)
                }
                _ => {
                    let c = gw / nb.max(1);
                    k[3] += 1;
                    (gx + (k[3] - 1) * c, h - bh, c, bh)
                }
            },
        })
        .collect();
    (game, rects)
}

/// The biggest copy of a window of `size` px that fits `rect`, centred, with `m` px of frame room on every side and
/// the whole frame inside the canvas.
pub fn fit(rect: Rect, size: (i64, i64), w: i64, h: i64, m: i64) -> Rect {
    let (x, y, rw, rh) = rect;
    let f = |v: i64| v as f64;
    let sc = ((f(rw) - 2.0 * f(m)) / f(size.0))
        .min((f(rh) - 2.0 * f(m)) / f(size.1))
        .min((f(w) - 2.0 * f(m)) / f(size.0))
        .min((f(h) - 2.0 * f(m)) / f(size.1));
    let (cw, ch) = (
        ((f(size.0) * sc).round() as i64).max(1),
        ((f(size.1) * sc).round() as i64).max(1),
    );
    let cx = ((f(x) + (f(rw) - f(cw)) / 2.0).round() as i64).clamp(m, (w - m - cw).max(m));
    let cy = ((f(y) + (f(rh) - f(ch)) / 2.0).round() as i64).clamp(m, (h - m - ch).max(m));
    (cx, cy, cw, ch)
}

/// Where a framed window goes: the window's shape fitted in `rect`, the panel 5 px around it, the frame picture 8 px
/// around the panel (so 13 px of room, all inside the canvas).
pub fn dressed(rect: Rect, win: (i64, i64), w: i64, h: i64) -> (Rect, Rect, Rect) {
    let pane = fit(rect, win, w, h, PANEL_OUT + FRAME_OUT);
    let grow = |r: Rect, g: i64| (r.0 - g, r.1 - g, r.2 + 2 * g, r.3 + 2 * g);
    (
        pane,
        grow(pane, PANEL_OUT),
        grow(pane, PANEL_OUT + FRAME_OUT),
    )
}

/// A style from its key; None for "" and "none" (plain), an error for anything else.
/// "" = back to the style's own.
fn title_of(v: &str) -> Result<Option<String>, ApiError> {
    let t = v.trim();
    if t.chars().count() > 32 || t.chars().any(char::is_control) {
        return Err(ApiError::bad("A title is up to 32 letters on one line."));
    }
    Ok((!t.is_empty()).then(|| t.to_string()))
}

fn color_of(v: &str) -> Result<Option<String>, ApiError> {
    let c = v.trim();
    if c.is_empty() {
        return Ok(None);
    }
    if c.len() != 7 || !c.starts_with('#') || !c[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::bad("A colour looks like #D97757."));
    }
    Ok(Some(c.to_ascii_uppercase()))
}

/// The chip text, frame colour and chip text colour a framed piece shows: the user's own over the style's.
fn look(p: &Piece, st: &(&str, &str, &str, &str)) -> (String, String, String) {
    let label = p.title.clone().unwrap_or_else(|| st.1.into());
    match &p.color {
        // the chip text is a pale tint of the frame, as each style pairs them
        Some(c) => {
            let v = u32::from_str_radix(&c[1..], 16).unwrap_or(0xFF_FFFF);
            let pale = |sh: u32| (v >> sh & 0xFF) + (255 - (v >> sh & 0xFF)) * 7 / 10;
            (
                label,
                c.clone(),
                format!("#{:02X}{:02X}{:02X}", pale(16), pale(8), pale(0)),
            )
        }
        None => (label, st.2.into(), st.3.into()),
    }
}

fn style_key(v: &str) -> Result<Option<String>, ApiError> {
    if v.is_empty() || v == "none" {
        return Ok(None);
    }
    match STYLES.iter().find(|s| s.0 == v) {
        Some(s) => Ok(Some(s.0.into())),
        None => Err(ApiError::bad("No such terminal style.")),
    }
}

/// The style a new window most likely wants, from its title (an agent word in a Konsole title).
pub fn guess_style(app: &str, title: &str) -> Option<String> {
    if !app.eq_ignore_ascii_case("konsole") {
        return None;
    }
    let t = title.to_lowercase();
    ["agent", "helper", "bot"]
        .into_iter()
        .find(|k| t.contains(k))
        .map(String::from)
}

/// The strip size that leaves the game the shape of its screen (top and bottom: a 3440x1440 screen on a 2560x1440
/// canvas gives a 2560x1072 game and the strip the rest); the plain default when the screen is not that shape.
pub fn fitted_size(mode: Mode, screen: Option<(i64, i64)>, w: i64, h: i64) -> f64 {
    let Some((sw, sh)) = screen.filter(|s| s.0 > 0 && s.1 > 0) else {
        return DEFAULT_SIZE;
    };
    let raw = match mode {
        Mode::Top | Mode::Bottom => 1.0 - (w as f64 * sh as f64 / sw as f64) / h as f64,
        Mode::Left | Mode::Right => 1.0 - (h as f64 * sw as f64 / sh as f64) / w as f64,
        Mode::Float => return DEFAULT_SIZE,
    };
    if (0.2..=0.5).contains(&raw) {
        raw
    } else {
        DEFAULT_SIZE
    }
}

// ---- the desktop side ---------------------------------------------------------------------------------------

/// A window with its box on the desktop.
#[derive(Debug, PartialEq)]
pub struct Geom {
    pub id: String,
    pub app: String,
    pub rect: Rect,
}

/// `wmctrl -lGx` lines: id, desktop, x, y, w, h, `instance.class`, host, title.
pub fn parse_geoms(out: &str) -> Vec<Geom> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i)?.parse::<i64>().ok();
            let class = f.get(6)?;
            Some(Geom {
                id: f.first().filter(|i| i.starts_with("0x"))?.to_string(),
                app: class
                    .rsplit_once('.')
                    .map_or(*class, |(_, c)| c)
                    .to_string(),
                rect: (n(2)?, n(3)?, n(4)?, n(5)?),
            })
        })
        .collect()
}

async fn geoms(live: &LiveState) -> Vec<Geom> {
    let out = live.runner.run(&["wmctrl", "-lGx"]).await;
    if out.ok {
        parse_geoms(&out.stdout)
    } else {
        vec![]
    }
}

/// The window a piece points at: its X id while it lives, else the first of its program.
fn find_geom<'a>(gs: &'a [Geom], t: &Target) -> Option<&'a Geom> {
    gs.iter()
        .find(|g| g.id == t.id)
        .or_else(|| gs.iter().find(|g| !t.class.is_empty() && g.app == t.class))
}

// ---- the OBS side -------------------------------------------------------------------------------------------

fn input_name(p: &Piece) -> String {
    format!("AL {}", p.name)
}

struct Calc {
    cw: i64,
    ch: i64,
    size: f64,
    game: Rect,
    /// A rect for each visible piece, by its id.
    rects: Vec<(String, Rect, bool)>,
}

async fn calc(live: &LiveState, s: &Saved) -> Result<Calc, ApiError> {
    let (cw, ch) = banners::canvas(live).await?;
    let (w, h) = (cw as i64, ch as i64);
    let size = match s.size {
        Some(v) => v.clamp(0.2, 0.5),
        None if matches!(s.mode, Mode::Float) => DEFAULT_SIZE,
        None => {
            let stream = scenes::screen_map(live).remove("Game Screen");
            let screen = obs::obs_screens(&live.obs).await.ok().and_then(|l| {
                l.into_iter()
                    .find(|x| Some(&x.connector) == stream.as_ref())
                    .map(|x| (x.w, x.h))
            });
            fitted_size(s.mode, screen, w, h)
        }
    };
    let vis: Vec<&Piece> = s.pieces.iter().filter(|p| p.visible).collect();
    let boxes: Vec<Area> = vis.iter().map(|p| p.area).collect();
    let own: Vec<Option<Area>> = vis
        .iter()
        .map(|p| p.boxes.get(s.mode.key()).copied())
        .collect();
    let sides: Vec<Option<Mode>> = vis.iter().map(|p| p.side).collect();
    let (game, rects) = plan_strips(s.mode, size, &boxes, &own, &sides, &s.sizes, w, h);
    let rects = vis
        .iter()
        .zip(rects)
        .zip(&own)
        .map(|((p, r), o)| (p.id.clone(), r, o.is_none()))
        .collect();
    Ok(Calc {
        cw: w,
        ch: h,
        size,
        game,
        rects,
    })
}

fn frac(r: Rect, c: &Calc) -> Value {
    json!({"x": r.0 as f64 / c.cw as f64, "y": r.1 as f64 / c.ch as f64, "w": r.2 as f64 / c.cw as f64, "h": r.3 as f64 / c.ch as f64})
}

/// The mode, the strip size, the game rect, and every piece with its rect (null while hidden), as canvas fractions.
pub async fn view(live: &LiveState) -> Result<Value, ApiError> {
    need_obs(live)?;
    let s = load(live);
    let c = calc(live, &s).await?;
    let pieces: Vec<Value> = s
        .pieces
        .iter()
        .map(|p| {
            let hit = c.rects.iter().find(|r| r.0 == p.id);
            json!({"id": p.id, "name": p.name, "kind": p.kind, "visible": p.visible, "style": p.style, "opacity": p.opacity, "title": p.title, "color": p.color, "side": p.side,
                   "rect": hit.map(|r| frac(r.1, &c)), "slot": hit.is_some_and(|r| r.2)})
        })
        .collect();
    let styles: Vec<Value> = STYLES
        .iter()
        .map(|x| json!({"key": x.0, "label": x.1, "color": x.2}))
        .collect();
    // the strips on screen now, each with its size as a fraction of the canvas, for one slider per strip
    let mut strips: Vec<Value> = vec![];
    if s.mode != Mode::Float {
        for m in [Mode::Left, Mode::Right, Mode::Top, Mode::Bottom] {
            let rs: Vec<Rect> = s
                .pieces
                .iter()
                .filter(|p| p.visible && p.side.unwrap_or(s.mode) == m)
                .filter_map(|p| c.rects.iter().find(|r| r.0 == p.id && r.2).map(|r| r.1))
                .collect();
            if m != s.mode && rs.is_empty() {
                continue;
            }
            let along = matches!(m, Mode::Left | Mode::Right);
            let px = rs.first().map_or(0, |r| if along { r.2 } else { r.3 });
            let frac = if px > 0 {
                px as f64 / if along { c.cw } else { c.ch } as f64
            } else {
                c.size
            };
            strips.push(json!({"side": m, "size": frac, "own": s.sizes.contains_key(m.key())}));
        }
    }
    Ok(
        json!({"mode": s.mode, "screen": !s.no_screen, "size": c.size, "auto": s.size.is_none(), "game": frac(c.game, &c), "pieces": pieces, "strips": strips,
              "styles": styles, "inputs": INPUTS}),
    )
}

fn need_obs(live: &LiveState) -> Result<(), ApiError> {
    if live.obs.up() {
        Ok(())
    } else {
        Err(ApiError::bad("Start OBS first."))
    }
}

/// The item's box, and its crop for a window piece: OBS has no crop request of its own, the crop is part of the
/// transform (obs-websocket 5).
async fn set_rect(
    live: &LiveState,
    id: &Value,
    r: Rect,
    crop: Option<[i64; 4]>,
) -> Result<(), ApiError> {
    let mut t = json!({"positionX": r.0, "positionY": r.1, "alignment": 5,
        "boundsType": "OBS_BOUNDS_SCALE_INNER", "boundsAlignment": 0,
        "boundsWidth": r.2.max(1), "boundsHeight": r.3.max(1)});
    if let Some(c) = crop {
        for (k, v) in ["cropLeft", "cropTop", "cropRight", "cropBottom"]
            .into_iter()
            .zip(c)
        {
            t[k] = json!(v);
        }
    }
    live.obs
        .call(
            "SetSceneItemTransform",
            json!({"sceneName": SCENE, "sceneItemId": id, "sceneItemTransform": t}),
        )
        .await
        .map_err(obs_err)?;
    Ok(())
}

/// A new item in the Stream scene for `name`. OBS answers yes to RemoveInput but can keep the source alive
/// under its name, out of every scene; it cannot go back into a scene and its name blocks CreateInput, so Add window
/// did nothing. An input that can be put back is put back; a stuck one is renamed out of the way and made anew.
async fn new_item(
    live: &LiveState,
    name: &str,
    kind: &str,
    settings: Value,
) -> Result<Value, ApiError> {
    let create = || {
        live.obs.call(
            "CreateInput",
            json!({"sceneName": SCENE, "inputName": name, "inputKind": kind,
                                            "inputSettings": settings, "sceneItemEnabled": true}),
        )
    };
    if live
        .obs
        .safe("GetInputSettings", json!({"inputName": name}))
        .await
        .is_none()
    {
        return Ok(create().await.map_err(obs_err)?["sceneItemId"].clone());
    }
    let back = live
        .obs
        .call(
            "CreateSceneItem",
            json!({"sceneName": SCENE, "sourceName": name, "sceneItemEnabled": true}),
        )
        .await;
    if let Ok(r) = back {
        live.obs
            .call(
                "SetInputSettings",
                json!({"inputName": name, "inputSettings": settings}),
            )
            .await
            .map_err(obs_err)?;
        return Ok(r["sceneItemId"].clone());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    live.obs
        .call(
            "SetInputName",
            json!({"inputName": name, "newInputName": format!("{name} (old {stamp})")}),
        )
        .await
        .map_err(obs_err)?;
    Ok(create().await.map_err(obs_err)?["sceneItemId"].clone())
}

async fn enable(live: &LiveState, id: &Value, on: bool) -> Result<(), ApiError> {
    live.obs
        .call(
            "SetSceneItemEnabled",
            json!({"sceneName": SCENE, "sceneItemId": id, "sceneItemEnabled": on}),
        )
        .await
        .map_err(obs_err)?;
    Ok(())
}

/// The index of the lowest card (AI, BREAK, ...), read fresh from OBS.
async fn floor(live: &LiveState) -> Result<Option<i64>, ApiError> {
    let items = banners::stream_items(live).await?;
    Ok(ABOVE
        .iter()
        .filter_map(|n| banners::find(&items, n)?["sceneItemIndex"].as_i64())
        .min())
}

/// Puts OBS in line with the saved layout.
async fn apply(live: &LiveState, s: &Saved) -> Result<(), ApiError> {
    let c = calc(live, s).await?;
    let items = banners::stream_items(live).await?;
    for name in GAME {
        if let Some(i) = banners::find(&items, name) {
            set_rect(live, &i["sceneItemId"], c.game, None).await?;
        }
    }
    let wins = geoms(live).await;
    for p in &s.pieces {
        let want = c.rects.iter().find(|r| r.0 == p.id).map(|r| r.1);
        if p.kind == "input" {
            if let Some(i) = banners::find(&items, &p.target.id) {
                if let Some(rect) = want {
                    set_rect(live, &i["sceneItemId"], rect, None).await?;
                }
                enable(live, &i["sceneItemId"], want.is_some()).await?;
                if want.is_some() && p.opacity < 100 {
                    fade(live, p).await?;
                }
            }
            continue;
        }
        let name = input_name(p);
        let item = banners::find(&items, &name);
        let geom = find_geom(&wins, &p.target);
        let (Some(rect), Some(geom)) = (want, geom) else {
            // hidden, or its window is closed: off, not deleted
            if let Some(i) = item {
                enable(live, &i["sceneItemId"], false).await?;
            }
            for n in [panel_name(&name), frame_name(&name)] {
                if let Some(i) = banners::find(&items, &n) {
                    enable(live, &i["sceneItemId"], false).await?;
                }
            }
            continue;
        };
        // a framed window keeps its shape inside the rect, with room for the panel and the frame
        let style = p
            .style
            .as_deref()
            .and_then(|k| STYLES.iter().find(|s| s.0 == k));
        let (settings, shape) = window_capture(geom, &p.target);
        let dress = style.map(|_| dressed(rect, shape, c.cw, c.ch));
        let rect = dress.map_or(rect, |d| d.0);
        let id = match item.filter(|i| i["inputKind"] == "xcomposite_input") {
            Some(i) => {
                // a reopened window has a new id
                let have = live
                    .obs
                    .safe("GetInputSettings", json!({"inputName": name}))
                    .await;
                if have.is_none_or(|h| {
                    h["inputSettings"]["capture_window"] != settings["capture_window"]
                }) {
                    live.obs
                        .call(
                            "SetInputSettings",
                            json!({"inputName": name, "inputSettings": settings}),
                        )
                        .await
                        .map_err(obs_err)?;
                }
                i["sceneItemId"].clone()
            }
            None => {
                if item.is_some() {
                    // the old screen crop: it showed whatever lay over the window, so it makes way
                    let _ = live
                        .obs
                        .call("RemoveInput", json!({"inputName": name}))
                        .await;
                }
                let r = json!({"sceneItemId": new_item(live, &name, "xcomposite_input", settings.clone()).await?});
                // a new piece goes just under the lowest card, so the cards stay on top; read now, because a removal
                // above shifted every index (new pieces landed over Break black)
                if let Some(f) = floor(live).await? {
                    live.obs
                        .call("SetSceneItemIndex", json!({"sceneName": SCENE, "sceneItemId": r["sceneItemId"], "sceneItemIndex": f}))
                        .await
                        .map_err(obs_err)?;
                }
                r["sceneItemId"].clone()
            }
        };
        set_rect(live, &id, rect, None).await?;
        enable(live, &id, true).await?;
        match (style, dress) {
            (Some(st), Some((_, panel, image))) => {
                // where the piece is now (the list read at the start is stale after a removal or a new piece)
                let r = live
                    .obs
                    .call(
                        "GetSceneItemIndex",
                        json!({"sceneName": SCENE, "sceneItemId": id}),
                    )
                    .await
                    .map_err(obs_err)?;
                let at = r["sceneItemIndex"].as_i64();
                let (label, color, chip) = look(p, st);
                put_frame(
                    live,
                    &items,
                    p,
                    &name,
                    (&label, &color, &chip),
                    (panel, image),
                    at,
                )
                .await?;
            }
            _ => {
                for n in [panel_name(&name), frame_name(&name)] {
                    if banners::find(&items, &n).is_some() {
                        let _ = live.obs.call("RemoveInput", json!({"inputName": n})).await;
                    }
                }
            }
        }
        if p.opacity < 100 {
            fade(live, p).await?;
        }
    }
    Ok(())
}

/// Konsole's tool bar (New Tab, Split View, Copy, Paste): cut off so the stream sees the terminal only.
const KONSOLE_BAR: i64 = 46;

/// OBS window capture of a piece's window and the shape it shows. A screen crop would show every window lying over
/// it and copy the whole screen for each piece; a window capture takes the window from the compositor, covered or not.
fn window_capture(g: &Geom, t: &Target) -> (Value, (i64, i64)) {
    let cut = if g.app == "konsole" { KONSOLE_BAR } else { 0 };
    let wid = u64::from_str_radix(g.id.trim_start_matches("0x"), 16).unwrap_or_default();
    let cfg = json!({"capture_window": format!("{wid}\r\n{}\r\n{}", t.title, g.app), "show_cursor": false,
                     "cut_top": cut, "cut_left": 0, "cut_right": 0, "cut_bot": 0, "exclude_alpha": true});
    (cfg, (g.rect.2, (g.rect.3 - cut).max(1)))
}

fn panel_name(piece: &str) -> String {
    format!("{piece} panel")
}

fn frame_name(piece: &str) -> String {
    format!("{piece} frame")
}

/// An item at x, y at its own size (a colour or picture source has no crop and no bounds box).
async fn put_at(live: &LiveState, id: &Value, x: i64, y: i64) -> Result<(), ApiError> {
    let t = json!({"positionX": x, "positionY": y, "alignment": 5, "boundsType": "OBS_BOUNDS_NONE",
                   "scaleX": 1.0, "scaleY": 1.0});
    live.obs
        .call(
            "SetSceneItemTransform",
            json!({"sceneName": SCENE, "sceneItemId": id, "sceneItemTransform": t}),
        )
        .await
        .map_err(obs_err)?;
    enable(live, id, true).await
}

/// The black panel just under the piece and the frame picture just over it. `at` = the piece's index: OBS puts a
/// new item on top, so each new one is moved next to the piece (the piece moves up by one for the panel).
async fn put_frame(
    live: &LiveState,
    items: &[Value],
    p: &Piece,
    name: &str,
    (label, color, chip): (&str, &str, &str),
    (panel, image): (Rect, Rect),
    mut at: Option<i64>,
) -> Result<(), ApiError> {
    let pn = panel_name(name);
    let settings = json!({"color": PANEL_COLOR, "width": panel.2, "height": panel.3});
    let pid = match banners::find(items, &pn) {
        Some(i) => {
            live.obs
                .call(
                    "SetInputSettings",
                    json!({"inputName": pn, "inputSettings": settings}),
                )
                .await
                .map_err(obs_err)?;
            i["sceneItemId"].clone()
        }
        None => {
            let r = json!({"sceneItemId": new_item(live, &pn, "color_source_v3", settings.clone()).await?});
            if let Some(a) = at {
                live.obs
                    .call("SetSceneItemIndex", json!({"sceneName": SCENE, "sceneItemId": r["sceneItemId"], "sceneItemIndex": a}))
                    .await
                    .map_err(obs_err)?;
                at = Some(a + 1);
            }
            r["sceneItemId"].clone()
        }
    };
    put_at(live, &pid, panel.0, panel.1).await?;
    // the picture is named by size, style and the user's own look, so a change makes a new file and OBS loads it
    let own = if p.title.is_some() || p.color.is_some() {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (label, color).hash(&mut h);
        format!("-{:08x}", h.finish() as u32)
    } else {
        String::new()
    };
    let file = live.state_dir.join(format!(
        "frame-{}-{}x{}-{}{own}.png",
        p.id,
        image.2,
        image.3,
        p.style.as_deref().unwrap_or("")
    ));
    if !file.exists() {
        let maker = live.state_dir.join("frame_card.py");
        if std::fs::read_to_string(&maker).ok().as_deref() != Some(MAKER) {
            std::fs::write(&maker, MAKER)
                .map_err(|e| ApiError::bad(format!("Cannot keep the frame maker: {e}")))?;
        }
        let a = |v: i64| v.to_string();
        let (x, y) = (FRAME_OUT, FRAME_OUT);
        let out = live
            .runner
            .run(&[
                "python3",
                &maker.to_string_lossy(),
                &file.to_string_lossy(),
                &a(image.2),
                &a(image.3),
                &a(x),
                &a(y),
                &a(panel.2),
                &a(panel.3),
                label,
                color,
                chip,
            ])
            .await;
        if !out.ok || !out.stdout.starts_with("ok") {
            // the panel alone still shows; the layout does not fail over a missing frame
            tracing::warn!("live: the frame for {name} could not be drawn");
            return Ok(());
        }
        let keep = format!("frame-{}-", p.id);
        for e in std::fs::read_dir(&live.state_dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with(&keep) && n.ends_with(".png") && e.path() != file {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let (fname, path) = (frame_name(name), file.to_string_lossy().into_owned());
    let fid = match banners::find(items, &fname) {
        Some(i) => {
            let have = live
                .obs
                .safe("GetInputSettings", json!({"inputName": fname}))
                .await;
            if have.is_none_or(|h| h["inputSettings"]["file"].as_str() != Some(path.as_str())) {
                live.obs
                    .call(
                        "SetInputSettings",
                        json!({"inputName": fname, "inputSettings": {"file": path}}),
                    )
                    .await
                    .map_err(obs_err)?;
            }
            i["sceneItemId"].clone()
        }
        None => {
            let r = json!({"sceneItemId": new_item(live, &fname, "image_source", json!({"file": path})).await?});
            if let Some(a) = at {
                live.obs
                    .call("SetSceneItemIndex", json!({"sceneName": SCENE, "sceneItemId": r["sceneItemId"], "sceneItemIndex": a + 1}))
                    .await
                    .map_err(obs_err)?;
            }
            r["sceneItemId"].clone()
        }
    };
    put_at(live, &fid, image.0, image.1).await
}

/// After a profile switch (the canvas changes size): lays the stream out again, only if the user uses the layout.
pub async fn reapply(live: &LiveState) {
    if used(live) && live.obs.up() {
        let _lock = LOCK.lock().await;
        if let Err(e) = apply(live, &load(live)).await {
            tracing::warn!("live: layout after profile switch: {}", e.message());
        }
    }
}

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Deserialize)]
pub struct Set {
    pub mode: Option<Mode>,
    pub size: Option<f64>,
    /// Back to the size that fits the game screen.
    pub auto: Option<bool>,
    /// With `size`: only this strip ("left", "right", "top", "bottom") gets it. With `auto`: that strip follows the layout again.
    pub side: Option<String>,
    /// false = keep the game screen off the stream.
    pub screen: Option<bool>,
}

pub async fn set(live: &LiveState, req: Set) -> Result<Value, ApiError> {
    need_obs(live)?;
    let _lock = LOCK.lock().await;
    let mut s = load(live);
    if let Some(m) = req.mode {
        s.mode = m;
    }
    if let Some(v) = req.screen {
        s.no_screen = !v;
    }
    match req.side.as_deref().filter(|k| !k.is_empty()) {
        Some(k) => {
            if !["left", "right", "top", "bottom"].contains(&k) {
                return Err(ApiError::bad("A side is left, right, top or bottom."));
            }
            if let Some(v) = req.size.filter(|v| v.is_finite()) {
                s.sizes.insert(k.into(), v.clamp(0.1, 0.5));
            }
            if req.auto == Some(true) {
                s.sizes.remove(k);
            }
        }
        None => {
            if let Some(v) = req.size.filter(|v| v.is_finite()) {
                s.size = Some(v.clamp(0.2, 0.5));
            }
            if req.auto == Some(true) {
                s.size = None;
            }
        }
    }
    save(live, &s);
    apply(live, &s).await?;
    view(live).await
}

#[derive(Debug, Default, Deserialize)]
pub struct PieceReq {
    /// A window id from the window list (`0x04a00007`).
    pub add: Option<String>,
    pub id: Option<String>,
    pub visible: Option<bool>,
    #[serde(rename = "box")]
    pub area: Option<Area>,
    /// One of `INPUTS`: an OBS source the user already has, placed as a piece.
    pub add_input: Option<String>,
    /// Back into the strip (drops the own box of this mode).
    pub slot: Option<bool>,
    pub remove: Option<bool>,
    /// A key of `STYLES`; "" or "none" = plain.
    pub style: Option<String>,
    /// 20 to 100 %.
    pub opacity: Option<u8>,
    /// The frame's chip text and colour; "" = the style's own.
    pub title: Option<String>,
    pub color: Option<String>,
    /// "left", "right", "top" or "bottom": this window's own side; "" = the layout's side. It goes back into a strip.
    pub side: Option<String>,
}

fn unique_name(s: &Saved, app: &str) -> String {
    let base: String = app.chars().take(24).collect();
    let base = base[..1].to_uppercase() + &base[1..];
    (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|c| !s.pieces.iter().any(|p| &p.name == c))
        .unwrap_or_default()
}

pub async fn piece(live: &LiveState, req: PieceReq) -> Result<Value, ApiError> {
    need_obs(live)?;
    let _lock = LOCK.lock().await;
    let mut s = load(live);
    if let Some(src) = req.add_input.as_deref() {
        let Some(src) = INPUTS.iter().find(|n| **n == src) else {
            return Err(ApiError::bad("That OBS source cannot be a piece."));
        };
        if banners::find(&banners::stream_items(live).await?, src).is_none() {
            return Err(ApiError::bad("That source is not in the Stream scene."));
        }
        if !s
            .pieces
            .iter()
            .any(|p| p.kind == "input" && p.target.id == *src)
        {
            s.pieces.push(Piece {
                id: format!(
                    "p{}",
                    s.pieces
                        .iter()
                        .filter_map(|p| p.id[1..].parse::<u32>().ok())
                        .max()
                        .unwrap_or(0)
                        + 1
                ),
                name: src.to_string(),
                kind: "input".into(),
                target: Target {
                    id: src.to_string(),
                    class: String::new(),
                    title: src.to_string(),
                },
                area: Area {
                    x: 0.6,
                    y: 0.6,
                    w: 0.35,
                    h: 0.35,
                },
                ..Piece::default()
            });
        }
        s.pieces
            .iter_mut()
            .filter(|p| p.target.id == *src)
            .for_each(|p| p.visible = true);
    } else if let Some(wid) = req.add.as_deref() {
        let wins = scenes::list_windows(live).await?;
        let Some(w) = wins.iter().find(|w| w.id == wid) else {
            return Err(ApiError::bad("That window is closed."));
        };
        // a click that seemed to do nothing added the same Konsole three times; one window, one piece
        if let Some(p) = s.pieces.iter_mut().find(|p| p.target.id == wid) {
            p.visible = true;
            save(live, &s);
            apply(live, &s).await?;
            return view(live).await;
        }
        let (cw, ch) = banners::canvas(live).await?;
        // its box starts with the window's shape
        let shape = geoms(live)
            .await
            .into_iter()
            .find(|g| g.id == wid)
            .map_or(0.56, |g| g.rect.3 as f64 / g.rect.2.max(1) as f64);
        let bw = 0.3;
        let bh = (bw * shape * cw / ch).clamp(0.05, 0.6);
        let name = unique_name(&s, &w.app);
        s.pieces.push(Piece {
            id: format!(
                "p{}",
                s.pieces
                    .iter()
                    .filter_map(|p| p.id[1..].parse::<u32>().ok())
                    .max()
                    .unwrap_or(0)
                    + 1
            ),
            name,
            style: guess_style(&w.app, &w.title),
            target: Target {
                id: w.id.clone(),
                class: w.app.clone(),
                title: w.title.clone(),
            },
            area: Area {
                x: 1.0 - bw - 0.02,
                y: 1.0 - bh - 0.02,
                w: bw,
                h: bh,
            },
            ..Piece::default()
        });
    } else {
        let Some(i) = s.pieces.iter().position(|p| Some(&p.id) == req.id.as_ref()) else {
            return Err(ApiError::bad("No such piece."));
        };
        let mode = s.mode.key();
        if req.remove == Some(true) {
            let gone = s.pieces.remove(i);
            if gone.kind == "input" {
                // The user's own OBS source: hidden, never deleted
                if let Some(it) =
                    banners::find(&banners::stream_items(live).await?, &gone.target.id)
                {
                    enable(live, &it["sceneItemId"], false).await?;
                }
            } else {
                // an input that is not there is fine: it was never made
                let n = input_name(&gone);
                for i in [n.clone(), panel_name(&n), frame_name(&n)] {
                    let _ = live.obs.call("RemoveInput", json!({"inputName": i})).await;
                }
            }
        } else {
            let p = &mut s.pieces[i];
            if let Some(v) = req.visible {
                p.visible = v;
            }
            if let Some(a) = req.area {
                if s.mode == Mode::Float {
                    p.area = clamp(a);
                } else {
                    p.boxes.insert(mode.into(), clamp(a));
                }
            }
            if req.slot == Some(true) {
                p.boxes.remove(mode);
            }
            if let Some(v) = req.side.as_deref() {
                p.side = match v {
                    "" | "auto" => None,
                    "left" => Some(Mode::Left),
                    "right" => Some(Mode::Right),
                    "top" => Some(Mode::Top),
                    "bottom" => Some(Mode::Bottom),
                    _ => return Err(ApiError::bad("A side is left, right, top or bottom.")),
                };
                p.boxes.remove(mode);
            }
            if let Some(v) = req.style.as_deref() {
                p.style = style_key(v)?;
            }
            if let Some(o) = req.opacity {
                p.opacity = o.clamp(20, 100);
            }
            if let Some(t) = req.title.as_deref() {
                p.title = title_of(t)?;
            }
            if let Some(c) = req.color.as_deref() {
                p.color = color_of(c)?;
            }
        }
    }
    save(live, &s);
    apply(live, &s).await?;
    // apply leaves solid pieces alone, so the way back to 100 % is sent here
    let solid = req.opacity.is_some_and(|o| o >= 100);
    if let Some(p) = req
        .id
        .as_ref()
        .filter(|_| solid)
        .and_then(|id| s.pieces.iter().find(|p| &p.id == id))
    {
        fade(live, p).await?;
    }
    view(live).await
}

const FADE: &str = "Opacity";

/// Sets a piece's opacity (and its panel's) with a colour filter, made on first use.
async fn fade(live: &LiveState, p: &Piece) -> Result<(), ApiError> {
    let src = if p.kind == "input" {
        p.target.id.clone()
    } else {
        input_name(p)
    };
    let mut names = vec![src.clone()];
    if p.style.is_some() && p.kind != "input" {
        names.push(panel_name(&src));
    }
    let settings = json!({"opacity": f64::from(p.opacity) / 100.0});
    for n in names {
        let set = json!({"sourceName": n, "filterName": FADE, "filterSettings": settings});
        if live.obs.call("SetSourceFilterSettings", set).await.is_err() && p.opacity < 100 {
            live.obs
                .call("CreateSourceFilter", json!({"sourceName": n, "filterName": FADE, "filterKind": "color_filter_v2", "filterSettings": settings}))
                .await
                .map_err(obs_err)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod side_tests {
    use super::*;
    const B: Area = Area {
        x: 0.6,
        y: 0.6,
        w: 0.35,
        h: 0.35,
    };

    #[test]
    fn a_window_on_the_other_side_gets_its_own_strip_and_the_game_keeps_its_width() {
        let (game, r) = plan_sides(
            Mode::Left,
            0.4,
            &[B, B],
            &[None, None],
            &[None, Some(Mode::Right)],
            1000,
            500,
        );
        assert_eq!(game, (200, 0, 600, 500));
        assert_eq!(r, vec![(0, 0, 200, 500), (800, 0, 200, 500)]);
    }

    #[test]
    fn a_window_on_top_sits_over_the_game_column() {
        let (game, r) = plan_sides(
            Mode::Left,
            0.4,
            &[B, B],
            &[None, None],
            &[None, Some(Mode::Top)],
            1000,
            400,
        );
        assert_eq!(game, (400, 100, 600, 300));
        assert_eq!(r, vec![(0, 0, 400, 400), (400, 0, 600, 100)]);
    }

    #[test]
    fn each_strip_can_have_its_own_size() {
        let sizes: BTreeMap<String, f64> = [("right".to_string(), 0.1)].into();
        let (game, r) = plan_strips(
            Mode::Left,
            0.4,
            &[B, B],
            &[None, None],
            &[None, Some(Mode::Right)],
            &sizes,
            1000,
            500,
        );
        assert_eq!(game, (400, 0, 500, 500)); // left keeps the whole 0.4, right takes its own 0.1
        assert_eq!(r, vec![(0, 0, 400, 500), (900, 0, 100, 500)]);
        let both: BTreeMap<String, f64> =
            [("left".to_string(), 0.5), ("right".to_string(), 0.5)].into();
        let (game, _) = plan_strips(
            Mode::Left,
            0.4,
            &[B, B],
            &[None, None],
            &[None, Some(Mode::Right)],
            &both,
            1000,
            500,
        );
        assert_eq!(game, (400, 0, 200, 500)); // the game keeps a fifth of the canvas
    }

    #[test]
    fn without_sides_it_is_the_old_plan() {
        for m in [Mode::Left, Mode::Right, Mode::Top, Mode::Bottom] {
            assert_eq!(
                plan_sides(m, 0.3, &[B, B], &[None, None], &[None, None], 1920, 1080),
                plan(m, 0.3, &[B, B], &[None, None], 1920, 1080)
            );
        }
        assert_eq!(
            plan(Mode::Bottom, 0.3, &[B], &[None], 1000, 1000),
            ((0, 0, 1000, 700), vec![(0, 700, 1000, 300)])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Area = Area {
        x: 0.6,
        y: 0.6,
        w: 0.35,
        h: 0.35,
    };

    #[test]
    fn plan_floats_pieces_over_the_whole_game() {
        assert_eq!(
            plan(Mode::Float, 0.3, &[B], &[None], 1920, 1080),
            ((0, 0, 1920, 1080), vec![(1152, 648, 672, 378)])
        );
        assert_eq!(
            plan(Mode::Right, 0.25, &[B, B], &[None, None], 1920, 1080),
            (
                (0, 0, 1440, 1080),
                vec![(1440, 0, 480, 540), (1440, 540, 480, 540)]
            )
        );
        assert_eq!(
            plan(Mode::Top, 0.5, &[B, B], &[None, None], 2560, 1440).0,
            (0, 720, 2560, 720)
        );
        assert_eq!(
            plan(Mode::Bottom, 0.3, &[B], &[None], 1000, 1000),
            ((0, 0, 1000, 700), vec![(0, 700, 1000, 300)])
        );
        assert_eq!(
            plan(Mode::Left, 0.3, &[], &[], 1920, 1080),
            ((0, 0, 1920, 1080), vec![])
        );
        // a piece with its own box keeps it and the others share the strip
        assert_eq!(
            plan(
                Mode::Right,
                0.25,
                &[B, B, B],
                &[None, Some(B), None],
                1920,
                1080
            ),
            (
                (0, 0, 1440, 1080),
                vec![
                    (1440, 0, 480, 540),
                    (1152, 648, 672, 378),
                    (1440, 540, 480, 540)
                ]
            )
        );
        // a strip stays a strip while there are pieces: one in its own box never brings the game back under it
        assert_eq!(
            plan(Mode::Left, 0.3, &[B], &[Some(B)], 1920, 1080),
            ((576, 0, 1344, 1080), vec![(1152, 648, 672, 378)])
        );
        // the size is held between 20 and 50 %
        assert_eq!(
            plan(Mode::Left, 0.9, &[B], &[None], 1000, 1000).0,
            (500, 0, 500, 1000)
        );
    }

    #[test]
    fn fit_keeps_the_window_shape_and_stays_on_the_canvas() {
        assert_eq!(
            fit((0, 0, 400, 200), (1600, 900), 1920, 1080, 0),
            (22, 0, 356, 200)
        );
        assert_eq!(
            fit((1800, 900, 300, 300), (1600, 900), 1920, 1080, 0),
            (1620, 911, 300, 169)
        );
        assert_eq!(
            fit((0, 0, 4000, 4000), (1150, 647), 1920, 1080, 13),
            (34, 13, 1873, 1054)
        );
        let r = fit((1152, 680, 768, 400), (1137, 666), 1920, 1080, 0);
        assert_eq!(fit(r, (1137, 666), 1920, 1080, 0), r);
        assert!(r.0 + r.2 <= 1920 && r.1 + r.3 <= 1080);
    }

    #[test]
    fn a_framed_window_keeps_its_shape_with_13_px_of_room() {
        // 800x600 in a 768x576 box: 4:3 stays, panel 5 px and frame picture 13 px outside the window
        let (pane, panel, image) = dressed((1741, 835, 768, 576), (800, 600), 2560, 1440);
        assert_eq!(pane, (1759, 835 + 13, 733, 550));
        assert_eq!(panel, (1754, 843, 743, 560));
        assert_eq!(image, (1746, 835, 759, 576));
        // a box in the corner is pushed so the whole frame stays on the canvas
        let (p, _, i) = dressed((2500, 1400, 400, 300), (800, 600), 2560, 1440);
        assert!(i.0 + i.2 <= 2560 && i.1 + i.3 <= 1440 && (p.2 * 3 - p.3 * 4).abs() <= 3);
    }

    #[test]
    fn styles_come_from_the_title_and_the_list() {
        assert_eq!(
            guess_style("konsole", "agent - art-lab").as_deref(),
            Some("agent")
        );
        assert_eq!(
            guess_style("konsole", "bot -p main").as_deref(),
            Some("bot")
        );
        assert_eq!(guess_style("konsole", "user@host: ~"), None);
        assert_eq!(guess_style("okular", "agent.pdf"), None);
        assert_eq!(style_key("gold").ok().flatten().as_deref(), Some("gold"));
        assert_eq!(style_key("none").ok().flatten(), None);
        assert_eq!(style_key("").ok().flatten(), None);
        assert!(style_key("pink").is_err());
    }

    #[test]
    fn the_game_gets_the_shape_of_its_screen() {
        // a 3440x1440 screen on a 2560x1440 canvas: a 2560x1072 game, the strip the rest
        let size = fitted_size(Mode::Top, Some((3440, 1440)), 2560, 1440);
        assert_eq!(
            plan(Mode::Top, size, &[B], &[None], 2560, 1440).0,
            (0, 368, 2560, 1072)
        );
        assert_eq!(
            plan(Mode::Bottom, size, &[B], &[None], 2560, 1440).0,
            (0, 0, 2560, 1072)
        );
        // no screen, a 16:9 screen (nothing to fill) and a side strip on a wider screen: the plain default
        assert_eq!(fitted_size(Mode::Top, None, 2560, 1440), 0.25);
        assert_eq!(fitted_size(Mode::Top, Some((2560, 1440)), 2560, 1440), 0.25);
        assert_eq!(
            fitted_size(Mode::Right, Some((3440, 1440)), 2560, 1440),
            0.25
        );
    }

    #[test]
    fn windows_and_the_capture_that_shows_them() {
        let g = parse_geoms(
            "0x04a00007  0 100  50   1150 647  konsole.konsole  host     user@host: ~\n\
             0x04a00009  0 3500 20   800  600  okular.okular    host     a.pdf\nnot a line\n",
        );
        assert_eq!(g.len(), 2);
        assert_eq!(
            (g[0].app.as_str(), g[0].rect),
            ("konsole", (100, 50, 1150, 647))
        );
        // what OBS gets: the window by its id (decimal), Konsole's tool bar cut off, and the shape it shows
        let (cfg, shape) = window_capture(
            &g[0],
            &Target {
                id: g[0].id.clone(),
                class: "konsole".into(),
                title: "~ : agent".into(),
            },
        );
        assert_eq!(cfg["capture_window"], "77594631\r\n~ : agent\r\nkonsole");
        assert_eq!((cfg["cut_top"].as_i64(), shape), (Some(46), (1150, 601)));
        assert_eq!(window_capture(&g[1], &Target::default()).0["cut_top"], 0);
    }
}
