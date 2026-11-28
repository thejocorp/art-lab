# The worker contract (M3)

How a worker takes jobs from Art Lab and hands results back. One HTTP contract for every
Python worker: the ComfyUI adapter, Voice Lab, later reels, Whisper and songs. The server's own
worker (ComfyUI through the Rust adapter, rembg through the helper) uses the same functions
inside the server, so the page sees no difference.

Contract version 1. Base path `/api/v1/workers`. JSON unless said otherwise. Times are unix seconds.

## Words

- **Job kind**: what a job is (`face_closeup`, `text2img`, `remove_bg`, later `song`, `reel`). The
  kinds are data: `jobkinds.toml` (see below). Every job stores its kind as that string.
- **Worker class**: which type of worker may take a kind. Built in: `comfyui` (the five picture
  kinds) and `tools` (`remove_bg`). A worker says at register time which classes it serves.
- **The card gate**: jobs whose kind has `needs_card = true` are only handed out while the server
  holds the graphics card: the card keeper (docs/CARD-KEEPER.md) has granted it to Art Lab and the
  GPU lease is ours (Heretic paused, the kind's engine started). Workers never ask for the card; they
  just do not get a card job until the gate is open **for the engine of that kind** (see `engine`
  below). When a game starts, a running card job is put back in
  line ("Paused for the game, starts again after"); an HTTP worker hears that from its next
  heartbeat or progress answer (409) and stops.

## The job kinds file

The server reads `jobkinds.toml` next to `artlab.toml` at start (or the file named by
`jobkinds_file` in the config). Without a file it uses the six built-in kinds, which are exactly
the kinds Art Lab had before: `face_closeup`, `text2img`, `body_view`, `pose`, `upscale`,
`remove_bg` (same strings, so old job rows keep working). `artlab-server print-kinds` prints the
list in use as TOML; `deploy/jobkinds.toml.example` is a copy of the built-in list to start from.
A file replaces the whole list, so keep the six if you still want them.

```toml
[[kind]]
id = "song"                    # lowercase letters, digits, _ and -
label = "Song"                 # plain words for the page
needs_card = false             # true: waits for the card gate before a worker may take it
# engine = "voicelab"          # only with needs_card = true: "comfyui" (default) or "voicelab"; see below
worker_class = "music"         # which worker type takes it
outputs = ["audio/*"]          # media types the result files may have ("image/*", "audio/wav", "*/*")
max_runtime_secs = 900         # a running job older than this is failed
memory_cap_mb = 4096           # hint for the worker: keep under this much RAM
derived = false                # true: the result is an edit of the first input (provenance "derived")
licence = "Made at home with a local model, private use"   # written for every result
params.lyrics = { type = "string", required = true }
params.style = { type = "string" }
params.voice = { type = "asset" }        # one asset id: the server hands the worker the file
params.refs = { type = "assets" }        # a list of asset ids
```

**The engine of a kind.** A kind with `needs_card = true` also has an `engine`: the engine that must
hold the card while its jobs run, `"comfyui"` (the default, so old files and the six built-in kinds
are unchanged) or `"voicelab"` (the three voice kinds in `deploy/jobkinds.voice.toml.example`).
`engine` with `needs_card = false` is refused when the server starts ("engine is set but needs_card is
false"); so is any other engine name. ComfyUI (about 14 GB) and Voice Lab (about 8 GB) never hold the
card together, so the card is open for one engine at a time:

- A worker is handed a card job only while the card is open for that kind's engine. Voice jobs go to a
  `voice` worker only when Voice Lab is up; picture jobs to the built-in worker only when ComfyUI is.
- A card job whose engine is not the open one waits until no card job of the open engine runs, then
  the server stops that engine and starts the other (Heretic is not touched by this). Meanwhile the
  job's line says "Waiting for the card: the image engine is busy" (or "the voice engine"), and
  no card job of the open engine is handed out any more, so the job keeps its place in line.
- The idle release and a game stop whichever engine is open. Voice Lab has no unload route; stopping
  it means stopping its unit (`artlab-engine voicelab-stop`).
- `GET /api/kinds`, `GET /api/v1/workers/kinds` and `print-kinds` show `engine` for card kinds.

Parameter types: `string`, `int`, `float`, `bool`, `list`, `object`, `asset`, `assets`. A submit
with an unknown kind or a missing or wrongly typed parameter is refused with a clear text, for
example `Unknown job kind 'song'. Known kinds: face_closeup, text2img, body_view, pose, upscale,
remove_bg.` or `job kind echo: parameter 'picture' is required`. Parameters the schema does not
name are allowed and passed through. A `seed` parameter gets a random value when missing.

Submitting any kind from the page side: `POST /api/jobs` with
`{"kind": "song", "params": {"lyrics": "..."}}` (session cookie). `{"prompt": "..."}` alone still
makes an SDXL picture as before. `GET /api/kinds` lists the kinds in use.

## Tokens

Every worker has its own token; the page password is never used. Only the blake3 hash of the
token is stored, so it is shown once:

- CLI on the Art Lab computer: `./artlab-server --config artlab.toml add-worker --id comfy-1 --name "ComfyUI"`
- API (session cookie): `POST /api/workers {"id": "comfy-1", "name": "..."}` answers
  `{"id": "comfy-1", "name": "...", "token": "alw_..."}`.

Ids are 1-40 lowercase letters, digits, `-` or `_`. `GET /api/workers` lists workers (classes,
capacity, last seen, running jobs; the built-in worker too). `POST /api/workers/{id}/revoke`
disables the token; a revoked worker's calls answer 401 and its running jobs go back in line when
their lease runs out.

The worker sends the token on every call:

```
Authorization: Bearer alw_...
```

A missing, wrong or revoked token answers `401 {"error": "Worker token not valid. ..."}`.

## Endpoints

### `POST /api/v1/workers/register`

Say what you serve. Call it once at start (and again if your classes change).

```json
{"classes": ["comfyui"], "capacity": 1}
```

Answer:

```json
{
  "worker_id": "comfy-1",
  "contract": 1,
  "lease_secs": 90,
  "heartbeat_secs": 30,
  "poll_max_secs": 30,
  "data_dir": "/home/artlab/artlab/data",
  "kinds": [ {"id": "text2img", "label": "Picture from words", "needs_card": true,
              "worker_class": "comfyui", "params": {"prompt": {"type": "string", "required": true}, "...": "..."},
              "outputs": ["image/*"], "max_runtime_secs": 1800, "memory_cap_mb": 8192,
              "derived": false, "licence": "..."} ]
}
```

`capacity` (1-16) is how many jobs you may hold at once. `data_dir` is where the server keeps
files, for workers on the same machine (see results by path). Every call with your token counts
as a sign of life; a worker whose last call is older than two lease times (180 s) counts as gone,
and its kinds show "Waiting for a worker that can do this" until it calls again.

### `POST /api/v1/workers/claim`

Take the next job of your classes. Long poll: the server waits up to `wait_secs` (0-30) for a
job before answering `204 No Content`. First come, first served by submit time; card kinds are
left out while the gate is closed; a worker at its capacity gets nothing.

```json
{"wait_secs": 20}
```

Answer `200`:

```json
{
  "id": "7a1c…", "kind": "face_closeup", "attempt": 1,
  "claimed_at": 1762550000, "lease_until": 1762550090, "lease_secs": 90,
  "params": {"template": "klein-multiref", "prompt": "…", "refs": ["a1", "a2"], "seed": 42, "width": 1024, "height": 1024,
             "character_id": "…", "step": "face"},
  "inputs": [
    {"param": "refs", "asset_id": "a1", "path": "assets/3f9c….png", "url": "/api/v1/workers/files/a1",
     "mime": "image/png", "width": 1024, "height": 1024}
  ],
  "kind_def": {"id": "face_closeup", "label": "Face close-up", "needs_card": true, "outputs": ["image/*"], "...": "..."}
}
```

`inputs` are the files behind the kind's `asset` and `assets` parameters: fetch them from `url`
(with the token) or read `path` relative to `data_dir` on the same machine. The job is yours from
now on and shows "Running on <worker id>" on the page.

### `POST /api/v1/workers/heartbeat`

While a job runs, call this (or send progress) at least every `heartbeat_secs`. It extends the
lease of every job you hold.

```json
{"running": ["7a1c…"]}
```

Answer: `{"ok": true, "lease_secs": 90, "jobs": [{"id": "7a1c…", "status": "running", "lease_until": …}], "stop": []}`.
`stop` lists ids you named that are not yours any more (cancelled from the page, or taken away
after your lease ran out): stop working on them.

### `POST /api/v1/workers/jobs/{id}/progress`

```json
{"percent": 40, "stage": "Making the picture: step 4 of 10"}
```

Both fields optional. Also extends the lease. As `multipart/form-data` you may add a `preview`
picture (PNG/JPEG/WebP, up to 2 MB) besides the `percent` and `stage` fields; the page can fetch it
at `GET /api/jobs/{id}/preview`. Answer `{"status": "running", "percent": 40, "lease_until": …}`.
`409` means the job is not yours any more (`{"error": "This job is not running under this worker
any more: it is cancelled."}`): stop.

### `POST /api/v1/workers/jobs/{id}/result`

The job is done. Two ways:

1. **Upload** as `multipart/form-data`: one or more `file` parts (file name kept, type sniffed)
   and an optional `meta` text part with JSON.
2. **Path**, for a worker on the same machine: drop the files into `<data_dir>/incoming/` and send
   JSON `{"files": [{"path": "incoming/out.png", "name": "out.png"}], "meta": {…}}`. Paths are
   relative to the data folder and must sit under `incoming/`; the server moves the file into the
   library and removes it from `incoming/`.

`meta`: `{"engine": "comfyui", "model": "flux-2-klein-4b-fp8.safetensors", "note": "template klein-multiref"}`,
all optional (engine falls back to the worker id, model to the template's model).

Each file becomes an asset with provenance (`generated`, or `derived` when the kind says so),
the parents = the job's input assets, the kind's licence text, and the character links today's
jobs make (the job's `character_id`, `step` and `label`; a derived picture joins its parent's
characters). File types must match the kind's `outputs`. Answer: the job (`"status": "done"`,
`"result_asset_ids": [...]`, `"status_line": "Done in 23 s"`). `400` with no file or a wrong type,
`409` when the job was cancelled meanwhile (the files are kept in the library all the same).

### `POST /api/v1/workers/jobs/{id}/fail`

```json
{"error": "ComfyUI answered 500: out of memory", "retryable": true}
```

`retryable: true` puts the job back in line (another worker, or you, may take it again) until
`worker_max_attempts` (3) tries are used up; then, or with `retryable: false`, the job is failed
with your text. Answer: the job.

### `GET /api/v1/workers/files/{asset_id}`

The bytes of an input file (same as the page's `/files/{id}`, but with the worker token).

### `GET /api/v1/workers/jobs/{id}` and `GET /api/v1/workers/kinds`

The job as the page sees it (only jobs you hold or held), and the kinds for your classes.

## The job state machine

```
            submit                         claim (worker)                 result
 (new) ──────────────► queued ────────────────────────────► running ───────────────► done
                        │  ▲                                  │  │
     card needed and    │  │ OK given, or the card is ours    │  │ fail (not retryable),
     Heretic is up      ▼  │                                  │  │ too long for the kind,
                     waiting_ok                               │  │ last try used up
                        │                                     │  └──────────────────► failed
                        │ cancel                              │
                        └─────────► cancelled ◄───────────────┘ cancel (the worker hears it
                                        ▲                        from progress/heartbeat: 409)
             running ── lease ran out, fail (retryable), or a game took the card ──► queued   (attempts + 1)
```

- `queued`: waiting for a worker. The line says "Waiting in line", "Waiting for a worker that can
  do this" (no connected worker serves the kind), "Waiting for the card: a game is running" (the card
  keeper says someone else has the card; the job is asked for again every second, no button), or
  the card gate's words ("Pausing Heretic", "Starting the image engine (about a minute)") while the
  card is being fetched for it.
- `waiting_ok`: Heretic has the card and nobody said yes; the page's "Pause Heretic for this job"
  button (or the always-allow setting) moves it back to `queued`. Jobs waiting for an OK run as
  soon as the card is ours for another job.
- `running`: held by one worker (`worker_id`, `claimed_at`, `lease_until`, `attempts`, `percent`).
- `done`, `failed`, `cancelled` are final.

Only one worker can hold a job: the claim is one SQL `UPDATE … RETURNING`, and progress, result
and fail only count when they come from the holding worker (else `409`).

## Timeouts

| What | Default | Where |
|---|---|---|
| Lease: a running job whose worker sent nothing goes back in line | 90 s (`worker_lease_secs`) | every heartbeat or progress call renews it |
| Heartbeat advice | lease / 3 = 30 s | `heartbeat_secs` in the register answer |
| Tries before a job fails for good (lease ran out or `retryable` fails) | 3 (`worker_max_attempts`) | `attempts` on the job |
| Time limit per kind | `max_runtime_secs` in the kinds file (1800 s for pictures, 600 s for rembg) | the job fails with "took longer than N minutes" |
| Long poll | at most 30 s per claim call | `wait_secs` |
| Card idle release | 180 s after the last job (`idle_secs`) | the gate gives the card back |

The built-in worker has no lease (it lives in the server: if the server dies, a restart marks its
running jobs failed, as before). Jobs of HTTP workers survive a server restart; their lease decides.

## The built-in worker

`builtin_worker = true` (default) runs the server's own worker: classes `comfyui` and `tools`,
capacity 1, id `builtin`. It claims through the same functions, sends the same progress lines
("Making the picture: step 4 of 10"), and stores results through the same path. Set it to
`false` once a Python ComfyUI worker takes over, or leave both on: first come, first served.

## Config (artlab.toml)

```toml
jobkinds_file = "/home/artlab/artlab/jobkinds.toml"   # optional; default: jobkinds.toml next to artlab.toml, else built in
worker_lease_secs = 90
worker_max_attempts = 3
builtin_worker = true
```

## Errors

| Code | Meaning |
|---|---|
| 400 | bad request: register without classes, claim before register, unknown kind or bad parameters, no result file, wrong result type, bad path |
| 401 | worker token missing, wrong or revoked |
| 404 | no such job (or not yours) |
| 409 | the job is not running under this worker any more (cancelled, requeued, done); for `POST /api/workers`: the id exists |

Every error body is `{"error": "plain words"}`.

## A tiny Python worker

`examples/python-worker/worker.py` (standard library only) registers, claims, fetches the input,
reports progress, hands back a result or a failure. Against a test server:

```sh
# on the server side, once: make a worker and copy its token
./artlab-server --config artlab.toml add-worker --id py-echo --name "Python example"
# the worker (classes default to "test"; the example "echo" kind is in the test kinds file)
ARTLAB_URL=http://127.0.0.1:8642 ARTLAB_TOKEN=alw_... python3 examples/python-worker/worker.py --classes test
```

Replace `do_job()` with real work (call ComfyUI, Voice Lab, …) and call `progress()` at least
every `heartbeat_secs` while it runs. Long work in another thread or process should still send a
heartbeat from the main loop.

A real one: `workers/voicelab/worker.py` (Voice Lab: speech, voice conversion, sound effects; kinds in
`deploy/jobkinds.voice.toml.example`, see `workers/voicelab/README.md`).
