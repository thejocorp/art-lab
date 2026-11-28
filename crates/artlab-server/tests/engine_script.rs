//! deploy/artlab-engine, the voicelab verbs, run for real through the server's
//! HelperControl with a fake `pct` first on the PATH (nothing outside a temp folder
//! is touched, no container exists).

use artlab_core::{EngineControl, EngineVerb};
use artlab_server::control::HelperControl;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const FAKE_PCT: &str = r#"#!/bin/sh
# usage seen by artlab-engine: pct exec 100 -- <command...>
here=$(dirname "$0")
echo "$*" >> "$here/pct.log"
case "$*" in
  "status 100") if [ -f "$here/ct.down" ]; then echo "status: stopped"; else echo "status: running"; fi ;;
  "start 100") rm -f "$here/ct.down" ;;
  "exec 100 -- true") [ ! -f "$here/ct.down" ] ;;
  *"is-active --quiet voicelab.service"*) [ -f "$here/voicelab.up" ] ;;
  *"systemctl stop voicelab.service"*) rm -f "$here/voicelab.up" ;;
  *"systemd-run --unit voicelab"*) touch "$here/voicelab.up" ;;
  *) echo "unexpected: $*" >&2; exit 9 ;;
esac
"#;

fn script_path() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy/artlab-engine")
        .canonicalize()
        .unwrap()
        .display()
        .to_string()
}

#[tokio::test]
async fn the_voicelab_verbs_start_check_and_stop_the_unit_in_ct_100() {
    let dir = tempfile::tempdir().unwrap();
    let pct = dir.path().join("pct");
    std::fs::write(&pct, FAKE_PCT).unwrap();
    std::fs::set_permissions(&pct, std::fs::Permissions::from_mode(0o755)).unwrap();
    let helper = HelperControl::new(&format!(
        "env ARTLAB_CT=100 PATH={}:/usr/bin:/bin sh {}",
        dir.path().display(),
        script_path()
    ))
    .unwrap();
    let log = || std::fs::read_to_string(dir.path().join("pct.log")).unwrap_or_default();

    assert_eq!(
        helper.run(EngineVerb::VoicelabStatus).await.unwrap(),
        "stopped"
    );
    // the container does not start at boot: the start verb brings the container up first
    std::fs::write(dir.path().join("ct.down"), "").unwrap();
    helper.run(EngineVerb::VoicelabStart).await.unwrap();
    assert_eq!(log().matches("start 100").count(), 1, "{}", log());
    assert_eq!(
        helper.run(EngineVerb::VoicelabStatus).await.unwrap(),
        "running"
    );
    let started = log();
    assert!(
        started.contains(
            "exec 100 -- systemd-run --unit voicelab --collect -p StandardOutput=append:/opt/voicelab/serve.log -p StandardError=append:/opt/voicelab/serve.log /opt/voicelab/venv/bin/python /opt/voicelab/serve.py"
        ),
        "{started}"
    );

    // a second start does nothing
    assert_eq!(
        helper.run(EngineVerb::VoicelabStart).await.unwrap(),
        "already running"
    );
    assert_eq!(log().matches("systemd-run").count(), 1);
    assert_eq!(
        log().matches("start 100").count(),
        1,
        "container started once"
    );

    helper.run(EngineVerb::VoicelabStop).await.unwrap();
    assert!(log().contains("exec 100 -- systemctl stop voicelab.service"));
    assert_eq!(
        helper.run(EngineVerb::VoicelabStatus).await.unwrap(),
        "stopped"
    );
    // stopping a stopped unit is fine
    assert_eq!(
        helper.run(EngineVerb::VoicelabStop).await.unwrap(),
        "stopped"
    );
}
