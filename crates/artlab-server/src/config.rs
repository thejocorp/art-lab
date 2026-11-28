//! Server configuration (TOML file).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Address to listen on.
    pub listen: String,
    /// Folder for the database and the assets.
    pub data_dir: PathBuf,
    /// Argon2 hash of the one password. Empty = login impossible.
    pub password_hash: String,
    /// Fixed ComfyUI base URL; empty = ask the helper (`comfy-addr`).
    pub comfy_url: String,
    /// Heretic (llama-server) base URL.
    pub heretic_url: String,
    /// Voice Lab base URL; it is up when `GET /health` answers 200.
    pub voicelab_url: String,
    /// Command that runs the engine helper; the verb is appended as one argument.
    /// Example: "sudo -n /usr/local/sbin/artlab-engine". "none" = no engines.
    pub engine_helper: String,
    /// Give the card back after the queue was empty this long.
    pub idle_secs: i64,
    /// A lease runs out after this long without renewal.
    pub lease_ttl_secs: i64,
    /// Session cookie lifetime.
    pub session_days: i64,
    /// Folders the character import may read from.
    pub import_roots: Vec<PathBuf>,
    /// The 3D area's Parts shelf: parts (STL, GLB, STEP) under this folder are listed and shown read-only.
    pub cad_dir: String,
    /// The Image Editor: miniPaint (MIT), served as it is from this folder (its index.html, dist and images).
    pub paint_dir: String,
    /// The job kinds file. Unset: `jobkinds.toml` next to the config file when
    /// it exists, else the six built-in kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jobkinds_file: Option<PathBuf>,
    /// A running job whose worker has not reported for this long goes back in line.
    pub worker_lease_secs: i64,
    /// How often a job may be handed out before it fails for good.
    pub worker_max_attempts: i64,
    /// Run the server's own worker (ComfyUI, rembg) inside the server.
    pub builtin_worker: bool,
    /// Ask the card keeper (crates/artlab-card, docs/CARD-KEEPER.md) before
    /// taking the card: card jobs wait while a game or another program has it.
    /// False: the GPU lease alone decides, as before M3.
    pub card_keeper: bool,
    /// The keeper's directory (card.lock, card.json, game.d/). Unset: the
    /// keeper's default, `$XDG_RUNTIME_DIR/artlab-card`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_dir: Option<PathBuf>,
    /// The keeper's settings file (policy while the user games, hold file, grace
    /// times; docs/CARD-KEEPER.md, the policy). Unset: `~/.config/artlab/card.toml`
    /// when it exists, else the keeper defaults (policy `wait`). The
    /// `artlab-card` binary reads the same file, so both decide alike. A file
    /// that cannot be used gives the defaults and a warning in the log.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_config: Option<PathBuf>,
    /// Our keeper lease runs out this long after the last renewal (the
    /// scheduler renews it every round while the card is ours).
    pub card_ttl_secs: i64,
    /// The Live room.
    pub live: LiveConfig,
}

/// `[live]`: the Live room. Paths may start with `~/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveConfig {
    /// Off until the user switches it on.
    pub enabled: bool,
    /// obs-websocket address.
    pub obs_ws: String,
    /// obs-websocket's config.json (key `server_password`), or a file holding just the password.
    pub obs_password_file: String,
    /// The command that starts OBS; Art Lab adds `--minimize-to-tray` when OBS should start hidden.
    pub obs_launcher: String,
    /// Where the Live room keeps its small state files (`owner`, ...).
    pub state_dir: String,
    /// Capture input -> screen connector. OBS renumbers its screens when a game changes the primary
    /// screen, so these inputs are pinned by connector name.
    pub screen_of: std::collections::BTreeMap<String, String>,
    /// Connector -> the short name Screen setup shows.
    pub screen_names: std::collections::BTreeMap<String, String>,
    /// The speech languages, code = name, under `[live.languages]`; add a line for each language you want.
    pub languages: std::collections::BTreeMap<String, String>,
    /// The stream setups of the Twitch card, one `[live.setups.<key>]` table each (docs/SETUP.md).
    pub setups: std::collections::BTreeMap<String, StreamSetup>,
    /// The PipeWire sink of the speaker: where call sound goes when it stays off the stream.
    pub speaker: String,
    /// The stream music: a folder of audio files.
    pub music_dir: String,
    /// More song folders beside `music_dir` that the Songs shelf shows, by folder name.
    pub song_dirs: Vec<String>,
    /// The Live library: Voice/<setup>, Music and SFX, a folder you fill by hand.
    pub library_dir: String,
    /// Twitch token file (mode 600): token, refresh token, client id, user id, login.
    pub twitch_token_file: String,
    /// The speech maker's MiniMax call: OpenAI compatible endpoint and the file holding the key.
    pub minimax_url: String,
    pub minimax_key_file: String,
    /// ElevenLabs API base and key file, for your own cloned voice in Say it.
    pub eleven_url: String,
    pub eleven_key_file: String,
    /// The voice effect state (effect preset, noise filter), JSON; a start script may read it too.
    pub voice_studio_file: String,
    /// The raw mic for the noise test (for an audio interface, the input that carries the mic).
    pub raw_mic: String,
    /// Helix, the token service and the twitchtokengenerator refresh API (a test points them at a fake).
    pub twitch_api: String,
    pub twitch_id: String,
    pub twitch_ttg: String,
    /// Twitch chat, read anonymously while OBS is up ("" = off; tests use that).
    pub twitch_chat: String,
    /// Twitch chat over a TLS WebSocket, for the user's own lines (their token, scope chat:edit).
    pub twitch_irc_ws: String,
    /// The only links a Discord webhook may start with (a test adds its fake server).
    pub discord_hosts: Vec<String>,
    /// Google's sign-in, token and YouTube Data API addresses (a test points them at a fake).
    pub youtube_auth: String,
    pub youtube_token: String,
    pub youtube_api: String,
    pub youtube_upload: String,
    /// The reel builder's finished reels (reels_manifest.json + Reel_NN_<LANG>.mp4).
    pub reels_dir: String,
    /// The Reel Builder's recordings: every video under this folder.
    pub recordings_dir: String,
    /// The Python that builds reels: one with faster-whisper and fonttools (docs/SETUP.md).
    pub reel_python: String,
}

/// One stream setup: the name the page shows, the Twitch category (id and name) and the title and tags it sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamSetup {
    pub name: String,
    pub game_id: String,
    pub game_name: String,
    pub title: String,
    #[serde(default)]
    pub tags: String,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            obs_ws: "127.0.0.1:4455".into(),
            obs_password_file: "~/.config/obs-studio/plugin_config/obs-websocket/config.json"
                .into(),
            obs_launcher: "obs".into(),
            state_dir: "~/.config/artlab/live".into(),
            speaker: "alsa_output.usb-speaker-00.analog-stereo".into(),
            music_dir: "~/Music/Break music".into(),
            song_dirs: Vec::new(),
            library_dir: "~/Music/Live Library".into(),
            minimax_url: "https://api.minimax.io/v1/chat/completions".into(),
            minimax_key_file: "~/.config/artlab/keys/minimax".into(),
            eleven_url: "https://api.elevenlabs.io/v1".into(),
            eleven_key_file: "~/.config/artlab/keys/elevenlabs".into(),
            voice_studio_file: "~/.config/artlab/live/voice.json".into(),
            raw_mic: "alsa_input.usb-mic-00.analog-stereo".into(),
            twitch_token_file: "~/.config/artlab/live/twitch.json".into(),
            twitch_api: "https://api.twitch.tv/helix".into(),
            twitch_id: "https://id.twitch.tv/oauth2".into(),
            twitch_ttg: "https://twitchtokengenerator.com/api/refresh".into(),
            twitch_chat: "irc.chat.twitch.tv:6667".into(),
            twitch_irc_ws: "wss://irc-ws.chat.twitch.tv:443".into(),
            discord_hosts: [
                "discord.com",
                "ptb.discord.com",
                "canary.discord.com",
                "discordapp.com",
            ]
            .map(|h| format!("https://{h}/api/webhooks/"))
            .into(),
            youtube_auth: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            youtube_token: "https://oauth2.googleapis.com/token".into(),
            youtube_api: "https://www.googleapis.com/youtube/v3".into(),
            youtube_upload: "https://www.googleapis.com/upload/youtube/v3".into(),
            reels_dir: "~/Videos/Reels".into(),
            recordings_dir: "~/Videos".into(),
            reel_python: "~/.local/share/artlab/reel-venv/bin/python".into(),
            screen_of: Default::default(),
            screen_names: Default::default(),
            languages: [("en".to_string(), "English".to_string())].into(),
            setups: [(
                "chatting".to_string(),
                StreamSetup {
                    name: "💬 Just Chatting".into(),
                    game_id: "509658".into(),
                    game_name: "Just Chatting".into(),
                    title: "💬 | Just Chatting | Live".into(),
                    tags: "English, JustChatting".into(),
                },
            )]
            .into(),
        }
    }
}

/// `~/x` -> `$HOME/x`.
pub fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p),
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: "0.0.0.0:8642".into(),
            data_dir: PathBuf::from("data"),
            password_hash: String::new(),
            comfy_url: String::new(),
            heretic_url: "http://127.0.0.1:8080".into(),
            voicelab_url: "http://127.0.0.1:8190".into(),
            engine_helper: "sudo -n /usr/local/sbin/artlab-engine".into(),
            idle_secs: 180,
            lease_ttl_secs: 1200,
            session_days: 30,
            import_roots: vec![],
            cad_dir: "~/CAD".into(),
            paint_dir: "~/.local/share/artlab/miniPaint".into(),
            jobkinds_file: None,
            worker_lease_secs: 90,
            worker_max_attempts: 3,
            builtin_worker: true,
            card_keeper: true,
            card_dir: None,
            card_config: None,
            card_ttl_secs: 300,
            live: LiveConfig::default(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read config {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parse config {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text).with_context(|| format!("write config {}", path.display()))
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("artlab.db")
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.data_dir.join("assets")
    }

    /// Progress previews from workers: data/previews/<job id>.<ext>.
    pub fn previews_dir(&self) -> PathBuf {
        self.data_dir.join("previews")
    }

    /// Result files a worker on the same machine drops here instead of uploading.
    pub fn incoming_dir(&self) -> PathBuf {
        self.data_dir.join("incoming")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_files_still_load_and_save() {
        let text = "listen = \"0.0.0.0:8642\"\ndata_dir = \"/x\"\nidle_secs = 60\n";
        let c: Config = toml::from_str(text).unwrap();
        assert_eq!(c.idle_secs, 60);
        assert_eq!(c.worker_lease_secs, 90);
        assert_eq!(c.worker_max_attempts, 3);
        assert!(c.builtin_worker);
        assert_eq!(c.jobkinds_file, None);
        assert!(c.card_keeper);
        assert_eq!(c.card_dir, None);
        assert_eq!(c.card_config, None);
        assert_eq!(c.card_ttl_secs, 300);
        assert_eq!(c.voicelab_url, "http://127.0.0.1:8190");
        let saved = toml::to_string_pretty(&c).unwrap();
        assert!(!saved.contains("jobkinds_file"));
        assert!(!saved.contains("card_dir"));
        assert!(!saved.contains("card_config"));
        let again: Config = toml::from_str(&saved).unwrap();
        assert_eq!(again.data_dir, PathBuf::from("/x"));
    }

    #[test]
    fn card_keeper_settings_load() {
        let text =
            "card_keeper = false\ncard_dir = \"/run/user/1000/artlab-card\"\ncard_config = \"/etc/artlab/card.toml\"\ncard_ttl_secs = 120\n";
        let c: Config = toml::from_str(text).unwrap();
        assert!(!c.card_keeper);
        assert_eq!(
            c.card_dir.as_deref(),
            Some(Path::new("/run/user/1000/artlab-card"))
        );
        assert_eq!(
            c.card_config.as_deref(),
            Some(Path::new("/etc/artlab/card.toml"))
        );
        assert_eq!(c.card_ttl_secs, 120);
        let saved = toml::to_string_pretty(&c).unwrap();
        assert!(saved.contains("card_dir"));
    }

    #[test]
    fn speech_comes_in_english_and_takes_any_added_language() {
        let english: Config = toml::from_str("").unwrap();
        assert_eq!(
            english.live.languages,
            [("en".to_string(), "English".to_string())].into()
        );
        let more: Config =
            toml::from_str("[live.languages]\nen = \"English\"\nes = \"Español\"\n").unwrap();
        assert_eq!(
            more.live.languages.get("es").map(String::as_str),
            Some("Español")
        );
        assert_eq!(more.live.languages.len(), 2);
    }

    #[test]
    fn the_example_config_loads_with_every_optional_line_switched_on() {
        let example = include_str!("../../../deploy/artlab.toml.example");
        let switched_on: String = example
            .lines()
            .map(|line| match line.strip_prefix("# ") {
                Some(rest) if rest.starts_with('[') || rest.contains(" = ") => rest,
                _ => line,
            })
            .map(|line| format!("{line}\n"))
            .collect();
        let c: Config = toml::from_str(&switched_on).unwrap();
        assert!(c.live.enabled);
        assert_eq!(c.live.setups["art"].game_name, "Art");
        assert_eq!(c.live.languages.len(), 2);
        assert_eq!(c.live.screen_names["DP-1"], "Main");
    }
}
