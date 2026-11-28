//! The stream music: a shuffled loop of local files, played into the null sink `stream_break`, which OBS hears
//! on its own input. Volume on the stream is that OBS input's volume; "Also on my PC" is a loopback from the
//! sink's monitor to the speaker.

use super::audio;
use super::scenes::obs_err;
use super::LiveState;
use crate::api::ApiError;
use rand::seq::IndexedRandom;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub const SINK: &str = "stream_break";
/// The OBS input that plays the break music.
pub const INPUT: &str = "Break music";
const SCENE: &str = "Stream";
const EXTENSIONS: [&str; 7] = ["webm", "opus", "m4a", "mp3", "ogg", "flac", "wav"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    on: bool,
    stream_db: f64,
    pc: bool,
    /// Off: the songs follow by name.
    shuffle: bool,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            on: false,
            stream_db: -8.0,
            pc: false,
            shuffle: true,
        }
    }
}

/// What the page shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicView {
    pub on: bool,
    pub stream_db: f64,
    pub pc: bool,
    pub shuffle: bool,
    pub now: String,
    /// Epoch ms when the playing song was at 0:00 (before now when it began mid-song): the page counts the
    /// position itself, so the status does not change every second.
    pub song_started_ms: u64,
    /// 0 when unknown.
    pub song_length_s: f64,
    /// The folder playing: the break music or a library folder the user picked a song from.
    pub playing_from: String,
}

#[derive(Default)]
struct Inner {
    saved: Saved,
    /// Bumped by every start and stop: a loop of an older generation ends and starts no player.
    gen: u64,
    running: bool,
    stop: Option<oneshot::Sender<()>>,
    now: String,
    song_started_ms: u64,
    song_length_s: f64,
    /// A folder the user picked a song from (the library's Music): the loop shuffles it instead of `dir` until off.
    playlist: Option<PathBuf>,
    /// The song the user picked: it plays first, from its start.
    pick: Option<PathBuf>,
}

pub struct Music {
    dir: PathBuf,
    file: PathBuf,
    /// One change at a time.
    op: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Patch {
    pub on: Option<bool>,
    pub stream_db: Option<f64>,
    pub pc: Option<bool>,
    pub shuffle: Option<bool>,
}

impl Music {
    pub fn new(state_dir: &Path, music_dir: PathBuf) -> Self {
        let file = state_dir.join("music.json");
        let saved = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            dir: music_dir,
            file,
            op: Default::default(),
            inner: Mutex::new(Inner {
                saved,
                ..Default::default()
            }),
        }
    }

    pub fn view(&self) -> MusicView {
        let i = self.inner.lock().unwrap();
        let playing = i.running && !i.now.is_empty();
        MusicView {
            on: i.saved.on,
            stream_db: i.saved.stream_db,
            pc: i.saved.pc,
            shuffle: i.saved.shuffle,
            now: if playing {
                i.now.clone()
            } else {
                String::new()
            },
            song_started_ms: if playing { i.song_started_ms } else { 0 },
            song_length_s: if playing { i.song_length_s } else { 0.0 },
            playing_from: i
                .playlist
                .as_deref()
                .unwrap_or(&self.dir)
                .display()
                .to_string(),
        }
    }

    fn playlist(&self) -> PathBuf {
        let i = self.inner.lock().unwrap();
        i.playlist.clone().unwrap_or_else(|| self.dir.clone())
    }

    /// Music files of the folder playing now, sorted by name.
    pub fn files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.playlist())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| EXTENSIONS.contains(&e.to_lowercase().as_str()))
            })
            .collect();
        v.sort();
        v
    }

    fn save(&self, s: &Saved) {
        // atomic: write beside it, then rename
        let tmp = self.file.with_extension("json.tmp");
        let done = || -> std::io::Result<()> {
            if let Some(d) = self.file.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&tmp, serde_json::to_vec(s)?)?;
            std::fs::rename(&tmp, &self.file)
        };
        if let Err(e) = done() {
            tracing::warn!("live: cannot save music.json: {e}");
        }
    }

    fn stop_player(&self) {
        let mut i = self.inner.lock().unwrap();
        i.gen += 1;
        i.running = false;
        i.now.clear();
        if let Some(tx) = i.stop.take() {
            let _ = tx.send(());
        }
    }
}

/// `pkill` pattern for a decoder of this or an older server: the folder and its parent are in its command line
/// (two names, so the library's plain "Music" folder matches no other ffmpeg).
fn leftover_pattern(dir: &Path) -> String {
    let name = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .chars()
            .fold(String::new(), |mut out, c| {
                // The user names the folders: "Best (2026)" must match itself, not a regex group
                if "\\.+*?()|[]{}^$".contains(c) {
                    out.push('\\');
                }
                out.push(c);
                out
            })
    };
    format!(
        "^ffmpeg -loglevel quiet .*/{}/{}/",
        name(dir.parent()),
        name(Some(dir))
    )
}

async fn kill_leftovers(live: &LiveState) {
    let mut dirs = vec![live.music.dir.clone()];
    dirs.push(live.music.playlist());
    dirs.dedup();
    for dir in dirs {
        live.runner
            .run(&["pkill", "-f", &leftover_pattern(&dir)])
            .await;
    }
}

/// The null sink the music plays into, made when missing.
async fn ensure_sink(live: &LiveState) {
    if !audio::sinks(live.runner.as_ref())
        .await
        .iter()
        .any(|s| s.name == SINK)
    {
        live.runner
            .run(&[
                "pactl",
                "load-module",
                "module-null-sink",
                &format!("sink_name={SINK}"),
                "sink_properties=device.description=Stream_Break_Music",
            ])
            .await;
    }
}

/// OBS: the music input in scene Stream (made when missing) and, when `volume`, its volume. OBS closed is fine:
/// the round does it when OBS comes up.
async fn sync_obs(live: &LiveState, volume: bool) -> Result<(), ApiError> {
    if !live.obs.up() {
        return Ok(());
    }
    let items = live
        .obs
        .call("GetSceneItemList", json!({"sceneName": SCENE}))
        .await
        .map_err(obs_err)?;
    let there = items["sceneItems"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|i| i["sourceName"] == INPUT);
    if !there {
        live.obs
            .call(
                "CreateInput",
                json!({"sceneName": SCENE, "inputName": INPUT, "inputKind": "pulse_output_capture",
                       "inputSettings": {"device_id": format!("{SINK}.monitor")}}),
            )
            .await
            .map_err(obs_err)?;
    }
    if volume || !there {
        let db = live.music.inner.lock().unwrap().saved.stream_db;
        live.obs
            .call(
                "SetInputVolume",
                json!({"inputName": INPUT, "inputVolumeDb": db}),
            )
            .await
            .map_err(obs_err)?;
    }
    Ok(())
}

/// "Also on my PC": every loopback of the music sink goes away; one to the speaker comes when `on`. Never to
/// `stream_desktop` (OBS would hear it twice) and `sink_dont_move`, so an unplugged speaker ends the copy.
async fn apply_pc(live: &LiveState, on: bool) -> Result<(), ApiError> {
    let source = format!("source={SINK}.monitor");
    let modules = live
        .runner
        .run(&["pactl", "list", "short", "modules"])
        .await;
    for line in modules.stdout.lines() {
        if line.contains("module-loopback") && line.contains(&source) {
            if let Some(id) = line.split_whitespace().next() {
                live.runner.run(&["pactl", "unload-module", id]).await;
            }
        }
    }
    if !on {
        return Ok(());
    }
    let speaker = &live.speaker;
    let sinks = audio::sinks(live.runner.as_ref()).await;
    if speaker == super::calls::STREAM_SINK || !sinks.iter().any(|s| &s.name == speaker) {
        return Err(ApiError::bad("The speaker is not there."));
    }
    ensure_sink(live).await;
    let sink = format!("sink={speaker}");
    live.runner
        .run(&[
            "pactl",
            "load-module",
            "module-loopback",
            &source,
            &sink,
            "latency_msec=100",
            "sink_dont_move=true",
            "source_dont_move=true",
        ])
        .await;
    Ok(())
}

async fn start(live: &Arc<LiveState>) -> Result<(), ApiError> {
    let m = &live.music;
    if m.files().is_empty() {
        return Err(ApiError::bad(format!(
            "There is no music in {}.",
            m.playlist().display()
        )));
    }
    kill_leftovers(live).await;
    ensure_sink(live).await;
    sync_obs(live, true).await?;
    let (gen, pc) = {
        let mut i = m.inner.lock().unwrap();
        i.gen += 1;
        i.running = true;
        (i.gen, i.saved.pc)
    };
    if pc {
        apply_pc(live, true).await?;
    }
    tokio::spawn(play_loop(live.clone(), gen));
    Ok(())
}

async fn stop(live: &LiveState) {
    live.music.stop_player();
    kill_leftovers(live).await;
    // off ends the user's pick: the next on plays the break music again
    let mut i = live.music.inner.lock().unwrap();
    i.playlist = None;
    i.pick = None;
}

/// Plays the folder, shuffled or by name, again and again, until the generation changes. The next song is chosen
/// when one ends, so Shuffle counts from the next song. The first file starts somewhere in the middle when it is a
/// long mix, so every start sounds different.
async fn play_loop(live: Arc<LiveState>, gen: u64) {
    let mut first = true;
    let mut played: Vec<PathBuf> = Vec::new();
    let mut last: Option<PathBuf> = None;
    loop {
        let files = live.music.files();
        let (pick, shuffle) = {
            let mut i = live.music.inner.lock().unwrap();
            (i.pick.take(), i.saved.shuffle)
        };
        if pick.is_some() {
            first = false; // The user's pick plays from its start
        }
        let Some(f) = pick.or_else(|| next_song(&files, last.as_deref(), &mut played, shuffle))
        else {
            break;
        };
        played.push(f.clone());
        let path = f.to_string_lossy().into_owned();
        let length = duration(&live, &path).await;
        let start = if std::mem::take(&mut first) {
            random_start(length)
        } else {
            0
        };
        let (tx, rx) = oneshot::channel();
        {
            // the generation is checked under the same lock that stores the stop handle, so no player
            // starts after a stop
            let mut i = live.music.inner.lock().unwrap();
            if i.gen != gen {
                return;
            }
            i.stop = Some(tx);
            i.now = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            i.song_started_ms = now_ms.saturating_sub(start * 1000);
            i.song_length_s = length;
        }
        // the first track starts mid-song: a 2 s fade-in instead of a hard cut into the middle of a phrase
        let filter = if start > 0 {
            "loudnorm=I=-16,afade=t=in:d=2"
        } else {
            "loudnorm=I=-16"
        };
        let began = Instant::now();
        live.runner
            .pipe(
                &[
                    "ffmpeg",
                    "-loglevel",
                    "quiet",
                    "-ss",
                    &start.to_string(),
                    "-i",
                    &path,
                    "-af",
                    filter,
                    "-ac",
                    "2",
                    "-ar",
                    "48000",
                    "-f",
                    "wav",
                    "-",
                ],
                // own role, nothing restored: WirePlumber kept 25 % (-36 dB) for the "Music" role, so the
                // copy on the user's speaker was nearly silent; the stream level is the OBS input's volume
                &[
                    "pw-play",
                    "--media-role",
                    "Production",
                    "-P",
                    "{ state.restore-props = false }",
                    "--volume",
                    "1.0",
                    "--target",
                    SINK,
                    "-",
                ],
                rx,
            )
            .await;
        last = Some(f);
        if live.music.inner.lock().unwrap().gen != gen {
            return;
        }
        if began.elapsed() < Duration::from_secs(1) {
            // a player that dies at once (pw-play missing) must not spin
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    let mut i = live.music.inner.lock().unwrap();
    if i.gen == gen {
        i.running = false; // the round starts it again when files come back
        i.now.clear();
    }
}

/// The song after `last`: the next by name, or shuffled so every song plays once before any plays again (and a
/// new round never opens with the song that just ended).
fn next_song(
    files: &[PathBuf],
    last: Option<&Path>,
    played: &mut Vec<PathBuf>,
    shuffle: bool,
) -> Option<PathBuf> {
    if !shuffle {
        return files
            .iter()
            .find(|f| last.is_some_and(|l| f.as_path() > l))
            .or(files.first())
            .cloned();
    }
    if files.iter().all(|f| played.contains(f)) {
        played.clear();
    }
    let left: Vec<&PathBuf> = files
        .iter()
        .filter(|f| !played.contains(f) && Some(f.as_path()) != last)
        .collect();
    left.choose(&mut rand::rng())
        .map(|f| (*f).clone())
        .or_else(|| files.first().cloned())
}

/// The file's length in seconds, 0 when ffprobe cannot tell.
async fn duration(live: &LiveState, path: &str) -> f64 {
    let out = live
        .runner
        .run(&[
            "ffprobe",
            "-v",
            "quiet",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            path,
        ])
        .await;
    out.stdout.trim().parse::<f64>().unwrap_or(0.0)
}

fn random_start(length: f64) -> u64 {
    if length > 600.0 {
        rand::rng().random_range(0..(length - 600.0) as u64)
    } else {
        0
    }
}

pub async fn patch(live: &Arc<LiveState>, p: Patch) -> Result<MusicView, ApiError> {
    if p.stream_db.is_some_and(|d| !d.is_finite()) {
        return Err(ApiError::bad("The volume must be a number."));
    }
    let m = &live.music;
    let _one = m.op.lock().await;
    let was = m.inner.lock().unwrap().saved.clone();
    let mut now = was.clone();
    if let Some(d) = p.stream_db {
        now.stream_db = d.clamp(-30.0, 0.0);
    }
    if let Some(pc) = p.pc {
        now.pc = pc;
    }
    if let Some(on) = p.on {
        now.on = on;
    }
    if let Some(shuffle) = p.shuffle {
        now.shuffle = shuffle;
    }
    m.inner.lock().unwrap().saved = now.clone();
    m.save(&now);
    let done = async {
        if now.pc != was.pc {
            apply_pc(live, now.pc).await?;
        }
        let running = m.inner.lock().unwrap().running;
        if now.on && !running {
            start(live).await?;
        } else if !now.on && was.on {
            stop(live).await;
        } else if now.on && now.stream_db != was.stream_db {
            sync_obs(live, true).await?;
        }
        Ok::<(), ApiError>(())
    };
    if let Err(e) = done.await {
        // what could not be done is not kept
        m.inner.lock().unwrap().saved = was.clone();
        m.save(&was);
        if !was.on {
            stop(live).await;
        }
        return Err(e);
    }
    Ok(m.view())
}

/// Plays `song` now on the stream music, then the rest of its folder shuffled; on and volume stay the user's.
pub async fn play_song(live: &Arc<LiveState>, song: PathBuf) -> Result<MusicView, ApiError> {
    let m = &live.music;
    let _one = m.op.lock().await;
    stop(live).await;
    {
        let mut i = m.inner.lock().unwrap();
        i.playlist = song.parent().map(Path::to_path_buf);
        i.pick = Some(song);
        i.saved.on = true;
        m.save(&i.saved);
    }
    if let Err(e) = start(live).await {
        let off = {
            let mut i = m.inner.lock().unwrap();
            i.saved.on = false;
            i.saved.clone()
        };
        m.save(&off);
        stop(live).await;
        return Err(e);
    }
    Ok(m.view())
}

/// Skips to the next file; the loop goes on in the same generation.
pub fn next(live: &LiveState) -> Result<(), ApiError> {
    let mut i = live.music.inner.lock().unwrap();
    match (i.running, i.stop.take()) {
        (true, Some(tx)) => {
            let _ = tx.send(());
            Ok(())
        }
        _ => Err(ApiError::bad("The music is off.")),
    }
}

/// Every 5 s while Art Lab owns the loops: music that should play but does not is started (also after a server
/// restart), and the OBS input is made when OBS came up later.
pub async fn round(live: &Arc<LiveState>) {
    let _one = live.music.op.lock().await;
    let (on, running) = {
        let i = live.music.inner.lock().unwrap();
        (i.saved.on, i.running)
    };
    if !on {
        return;
    }
    if !running {
        if let Err(e) = start(live).await {
            tracing::debug!("live: music: {}", e.message());
        }
    } else if let Err(e) = sync_obs(live, false).await {
        tracing::debug!("live: music: {}", e.message());
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn in_order_songs_follow_by_name_and_shuffle_plays_each_once_a_round() {
        let files: Vec<PathBuf> = ["a.mp3", "b.mp3", "c.mp3"].map(PathBuf::from).into();
        let mut played = Vec::new();
        let next = |last: Option<&str>, played: &mut Vec<PathBuf>, shuffle| {
            super::next_song(&files, last.map(Path::new), played, shuffle)
        };
        assert_eq!(next(None, &mut played, false), Some("a.mp3".into()));
        assert_eq!(
            next(Some("b.mp3"), &mut played, false),
            Some("c.mp3".into())
        );
        assert_eq!(
            next(Some("c.mp3"), &mut played, false),
            Some("a.mp3".into())
        );
        let mut last: Option<PathBuf> = None;
        let mut round = Vec::new();
        for _ in 0..3 {
            let f = super::next_song(&files, last.as_deref(), &mut played, true).unwrap();
            played.push(f.clone());
            round.push(f.clone());
            last = Some(f);
        }
        round.sort();
        assert_eq!(round, files);
        assert_ne!(
            super::next_song(&files, last.as_deref(), &mut played, true),
            last
        );
        assert_eq!(super::next_song(&[], None, &mut played, true), None);
    }

    #[test]
    fn a_leftover_decoder_is_found_by_its_folder_and_parent_taken_literally() {
        let dir = std::path::Path::new("/home/user/Music/Live Library/Best (2026)");
        assert_eq!(
            super::leftover_pattern(dir),
            r"^ffmpeg -loglevel quiet .*/Live Library/Best \(2026\)/"
        );
    }
}
