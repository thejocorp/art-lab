# Voice Lab worker

A Python worker (one file, standard library only, Python 3.11+) that takes voice jobs from Art Lab
through the worker contract (`docs/WORKER-CONTRACT.md`) and runs them on Voice Lab (a voice server with Chatterbox, Seed-VC and MMAudio,
port 8190). It registers with class `voice`, capacity 1.

| Job kind | Voice Lab call | Result |
|---|---|---|
| `speech` | `POST /tts` JSON `{text, lang, polish, exaggeration, cfg_weight, temperature}` | wav |
| `voice_convert` | `POST /vc?mode=speech\|singing&lang=&steps=&pitch=`, body = the input audio (`params.refs`, first asset) | wav |
| `sound_effect` | `POST /sfx` JSON `{prompt, seconds, steps, cfg, seed, negative}` (`seconds` 0.5 to 15, default 8) | wav |

`POST /sing` and `POST /similarity` are not served yet.

The kinds are in `deploy/jobkinds.voice.toml.example` (the six built-in kinds plus these three, with the
licence line of each model). Copy it to `jobkinds.toml` next to `artlab.toml` and restart the server.
The three voice kinds say `needs_card = true` and `engine = "voicelab"`: the card gate starts Voice Lab
for them (and stops ComfyUI first), see "The card" below.

## What it does

- Takes a job, checks the voice rule, checks `GET /health`, makes the call, hands back the audio file
  (media type from the bytes, short name like `speech-7a1c0f2e.wav`; engine `voicelab`, model
  Chatterbox / Chatterbox + Seed-VC / Seed-VC / MMAudio).
- While the call runs it sends Art Lab a progress line every `VOICE_PROGRESS_SECS` (5 s, never more than
  `heartbeat_secs`), with Voice Lab's `/progress` stage in plain words: "Voice Lab: making the voice (42 s)".
- **Only the owner's own voice.** If `voice` (or `target_voice`) names anyone else, the job fails with
  "Only the owner's own voice is allowed until consent rows exist." and Voice Lab is not called. Allowed:
  empty, `owner`, `own`, `me`, `my voice`.
- **Voice Lab down** (connection refused, `/health` fails, the connection drops): the job fails
  *retryable* with "Voice Lab is not running. Start it and the job tries again." The server puts
  it back in line, and the worker waits `VOICELAB_DOWN_WAIT` seconds (20) before it takes a job again. The
  server gives a job `worker_max_attempts` (3) tries, so Voice Lab has about a minute to come back.
- **Voice Lab 4xx/5xx**: the job fails, not retryable, with "Voice Lab said no (422): ..." and Voice Lab's
  message cut to 300 characters.
- **Cancel.** When the page cancels a running job, Art Lab answers 409 to the next progress line. The worker
  stops waiting and drops the result. **Voice Lab cannot stop a call** (no cancel route): the call runs on
  to its end on the card. So the worker takes no new job until that call is over (it keeps sending
  heartbeats meanwhile), otherwise two calls would fight over the card.
- Tokens are never printed or logged, and are cut out of any error text Voice Lab sends back.

## Environment

| Variable | Meaning |
|---|---|
| `ARTLAB_URL` | Art Lab, default `http://127.0.0.1:8642` |
| `ARTLAB_TOKEN_FILE` or `ARTLAB_TOKEN` | the worker token (file: mode 600, one line) |
| `VOICELAB_URL` | default `http://127.0.0.1:8190` |
| `VOICELAB_TOKEN_FILE` or `VOICELAB_TOKEN` | the `X-Token` of Voice Lab; file default `~/.config/artlab-voice/voicelab.token` |
| `VOICE_PROGRESS_SECS` | longest pause between progress lines, default 5 |
| `VOICELAB_DOWN_WAIT` | seconds to wait after "Voice Lab is not running", default 20 |

A `*_FILE` variable wins over the plain variable. Copy the Voice Lab token once into a mode 600 file (do not paste it into a shell history or a chat).

## Make the worker token

On the machine that runs Art Lab (the token is shown once, only its hash is stored):

```sh
./artlab-server --config artlab.toml add-worker --id voice-1 --name "Voice Lab worker"
```

or with a page session, `POST /api/workers {"id": "voice-1", "name": "Voice Lab worker"}`. Put the
`alw_...` token into `~/.config/artlab-voice/artlab.token` and `chmod 600` it.

## Run it (capped user unit)

```sh
cd art-lab   # the checkout with workers/voicelab/
systemd-run --user --unit=artlab-voice -p MemoryMax=300M --working-directory="$PWD" \
  -E ARTLAB_URL=http://127.0.0.1:8642 \
  -E ARTLAB_TOKEN_FILE=$HOME/.config/artlab-voice/artlab.token \
  python3 workers/voicelab/worker.py
```

When the Voice Lab key lives in a container that is not always up, use a command instead of a key file, for example
`-E 'VOICELAB_TOKEN_CMD=sudo -n pct exec 100 -- cat /opt/voicelab/token'`: the worker asks once,
when a call needs it, after the card gate has started Voice Lab.

(Or put the variables in `~/.config/artlab-voice/env` and use `-p EnvironmentFile=...` instead of `-E`.) Logs: `journalctl --user -u artlab-voice`.
Stop: `systemctl --user stop artlab-voice`. The worker itself needs about 50 MB; the 300 MB cap leaves
room for a few minutes of audio in memory.

The card: `needs_card` can be `true` now. With `engine = "voicelab"` on the kind the gate pauses Heretic
(after your OK, as for pictures), stops ComfyUI when it runs, starts Voice Lab (`artlab-engine voicelab-start`,
then it waits for `GET /health`) and only then hands the job to this worker; a picture job in line waits
until the voice jobs are done, then Voice Lab is stopped and ComfyUI started. Needed first: an
`artlab-engine` with the voicelab verbs and `voicelab_url` in `artlab.toml` (default
`http://127.0.0.1:8190`), see `deploy/README.md`, "Engine per job kind". You can still start Voice Lab by
hand; the gate then finds it up and starts nothing. Because the gate starts Voice
Lab, "Voice Lab is not running" now shows up only when it dies after the job was handed out.

## Tests

```sh
python3 -m unittest workers/voicelab/test_worker.py -v     # from the repo root
```

About 10 to 20 seconds. It builds `artlab-server` with `scripts/cargo-capped build -p artlab-server`
(nothing to do when it is up to date; the first build takes minutes; set `ARTLAB_SERVER_BIN` to use a
binary you have), starts it on a free port with a temp data folder and the kinds file from the example
(card gate on, engine `voicelab`; a fake helper script and a fake Voice Lab answer it, see the test's
docstring), starts a fake Voice Lab in a thread (checks `X-Token`, answers small wav files, comes up when
the fake helper is asked for `voicelab-start`) and runs `worker.py` as a subprocess. It covers: the gate
starts Voice Lab through the helper and touches nothing else; the three kinds end
with audio assets of the right media type; Voice Lab down, retryable, then done when it is back; Voice Lab
422/500 with its message cut and the token hidden; cancel during a call; another voice refused; no token in
the worker log, the server log or any job. Nothing here talks to the real Voice Lab.
