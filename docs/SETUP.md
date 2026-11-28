# Setup guide

This guide takes you from a fresh clone to a working Art Lab, one part at a time. Every part is optional except
the first: Art Lab shows what is up and waits for the rest, so you can stop after any step and come back later.

| Step | You get | Time |
|---|---|---|
| [1. Build and first start](#1-build-and-first-start) | The web page, the gallery, the job queue | 10 min |
| [2. Pictures (ComfyUI)](#2-pictures-comfyui) | Make pictures, background removal | 30 min plus model downloads |
| [3. The engine helper](#3-the-engine-helper) | Art Lab starts and stops the engines for you | 10 min |
| [4. Voice](#4-voice) | Speech, voice conversion, sound effects | 20 min |
| [5. A local chat model](#5-a-local-chat-model) | Prompt help from a model on your own card | 15 min |
| [6. Sharing the card](#6-sharing-the-card-with-games) | Jobs wait while you game | 5 min |
| [7. The Live room](#7-the-live-room-obs) | OBS control, layout, music, banners | 20 min |
| [8. Stream setups](#8-stream-setups) | One click sets title, category and tags | 5 min per setup |
| [9. Services](#9-services-twitch-youtube-discord-x-speech) | Twitch, YouTube, Discord, X, cloud speech | 5 to 10 min each |
| [10. Languages](#10-speech-languages) | Speech in more languages than English | 1 min |
| [11. Reel Builder](#11-reel-builder) | Upright reels with captions from a recording | 10 min |
| [12. Extras](#12-extras) | Image editor, parts shelf, desktop window | 5 min each |

All settings live in one TOML file, `artlab.toml`. Start from
[`deploy/artlab.toml.example`](../deploy/artlab.toml.example): every setting there has a comment. A setting
you leave out keeps its default, and `~` in a path means your home folder.

## 1. Build and first start

You need Linux with systemd, Rust 1.89 or newer (`rustup update stable`), `ffmpeg` and `python3`.

```sh
git clone https://github.com/thejocorp/art-lab.git && cd art-lab
cargo build --release -p artlab-server
cp deploy/artlab.toml.example artlab.toml
./target/release/artlab-server --config artlab.toml init-password --password-file PASSWORD.txt
```

`init-password` makes a new random password, writes it to `PASSWORD.txt` (mode 0600, never printed) and saves
only its hash in `artlab.toml`. It also writes every setting with its current value into `artlab.toml`, so do
it first and edit after; the comments stay in `deploy/artlab.toml.example`. Run it again any time for a new
password. Now open `artlab.toml` and set at least:

- `data_dir`: where the database and the pictures go, for example `"/home/you/artlab-data"`.
- `listen`: `"127.0.0.1:8642"` keeps the page on this PC. `"0.0.0.0:8642"` opens it to your home network.
- `engine_helper = "none"` for now (step 3 sets it up).

```sh
./target/release/artlab-server --config artlab.toml
```

Open http://127.0.0.1:8642 and log in with the password from `PASSWORD.txt`. You can delete the file once the
password is in your password manager.

For an install that runs as its own user with a root helper, see [deploy/README.md](../deploy/README.md).

## 2. Pictures (ComfyUI)

Art Lab sends ComfyUI the graphs in [`workflows/`](../workflows) and fills in your prompt, size and seed.

1. Install [ComfyUI](https://github.com/comfyanonymous/ComfyUI) and start it once by hand
   (`python main.py --listen 127.0.0.1 --port 8188`).
2. Put the models each workflow loads into ComfyUI's `models` folders. [`workflows/README.md`](../workflows/README.md)
   lists which file each graph expects, and the job kinds in `deploy/` name each model's licence.
3. In `artlab.toml` set `comfy_url = "http://127.0.0.1:8188"`.

`./target/release/artlab-server --config artlab.toml print-kinds` shows the job kinds and the engine each one
uses. To add your own kind, copy `deploy/jobkinds.toml.example` to `jobkinds.toml` next to `artlab.toml` and
add a block; Art Lab refuses to start with a plain message when a block is wrong.

Background removal uses rembg on the CPU:

```sh
sudo python3 -m venv /opt/artlab/rembg-venv
sudo /opt/artlab/rembg-venv/bin/pip install "rembg[cpu,cli]"
```

## 3. The engine helper

So that ComfyUI and the voice server only hold the graphics card while there is work, Art Lab starts and stops
them through one small root script, [`deploy/artlab-engine`](../deploy/artlab-engine). The server may run
exactly that script with one fixed word, nothing else.

```sh
sudo install -o root -m 0755 deploy/artlab-engine /usr/local/sbin/artlab-engine
sudo install -o root -m 0440 deploy/artlab.sudoers /etc/sudoers.d/artlab
sudo visudo -cf /etc/sudoers.d/artlab
```

Edit the user name in `/etc/sudoers.d/artlab` to the user that runs Art Lab. Then in `artlab.toml`:

```toml
engine_helper = "sudo -n /usr/local/sbin/artlab-engine"
comfy_url = ""          # empty: the helper says where ComfyUI listens
```

The helper expects:

| Engine | Start script it runs | Log |
|---|---|---|
| ComfyUI | `/opt/artlab/start-comfyui.sh` (your own: `cd` to ComfyUI and run `python main.py --port 8188`) | `/opt/artlab/logs/comfyui.log` |
| Voice server | `/opt/voicelab/venv/bin/python /opt/voicelab/serve.py` | `/opt/voicelab/serve.log` |
| rembg | `/opt/artlab/rembg-venv/bin/rembg` | none |

All of them must be owned by root. The helper runs them as transient systemd units, so a stop really frees the
card. If your engines live in a Proxmox container, put its id in the `CT=` line at the top of the helper
(`CT="100"`) and it runs every command inside that container instead.

Try it by hand: `sudo /usr/local/sbin/artlab-engine comfy-status` prints `running` or `stopped`.

## 4. Voice

The voice kinds (`speech`, `voice_convert`, `sound_effect`) run on a voice server at `voicelab_url`
(default `http://127.0.0.1:8190`). Any server that answers the routes in
[`workers/voicelab/README.md`](../workers/voicelab/README.md) works.

1. Use the job kinds with voice: `cp deploy/jobkinds.voice.toml.example jobkinds.toml`.
2. Make a worker token (only its hash is stored):
   `./target/release/artlab-server --config artlab.toml add-worker --id voice-1 --name "Voice"`.
3. Start the worker as described in its README. It needs only the Python standard library.

The consent rule is built in: voice conversion only takes the owner's own voice.

## 5. A local chat model

The prompt helper talks to any OpenAI compatible chat server at `heretic_url` (for example llama.cpp's
`llama-server --port 8080`). The name `heretic` is only the setting's name.

If that model shares the graphics card with ComfyUI, give the helper two scripts that unload and reload it:
`/usr/local/sbin/stop-ai` (unload and hold) and `/usr/local/sbin/run-heretic` (lift the hold). Art Lab calls
them before and after a card job. Without them, leave the chat model on another card or a smaller one.

## 6. Sharing the card with games

The card keeper makes one program at a time own the graphics card. Jobs wait while a game runs and start again
when it ends. It is on by default (`card_keeper = true`).

Start a game through the keeper so Art Lab knows it runs:

```sh
cargo build --release -p artlab-card
./target/release/artlab-card game-start --pid $$ && exec my-game
```

[docs/CARD-KEEPER.md](CARD-KEEPER.md) has the full story: the policy while you game, the hold file, and a
Python client for your own tools.

## 7. The Live room (OBS)

The Live room drives OBS over its websocket. Switch it on in `artlab.toml`:

```toml
[live]
enabled = true
obs_launcher = "obs"    # or "flatpak run com.obsproject.Studio"
```

In OBS, open Tools, WebSocket Server Settings, tick "Enable WebSocket server" and keep port 4455. Art Lab reads
the password from OBS's own `config.json` (`obs_password_file`), so you never paste it.

Art Lab finds your sources by name. Make these in OBS, with exactly these names; any you skip only switches off
the button that uses it:

| OBS name | Kind | Used for |
|---|---|---|
| `Stream` | scene | The scene you stream. Everything below sits in it. |
| `Game Screen` | screen capture | The game picture the layout fits to its frame. |
| `Game Capture` | game capture | The same, when you capture the game instead of the screen. |
| `Second Screen` | screen capture | Your other screen, when you switch the streamed screen. |
| `Break music` | audio output capture of `stream_break` | The stream music. Art Lab makes the `stream_break` sink itself. |
| `OV AI Workshop` | text or image source | The "AI" banner. |
| `OV Be right back` | text or image source | The break banner. |
| `Break black` | color source, black | Covers the game during a break. |
| `Show window` | scene, with a window capture `Shown window` | Shows one window you pick. |
| `AI Screen (VM)`, `AI Screen 2 (VM)`, `AI Screen 3 (VM)` | any source | Pieces you can add to the layout, for example screens of other machines. |

Art Lab only shows, hides, moves and crops these. It never makes or deletes a source, and it does nothing to
OBS until you press a button, so it is safe while you are live.

**Screens.** OBS numbers screens by order, and that order changes when a game switches the main screen. Pin each
capture to its connector so it always shows the right one. `xrandr --listmonitors` shows your connector names.

```toml
[live.screen_of]
"Game Screen" = "DP-1"
"Second Screen" = "HDMI-1"

[live.screen_names]     # the short names the page shows
DP-1 = "Main"
HDMI-1 = "Side"
```

**Sound.** `speaker` is the PipeWire sink where call sound goes when it stays off the stream, and `raw_mic` is
the mic input for the noise test. `pactl list short sinks` and `pactl list short sources` show the names.

**Music and the library.** `music_dir` is a folder of songs the break music shuffles. The Songs shelf shows it,
plus any folders beside it that you name in `song_dirs`, for example `song_dirs = ["Favorites"]`. `library_dir` holds
`Voice`, `Music` and `SFX` folders that you fill by hand; new files show on the page within seconds.

**Who runs the background loops.** Art Lab runs its Live loops (chat, music, status) itself. If another program
of yours runs them instead, write that program's name into `~/.config/artlab/live/owner` and Art Lab leaves them
alone. Delete the file, or write `art_lab`, to give them back.

## 8. Stream setups

A stream setup is a preset for the Twitch card: one click sets the stream title, the category and the tags.
Art Lab ships one, Just Chatting. Add your own in the page (Live room, Setup, "+ Add setup"), or in
`artlab.toml`, one table per setup. The key after `setups.` is any short word you like.

```toml
[live.setups.chatting]
name = "💬 Just Chatting"
game_id = "509658"
game_name = "Just Chatting"
title = "💬 | Just Chatting | Live"
tags = "English, JustChatting"

[live.setups.art]
name = "🎨 Art"
game_id = "509660"
game_name = "Art"
title = "🎨 | Drawing | Live"
tags = "English, Art, Drawing"
```

The list in the file replaces the built-in one, so keep `chatting` if you still want it. Twitch's limits: a title
up to 140 characters, at most 10 tags, each tag only letters and digits, up to 25 characters.

To find a category id, connect Twitch (step 9) and ask Twitch with the token Art Lab saved:

```sh
T=~/.config/artlab/live/twitch.json
curl -s -H "Client-ID: $(jq -r .client_id $T)" -H "Authorization: Bearer $(jq -r .token $T)" \
  "https://api.twitch.tv/helix/games?name=Chess" | jq '.data[] | {id, name}'
```

## 9. Services (Twitch, YouTube, Discord, X, speech)

Keys are pasted in the page, or for the two speech services kept in a file you make. Either way they sit in
files with mode 0600 under `~/.config/artlab`, are never sent back to the page or written to a log, and nothing
in this repository holds one.

| Service | What you do | Where it goes |
|---|---|---|
| Twitch | Make a token with the rights `channel:manage:broadcast` and `chat:edit` (your own app on dev.twitch.tv/console, or a token generator site), paste it in Live room, Setup, Twitch, Connect. | `twitch_token_file` |
| YouTube | console.cloud.google.com: new project, turn on "YouTube Data API v3", Google Auth Platform (External), add yourself as a test user, Clients, Create client, type Desktop app. Paste its id and secret on the Social page. | under `state_dir` |
| Stream key | Live room, Setup, stream key. Art Lab hands it to OBS. | OBS's own settings |
| Discord | In your server: channel settings, Integrations, Webhooks, New Webhook, Copy URL. Paste it on the Social page. | under `state_dir` |
| X | An app with Read and Write on the X developer console, then its four keys on the Social page. X bills each post. | under `state_dir` |
| Cloud speech (MiniMax) | Your API key in the file `minimax_key_file` (one line). | `~/.config/artlab/keys/minimax` |
| Your cloned voice (ElevenLabs) | Your API key in the file `eleven_key_file`. Each line costs ElevenLabs credits. | `~/.config/artlab/keys/elevenlabs` |

For the key files: `install -m 600 /dev/null ~/.config/artlab/keys/minimax`, then paste the key into it with an
editor, so it never shows in your shell history.

## 10. Speech languages

Speech is in English. Add one line per language, a language code and the name the page shows. The list replaces
the built-in one, so keep the `en` line.

```toml
[live.languages]
en = "English"
fr = "French"
ja = "Japanese"
```

The voice server must speak the language too; the codes are passed to it as they are.

## 11. Reel Builder

The Reel Builder cuts a moment of a recording into an upright 1080x1920 reel with word by word captions.
It needs `ffmpeg` with libass and its own Python:

```sh
python3 -m venv ~/.local/share/artlab/reel-venv
~/.local/share/artlab/reel-venv/bin/pip install faster-whisper fonttools
```

The speech model (`large-v3-turbo`) downloads by itself on the first reel. The captions use the
fonts Geist and Bebas Neue (both SIL Open Font License, free from Google Fonts). Install them for your user,
for example into `~/.local/share/fonts`, then run `fc-cache`. Without them the captions fall back to your
system font.

| Setting | Default | What it is |
|---|---|---|
| `recordings_dir` | `~/Videos` | Every video under it shows in the Reel Builder |
| `reels_dir` | `~/Videos/Reels` | Where finished reels go |
| `reel_python` | `~/.local/share/artlab/reel-venv/bin/python` | The Python from above |

## 12. Extras

- **Image editor.** Download [miniPaint](https://github.com/viliusle/miniPaint) (MIT) into `paint_dir`
  (default `~/.local/share/artlab/miniPaint`, the folder with its `index.html`).
- **Parts shelf.** STL, GLB and STEP files under `cad_dir` (default `~/CAD`) show in the 3D area, read only.
- **Character import.** List the folders the import may read in `import_roots`.
- **Desktop window.** `desktop/install.sh` adds a Qt window with a tray icon and a menu entry.
- **Outside workers.** Any program can take jobs over HTTP; see [docs/WORKER-CONTRACT.md](WORKER-CONTRACT.md)
  and the smallest example in `examples/python-worker`.

## When something does not work

- The page says an engine is down: run the helper verb by hand (`sudo /usr/local/sbin/artlab-engine comfy-status`)
  and read its log from the table in step 3.
- Art Lab will not start: it prints the line of `artlab.toml` or `jobkinds.toml` it cannot use.
- A Live button does nothing: check the OBS source has exactly the name in step 7.
- Updating: back up `data_dir/artlab.db`, build, replace the binary. Database changes run at the first start.
