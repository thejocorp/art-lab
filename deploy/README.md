# Deploy

An example install for one Linux PC: the server runs as its own user `artlab` from `/home/artlab/artlab/`,
and a small root helper starts and stops the engines. Change the user and the paths at the top of each file
for your setup. Nothing here starts at boot.

| File | Goes to | Mode |
|---|---|---|
| `artlab.toml.example` | `/home/artlab/artlab/artlab.toml` | 0600 artlab |
| `run-artlab` | `/usr/local/sbin/run-artlab` | 0755 root |
| `artlab-engine` | `/usr/local/sbin/artlab-engine` | 0755 root |
| `artlab.sudoers` | `/etc/sudoers.d/artlab` | 0440 root (check with `visudo -cf /etc/sudoers.d/artlab`) |
| `artlab-open`, `art-lab.desktop`, `art-lab-icon.svg` | `/usr/local/bin/`, `~/.local/share/applications/` | optional desktop start |
| `jobkinds.toml.example` | `/home/artlab/artlab/jobkinds.toml` | optional, the six built-in kinds as a file |
| `jobkinds.voice.toml.example` | `/home/artlab/artlab/jobkinds.toml` | optional, the built-in kinds plus the three voice kinds |

## First start

```sh
cargo build --release -p artlab-server
sudo install -o artlab -m 0755 target/release/artlab-server /home/artlab/artlab/
cd /home/artlab/artlab
sudo -u artlab ./artlab-server --config artlab.toml init-password --password-file PASSWORD.txt
sudo /usr/local/sbin/run-artlab          # stop: sudo systemctl stop artlab
```

`run-artlab` starts the server as a transient systemd unit with a 512 MB cap and logs to
`/var/log/artlab/artlab.log`. The log and the start script are owned by root, so the server user cannot
point them somewhere else.

## The engine helper

The server never runs engines itself. It calls `sudo -n /usr/local/sbin/artlab-engine <verb>` with exactly one
of these verbs and nothing else:

`heretic-status`, `heretic-stop`, `heretic-start`, `comfy-status`, `comfy-start`, `comfy-stop`, `comfy-addr`,
`voicelab-status`, `voicelab-start`, `voicelab-stop`, `rembg`

The example helper runs ComfyUI, the voice server and rembg as transient systemd units on this PC. Put a
Proxmox container id in the `CT=` line at the top and it runs them inside that container instead.
The `heretic-*` verbs pause and resume a local chat model on the same card; they call `/usr/local/sbin/stop-ai`
and `/usr/local/sbin/run-heretic`, which you provide ([docs/SETUP.md](../docs/SETUP.md), step 5). Art Lab talks to that model at `heretic_url` (any
OpenAI compatible server; `GET /gate/status` or `/health` tells it whether the model is loaded).

The helper only runs files owned by root. A helper that ran a script from the server user's home would hand
out root, because that user can replace the script.

`rembg` reads a PNG on stdin and writes the cut-out PNG on stdout, on the CPU
(`pip install "rembg[cpu,cli]"` in `/opt/artlab/rembg-venv`, weights in `/opt/artlab/rembg-models`).

## Engine per job kind

Each card job kind names its engine: the picture kinds use ComfyUI, the voice kinds (`speech`,
`voice_convert`, `sound_effect`) use the voice server (`engine = "voicelab"`). The server stops the other
engine first, so the two never hold the card together. A kinds file that sets `engine` on a kind with
`needs_card = false`, or names an unknown engine, stops the server at start with a plain message.
`./artlab-server --config artlab.toml print-kinds` lists the kinds it will use.

## Workers

A worker takes jobs of its class over HTTP ([docs/WORKER-CONTRACT.md](../docs/WORKER-CONTRACT.md)). Make its
token once (only the hash is stored):

```sh
./artlab-server --config artlab.toml add-worker --id comfy-1 --name "ComfyUI"
```

`builtin_worker = true` keeps ComfyUI and rembg inside the server, so you need no outside worker for
pictures. The voice kinds need `workers/voicelab/worker.py`.

## Updates

Back up `data/artlab.db` before you replace the binary. Migrations run at the first start.
