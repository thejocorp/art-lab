//! Several real processes share one card directory: the `artlab-card` binary
//! (and the Python client from docs/examples) against the same flock'd files.

use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_artlab-card");

/// Run the CLI; returns (exit code, JSON line).
fn card(dir: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(BIN)
        .args(["--dir", dir.to_str().unwrap(), "--hold-file", "none"])
        .args(args)
        // never read the real ~/.config/artlab/card.toml
        .env("XDG_CONFIG_HOME", dir.join("no-xdg"))
        .output()
        .unwrap();
    let json = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().unwrap(), json)
}

/// A process that stays alive until the test kills it.
fn sleeper() -> Child {
    Command::new("sleep").arg("60").spawn().unwrap()
}

fn kill(mut c: Child) {
    c.kill().unwrap();
    c.wait().unwrap();
}

#[test]
fn racing_processes_have_exactly_one_winner() {
    let d = tempfile::tempdir().unwrap();
    let me = std::process::id().to_string();
    let kids: Vec<Child> = ["art_lab", "live_app", "agent"]
        .iter()
        .map(|h| {
            Command::new(BIN)
                .args(["--dir", d.path().to_str().unwrap(), "--hold-file", "none"])
                .args(["acquire", h, "--pid", &me, "--ttl", "60"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut codes: Vec<i32> = kids
        .into_iter()
        .map(|mut k| k.wait().unwrap().code().unwrap())
        .collect();
    codes.sort();
    assert_eq!(codes, vec![0, 10, 10]);

    let (code, st) = card(d.path(), &["status"]);
    assert_eq!(code, 0);
    assert_eq!(st["leases"].as_array().unwrap().len(), 1);
    assert_eq!(st["waiters"].as_array().unwrap().len(), 2);
}

#[test]
fn a_busy_lock_times_out_then_frees_up() {
    let d = tempfile::tempdir().unwrap();
    let mut holder = Command::new(BIN)
        .args(["--dir", d.path().to_str().unwrap(), "hold-lock", "2"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(holder.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "locked");

    // too impatient: exit code 3
    let (code, _) = card(d.path(), &["--lock-timeout-ms", "100", "status"]);
    assert_eq!(code, 3);
    // patient enough: waits for the holder to finish, then works
    let t = Instant::now();
    let (code, _) = card(d.path(), &["--lock-timeout-ms", "10000", "status"]);
    assert_eq!(code, 0);
    assert!(t.elapsed() >= Duration::from_millis(500));
    holder.wait().unwrap();
}

#[test]
fn the_lock_of_a_killed_process_is_free_at_once() {
    let d = tempfile::tempdir().unwrap();
    let mut holder = Command::new(BIN)
        .args(["--dir", d.path().to_str().unwrap(), "hold-lock", "60"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(holder.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "locked");
    holder.kill().unwrap();
    holder.wait().unwrap();
    // card.lock is still on disk, but nobody holds the flock any more
    assert!(d.path().join("card.lock").exists());
    let t = Instant::now();
    let (code, _) = card(d.path(), &["--lock-timeout-ms", "1000", "status"]);
    assert_eq!(code, 0);
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_lease_of_a_killed_process_is_dropped_before_its_ttl() {
    let d = tempfile::tempdir().unwrap();
    let owner = sleeper();
    let pid = owner.id().to_string();
    let (code, _) = card(
        d.path(),
        &["acquire", "art_lab", "--pid", &pid, "--ttl", "3600"],
    );
    assert_eq!(code, 0);
    let (code, out) = card(d.path(), &["acquire", "agent", "--pid", &pid]);
    assert_eq!(code, 10);
    assert_eq!(out["reason"]["why"], "held_by");

    kill(owner); // crash: no release, the ttl is an hour away
    let me = std::process::id().to_string();
    let (code, out) = card(d.path(), &["acquire", "agent", "--pid", &me]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_game_marker_holds_jobs_back_and_a_dead_game_does_not() {
    let d = tempfile::tempdir().unwrap();
    let me = std::process::id().to_string();
    let game = sleeper();
    let gpid = game.id().to_string();

    let (code, _) = card(d.path(), &["game-start", "--pid", &gpid]);
    assert_eq!(code, 0);
    let (code, out) = card(d.path(), &["acquire", "art_lab", "--pid", &me]);
    assert_eq!(code, 10);
    assert_eq!(out["reason"]["why"], "game_mode");
    let (_, st) = card(d.path(), &["status"]);
    assert_eq!(st["game_mode"], true);

    // the wrapper is killed without game-end: the stale marker is ignored
    kill(game);
    let (code, _) = card(d.path(), &["acquire", "art_lab", "--pid", &me]);
    assert_eq!(code, 0);
}

#[test]
fn game_start_asks_the_running_job_to_stop() {
    let d = tempfile::tempdir().unwrap();
    let me = std::process::id().to_string();
    let game = sleeper();
    let gpid = game.id().to_string();
    card(d.path(), &["acquire", "art_lab", "--pid", &me]);
    card(d.path(), &["game-start", "--pid", &gpid]);
    let (code, out) = card(d.path(), &["renew", "art_lab"]);
    assert_eq!(code, 0);
    assert_eq!(out["lease"]["stop_reason"], "game_mode");

    // two wrappers: the first ends, the card stays the game's
    let game2 = sleeper();
    let g2 = game2.id().to_string();
    card(d.path(), &["game-start", "--pid", &g2]);
    let (_, out) = card(d.path(), &["game-end", "--pid", &gpid]);
    assert_eq!(out["games_left"], 1);
    let (_, out) = card(d.path(), &["game-end", "--pid", &g2]);
    assert_eq!(out["games_left"], 0);
    // game over: the stop request is lifted
    let (_, out) = card(d.path(), &["renew", "art_lab"]);
    assert_eq!(out["lease"]["stop_requested_at"], Value::Null);
    kill(game);
    kill(game2);
}

#[test]
fn the_policy_setting_reaches_the_decision() {
    let d = tempfile::tempdir().unwrap();
    let me = std::process::id().to_string();
    let game = sleeper();
    card(d.path(), &["game-start", "--pid", &game.id().to_string()]);

    let big = [
        "acquire",
        "art_lab",
        "--pid",
        &me,
        "--vram",
        "20",
        "--remote-cents",
        "300",
    ];
    let run = |policy: &str| {
        let mut a = vec!["--policy", policy];
        a.extend(big);
        let r = card(d.path(), &a);
        card(d.path(), &["release", "art_lab"]);
        r
    };
    assert_eq!(run("wait").0, 10);
    let (code, out) = run("rented:500:5000");
    assert_eq!((code, out["cost_cents"].as_u64()), (11, Some(300)));
    assert_eq!(run("rented:100:5000").0, 10);
    assert_eq!(run("small:6").0, 10);
    let (code, out) = card(
        d.path(),
        &[
            "--policy", "small:6", "acquire", "agent", "--pid", &me, "--vram", "4",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(out["lease"]["alongside"], true);
    kill(game);
}

/// The binary without `--config`, with its config home in `xdg`.
fn card_in(xdg: &Path, dir: &Path, args: &[&str]) -> (i32, Value, String) {
    let out = Command::new(BIN)
        .args(["--dir", dir.to_str().unwrap(), "--hold-file", "none"])
        .args(args)
        .env("XDG_CONFIG_HOME", xdg)
        .output()
        .unwrap();
    let json = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (
        out.status.code().unwrap(),
        json,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_default_card_toml_is_read_and_a_bad_one_falls_back_with_a_warning() {
    let d = tempfile::tempdir().unwrap();
    let xdg = d.path().join("xdg");
    std::fs::create_dir_all(xdg.join("artlab")).unwrap();
    let file = xdg.join("artlab").join("card.toml");
    let dir = d.path().join("card");
    let me = std::process::id().to_string();
    let game = sleeper();
    card_in(&xdg, &dir, &["game-start", "--pid", &game.id().to_string()]);
    let ask = |vram: &str| {
        let r = card_in(
            &xdg,
            &dir,
            &["acquire", "art_lab", "--pid", &me, "--vram", vram],
        );
        card_in(&xdg, &dir, &["release", "art_lab"]);
        r
    };

    // no file: policy wait, the game holds everything back
    assert_eq!(ask("4").0, 10);
    // the file says small_only 6: a 4 GB job runs next to the game, a 20 GB job waits
    std::fs::write(&file, "[policy.small_only]\nmax_vram_gb = 6.0\n").unwrap();
    let (code, out, err) = ask("4");
    assert_eq!((code, out["lease"]["alongside"].as_bool()), (0, Some(true)));
    assert_eq!(err, "");
    assert_eq!(ask("20").0, 10);
    // policy "wait" written out waits for everything
    std::fs::write(&file, "policy = \"wait\"\n").unwrap();
    assert_eq!(ask("4").0, 10);
    // a bad file: a warning on stderr and the defaults (wait)
    std::fs::write(&file, "policy = \"sometimes\"\n").unwrap();
    let (code, _, err) = ask("4");
    assert_eq!(code, 10);
    assert!(
        err.contains("card.toml") && err.contains("not usable"),
        "{err}"
    );
    kill(game);
}

// ---- the Python client from docs/examples (stdlib only) ----

fn python_client() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples/card_client.py")
}

fn py(dir: &Path, args: &[&str]) -> Option<Value> {
    let out = Command::new("python3")
        .arg("-I")
        .arg(python_client())
        .args(args)
        .env("ARTLAB_CARD_DIR", dir)
        .env("ARTLAB_CARD_HOLD", dir.join("no-such-hold-file"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "python: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).ok()
}

#[test]
fn python_and_rust_clients_share_the_card() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not found: skipped");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let me = std::process::id().to_string();

    // Rust holds: Python waits, and shows up in Rust's queue
    assert_eq!(card(d.path(), &["acquire", "art_lab", "--pid", &me]).0, 0);
    assert_eq!(
        py(d.path(), &["acquire", "live_app", "batch", "60", &me]),
        Some(Value::Bool(false))
    );
    let (_, st) = card(d.path(), &["status"]);
    assert_eq!(st["waiters"][0]["holder"], "live_app");

    // Rust releases: Python takes the card, Rust now waits behind it
    card(d.path(), &["release", "art_lab"]);
    assert_eq!(
        py(d.path(), &["acquire", "live_app", "batch", "60", &me]),
        Some(Value::Bool(true))
    );
    let (code, out) = card(d.path(), &["acquire", "art_lab", "--pid", &me]);
    assert_eq!(code, 10);
    assert_eq!(out["reason"]["holder"], "live_app");
    assert_eq!(
        py(d.path(), &["renew", "live_app", "60"]),
        Some(Value::Bool(true))
    );

    // a game starts (Rust side flags the stop); Python sees it on renew
    let game = sleeper();
    card(d.path(), &["game-start", "--pid", &game.id().to_string()]);
    assert_eq!(
        py(d.path(), &["renew", "live_app", "60"]),
        Some(Value::String("stop".into()))
    );
    py(d.path(), &["release", "live_app"]);
    assert_eq!(
        py(d.path(), &["renew", "live_app", "60"]),
        Some(Value::Null)
    );
    // Python also waits during the game
    assert_eq!(
        py(d.path(), &["acquire", "agent", "batch", "60", &me]),
        Some(Value::Bool(false))
    );
    kill(game);
    card(d.path(), &["release", "art_lab"]);
    assert_eq!(
        py(d.path(), &["acquire", "agent", "batch", "60", &me]),
        Some(Value::Bool(true))
    );
}

#[test]
fn the_minimal_python_client_follows_the_protocol() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not found: skipped");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let min = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples/card_min.py");
    let run = |args: &[&str]| -> Value {
        let out = Command::new("python3")
            .arg("-I")
            .arg(&min)
            .args(args)
            .env("ARTLAB_CARD_DIR", d.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert_eq!(run(&["acquire", "live_app"]), Value::Bool(true));
    let me = std::process::id().to_string();
    let (code, out) = card(d.path(), &["acquire", "agent", "--pid", &me]);
    assert_eq!(code, 10, "{out}");
    assert_eq!(out["reason"]["holder"], "live_app");
    assert_eq!(run(&["release", "live_app"]), Value::Null);
    assert_eq!(card(d.path(), &["acquire", "agent", "--pid", &me]).0, 0);
    assert_eq!(run(&["acquire", "live_app"]), Value::Bool(false));
}
