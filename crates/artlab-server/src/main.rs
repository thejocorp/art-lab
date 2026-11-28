//! artlab-server [--config PATH] [init-password --password-file PATH | add-worker --id ID [--name NAME] | print-kinds]

use anyhow::{Context, Result};
use artlab_server::config::Config;
use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "usage:\n  artlab-server [--config artlab.toml]\n  artlab-server [--config artlab.toml] init-password --password-file PASSWORD.txt\n  artlab-server [--config artlab.toml] add-worker --id comfy-1 [--name \"ComfyUI\"]\n  artlab-server [--config artlab.toml] print-kinds"
    );
    std::process::exit(2)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn".into()),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let mut config_path = PathBuf::from("artlab.toml");
    let mut command: Option<String> = None;
    let mut password_file: Option<PathBuf> = None;
    let mut worker_id: Option<String> = None;
    let mut worker_name = String::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => config_path = PathBuf::from(args.next().unwrap_or_else(|| usage())),
            "--password-file" => {
                password_file = Some(PathBuf::from(args.next().unwrap_or_else(|| usage())))
            }
            "--id" => worker_id = Some(args.next().unwrap_or_else(|| usage())),
            "--name" => worker_name = args.next().unwrap_or_else(|| usage()),
            "init-password" | "add-worker" | "print-kinds" => command = Some(a),
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }

    let mut cfg = if config_path.exists() {
        Config::load(&config_path)?
    } else {
        Config::default()
    };
    // jobkinds.toml next to the config file is read when the config names no file
    if cfg.jobkinds_file.is_none() {
        let sibling = config_path.with_file_name("jobkinds.toml");
        if sibling.is_file() {
            cfg.jobkinds_file = Some(sibling);
        }
    }

    match command.as_deref() {
        Some("init-password") => {
            let out = password_file.unwrap_or_else(|| usage());
            let password = artlab_server::auth::generate_password();
            cfg.password_hash = artlab_server::auth::hash_password(&password)?;
            cfg.save(&config_path)?;
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&out)
                .with_context(|| format!("write {}", out.display()))?;
            writeln!(f, "{password}")?;
            println!(
                "New password written to {} (not shown here); hash saved in {}",
                out.display(),
                config_path.display()
            );
            return Ok(());
        }
        Some("print-kinds") => {
            let kinds = artlab_server::load_kinds(&cfg)?;
            print!("{}", kinds.to_toml());
            return Ok(());
        }
        Some("add-worker") => {
            let id = worker_id.unwrap_or_else(|| usage());
            let e = artlab_server::real_engines(&cfg);
            let state =
                artlab_server::build_state_with_voice(cfg, e.chat, e.image, e.voice, e.tools)
                    .await?;
            let (w, token) = artlab_server::workers_api::create_worker(&state, &id, &worker_name)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e.message()))?;
            println!("Worker {} made. Its token (shown only now):\n{token}", w.id);
            println!("The worker sends it as: Authorization: Bearer {token}");
            return Ok(());
        }
        _ => {}
    }

    let e = artlab_server::real_engines(&cfg);
    let listen = cfg.listen.clone();
    let state =
        artlab_server::build_state_with_voice(cfg, e.chat, e.image, e.voice, e.tools).await?;
    artlab_server::characters::seed_looks(&state).await?;
    let worker = artlab_server::spawn_worker(state.clone());
    let _thumbs = artlab_server::spawn_thumb_catch_up(state.clone());
    let app = artlab_server::app(state);
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .with_context(|| format!("listen on {listen}"))?;
    tracing::info!("Art Lab listening on http://{listen}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    worker.abort();
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("stopping");
}
