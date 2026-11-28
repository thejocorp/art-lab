<p align="center"><img src="crates/artlab-server/web/icon.svg" width="128" height="128" alt="Art Lab flask"></p>

# Art Lab

A self-hosted studio for AI pictures, voice, 3D and live streaming, run from one web page on your own PC.

```sh
cargo build --release -p artlab-server
```

Art Lab is one Rust server with a web page. It drives the engines you already run at home (ComfyUI for
pictures, a llama.cpp style chat server, a voice server) and shares one graphics card between them, your
games and your other tools, so nothing fights over GPU memory.

## What it does

| Area | What works today |
|---|---|
| Images | Make a picture from a prompt through ComfyUI workflows, reference pictures per character, a gallery with model, prompt and seed, background removal, a built-in image editor |
| Characters and 3D | Characters with their pictures and steps, 3D models you can turn and pose on a stage, a parts shelf for STL, GLB and STEP files, free asset search |
| Voice | Speech, voice conversion and sound effects through a voice server worker, with a consent rule: only the owner's own voice |
| Live | OBS control over its websocket: scenes, layout of windows and games on the canvas, chat, music, voice effects, calls, stream title and tags |
| Social | One place for Twitch, YouTube, X and Discord, a post planner, and a reel builder that cuts a moment of a recording into an upright reel with captions |
| Jobs | A job queue for everything that needs the card, with progress, cancel, retries and outside workers |
| Home studio | Interactive 3D crystal shelf with smooth particle emblem, size/colour customisation, shelf colour picker and 9-moth 60-30-10 light mode |

Some rooms (Fashion, the game plan) are empty shells for now.

## Run it

Needs Linux, Rust 1.89 or newer, and systemd (the server starts some tools as capped transient units).

```sh
cp deploy/artlab.toml.example artlab.toml        # set data_dir and the engine addresses
./target/release/artlab-server --config artlab.toml init-password --password-file PASSWORD.txt
./target/release/artlab-server --config artlab.toml
```

Open http://127.0.0.1:8642 and log in with the password from `PASSWORD.txt`. The password is never printed.
Every engine is optional: the page shows what is up and waits for the rest. The Live room stays off until
`[live] enabled = true` in `artlab.toml`.
Speech is in English; add any other language under `[live.languages]`, and your own stream presets under
`[live.setups.<name>]`.

API keys are pasted in the page or kept in key files. They are stored with mode 0600 and are never sent back
to the page or written to a log.

**[docs/SETUP.md](docs/SETUP.md) walks through every part step by step**: ComfyUI, voice, a local chat model,
sharing the card with games, OBS and the names Art Lab expects, your own stream setups, the services,
languages and the Reel Builder. For an install as its own user with a root helper see
[deploy/README.md](deploy/README.md).

## How it is built

| Path | What it is |
|---|---|
| `crates/artlab-server` | The HTTP server, the API, the Live room and the web page (`web/`, embedded in the binary) |
| `crates/artlab-core` | Jobs, kinds, engines and the GPU lease, with no I/O |
| `crates/artlab-db` | SQLite storage and migrations |
| `crates/artlab-card` | The card keeper: one owner for the GPU, as a library and a small binary ([docs/CARD-KEEPER.md](docs/CARD-KEEPER.md)) |
| `crates/adapter-*` | Clients for ComfyUI, llama.cpp and the voice server |
| `workers/voicelab` | A standard library Python worker for voice jobs ([its README](workers/voicelab/README.md)) |
| `examples/python-worker` | The smallest outside worker ([docs/WORKER-CONTRACT.md](docs/WORKER-CONTRACT.md)) |
| `workflows` | The ComfyUI graphs the picture kinds use |
| `desktop` | An optional Qt window with a tray icon |
| `deploy` | Example config, job kinds, the engine helper and the start scripts |

## Tests

```sh
cargo test --workspace
python3 -m unittest workers/voicelab/test_worker.py
```

The tests use fake engines, a fake OBS and fake service APIs. Nothing talks to the network or needs a GPU.
`scripts/cargo-capped` runs cargo with a 4 GB memory cap, for a PC that games or streams while it builds.

## Licence

The code is under MIT or Apache 2.0, at your choice ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).
The fonts in `crates/artlab-server/web/fonts` are under the SIL Open Font License, three.js in
`crates/artlab-server/web/vendor/three` under MIT. The flask models in `crates/artlab-server/web/vessels` were
made with Meshy and are shared under the same licence as the code. Each model a workflow loads has its own licence; the job
kinds in `deploy/` name it.
The nine moth illustrations in `crates/artlab-server/web/moths/` and their palettes come from Moth Council and are under the Apache-2.0 licence.
