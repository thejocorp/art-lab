# Card keeper: one owner for the GPU

Several programs share one graphics card: Art Lab's image and voice engines, a local chat model, agents and
games. The card keeper (`crates/artlab-card`) decides who has the card. It is a library and a small binary
over a shared directory, so a program in any language can take part through the file protocol below. A
running game always wins; everything else waits in line or gets a smaller share, as the policy says.

## 1. The file protocol (for any language)

Directory `D` = `$ARTLAB_CARD_DIR`, else `$XDG_RUNTIME_DIR/artlab-card`, else `/run/user/<uid>/artlab-card`.
Create it if missing. All times are Unix seconds (integers).

* `D/card.lock`: never renamed or deleted. **Mutex**: `flock(fd, LOCK_EX)` (BSD flock; Python
  `fcntl.flock`, shell `flock`; not `fcntl` byte-range locks, they do not interact with flock). Hold it only for the
  read-modify-write below (milliseconds). Try non-blocking and retry for up to 5 s; give up with an error after that.
  The lock dies with the process, so there is no stale lock to clean. The file may exist with nobody holding it.
* `D/card.json`: the state. Replace it atomically: write `card.json.tmp.<pid>` in the same directory, `fsync`,
  `rename`. A file that does not parse is moved to `card.json.corrupt` and treated as empty. A `version` other than 1
  must not be overwritten.
* `D/game.d/<pid>`: empty file, one per running game wrapper, name = the wrapper's pid. Active while `/proc/<pid>`
  exists and is not a zombie. Stale ones may be deleted by anybody.

```json
{
  "version": 1,
  "leases": [
    {"holder": "art_lab", "class": "batch", "pid": 4242, "job": "video 3",
     "size": {"vram_gb": 14.0, "remote_cost_cents": null},
     "since": 1000, "expires_at": 1120,
     "stop_requested_at": null, "stop_reason": null,
     "alongside": false, "created_hold": false}
  ],
  "waiters": [
    {"holder": "heretic", "class": "interactive", "pid": null, "job": null,
     "size": {"vram_gb": 20.0, "remote_cost_cents": null},
     "since": 1010, "seen": 1015}
  ]
}
```

Fields: `holder` is one of `game art_lab live_app heretic agent`; `class` is `batch`, `interactive` or `game`
(only `game` is a game); `pid` is the process to watch (may be null); `stop_reason` is `game_mode` or
`higher_priority`; `alongside` marks a small job running next to a game. `leases` has at most one entry that is not
`alongside`, and at most one `alongside`. Optional fields may be missing; unknown fields should be kept.

**One step**, every client, in this order (the same order as `Keeper` in Rust):

1. Take the flock. Read `card.json` (missing = empty).
2. Drop leases with `expires_at <= now` or a dead `pid`. Drop waiters with `seen + 30 <= now` or a dead `pid`.
3. **Acquire** (`holder`, `class`, `ttl`): if you hold a lease already, set `expires_at = now + ttl` and you are done.
   Else, you may take the card only if all are true: no lease exists; nobody in line is ahead of you (ahead = higher
   class, or same class with an earlier `since`, ties by holder name); no game mode (live marker in `game.d`, or any
   `game` lease or waiter, or the hold file exists while no lease has `created_hold`). Then add a lease
   (`since = now`, `expires_at = now + ttl`). Otherwise add or refresh your waiter entry (keep your old `since`,
   set `seen = now`) and tell the caller to wait and ask again in about 2 s.
4. **Renew**: set `expires_at = now + ttl`. If `stop_requested_at` is set (or, for a client that does not do the
   housekeeping, a game mode is on) tell the caller to stop. If there is no lease, tell the caller it lost the card.
5. **Release**: remove your lease and your waiter entry.
6. Write `card.json`, unlock.

The Rust side additionally sets `stop_requested_at` on running leases when game mode is on (and revokes them after the
grace), applies the policy and withdraws the request when the reason is gone. A client that only follows
the 6 steps is safe but simpler: in game mode it just waits and it never routes or runs next to a game.

**Python client** (stdlib only): [`docs/examples/card_client.py`](examples/card_client.py). The test
`python_and_rust_clients_share_the_card` runs it against the Rust binary.

The smallest possible client, [`docs/examples/card_min.py`](examples/card_min.py) (19 lines of code), only takes the
card when nobody holds it and ignores games, priorities and the line. It is enough for a first experiment, not for
production. Usage of the full client:

```python
import card_client as card
if card.acquire("live_app", "batch", ttl=120, job="cover"):    # False: in line, ask again in 2 s
    ...                                                          # work; every 40 s:
    if card.renew("live_app", 120) is not True:               # "stop": a game runs, None: lost it
        ...                                                      # stop what you started
    card.release("live_app")
```

**Shell** (a game wrapper, an agent): the `artlab-card` binary prints one line of JSON.

```sh
artlab-card game-start --pid $$          # in a game wrapper, before stop-ai
artlab-card game-end --pid $$            # prints {"games_left": N}; run heretic-start only when N is 0
artlab-card acquire agent --job "wan 2.2" --ttl 600 --wait 3600 || exit 1   # waits up to an hour
artlab-card renew agent --ttl 600
artlab-card release agent
artlab-card status
```

Exit codes: 0 ok/granted, 10 waiting, 11 routed to the rented card, 12 refused, 13 not held, 3 lock busy, 2 usage,
1 error. `--pid` defaults to the parent of the command (the shell that called it).

## 2. The policy: one setting, three values

`policy` in the keeper config (TOML, or `--policy` on the command line). **Default `wait`.** It matters only while a
game runs; outside games all requests share the card by priority.

| Value | While a game runs | TOML |
|---|---|---|
| `wait` (a, default) | Every non-game request waits in line until the game stops. | `policy = "wait"` |
| `rented` (b) | A job that can run on the rented card (`remote_cost_cents` set) is answered `Routed`; the caller runs it there. Over the day or month cap, or not rentable: it waits. | `[policy.rented]`<br>`daily_cap_cents = 500`<br>`monthly_cap_cents = 5000` |
| `small_only` (c) | A job up to `max_vram_gb` gets a lease `alongside` the game (one at a time, not asked to stop). Bigger or unknown size: waits. | `[policy.small_only]`<br>`max_vram_gb = 4.0` |

The keeper decides "route" but does not run RunPod and does not keep the money ledger. It asks a `SpendLedger`
(today `NoSpend`) for money already spent, and the caller records the cost. The `artlab-card` binary uses `NoSpend`,
so its caps only test the arithmetic. The real ledger comes with the cost meter (M4).

Other settings (all have defaults): `dir`, `hold_file` (`/run/heretic-hold`; `no_hold_file = true` switches it
off), `stop_grace_secs` 30, `waiter_ttl_secs` 30, `max_ttl_secs` 14400, `interactive_preempts_batch` false (when true,
Heretic chat also asks a running batch job to stop), `lock_timeout_ms` 5000.

## 3. Rust API (library `artlab-card`)

```rust
let keeper = Keeper::new(Config::from_toml(&text)?);            // real files, real clock
let req = Request::new(Holder::ArtLab, 300).job("video 3").size(14.0, Some(250));
match keeper.acquire(&req)? {                                   // or acquire_wait(&req, max)
    Outcome::Granted { lease } => { /* run; keeper.renew(Holder::ArtLab, 300) every 100 s */ }
    Outcome::Waiting { reason, position, retry_after_secs } => { /* show "waiting for the card" */ }
    Outcome::Routed { cost_cents } => { /* run on the rented card */ }
    Outcome::Refused { reason } => { /* bad ttl, wrong class */ }
}
keeper.release(Holder::ArtLab)?;
keeper.status()?;                                               // leases, queue, game_mode, policy
```

Calls block briefly on the file lock: from async code use `tokio::task::spawn_blocking`. For tests,
`Keeper::with_parts` takes `MemStore`, `ManualSignal`, `ManualClock` and a fake `Liveness`.

## 4. What is tested

`cargo test -p artlab-card`: 42 unit tests (priorities, game preempts batch with the 30 s grace and the
withdrawal, expiry and dead owners, waiters leaving the line, hold file with and without our own lease, the three
policy values with caps and sizes, config parsing, JSON protocol, flock timeout, stale and corrupt files) and 9
process tests (three processes racing for the card: one wins; a busy lock times out and then frees; a killed lock
holder frees the lock; a killed lease owner frees the card before its ttl; game markers, a killed game wrapper; the
policy flag reaching the decision; the full and the minimal Python client sharing one directory with the Rust binary).
