use super::*;

#[test]
fn proc_liveness() {
    assert!(ProcLiveness.alive(std::process::id()));
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    assert!(!ProcLiveness.alive(pid));
}

#[test]
fn zombie_counts_as_gone() {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    // not waited for yet: a zombie for a moment
    for _ in 0..200 {
        if !ProcLiveness.alive(pid) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!ProcLiveness.alive(pid));
    child.wait().unwrap();
}

fn store(dir: &Path) -> FileStore {
    FileStore::new(dir, Duration::from_millis(200))
}

#[test]
fn state_survives_between_steps() {
    let d = tempfile::tempdir().unwrap();
    let s = store(d.path());
    s.transact(&mut |st| {
        st.waiters.push(crate::model::Waiter {
            holder: crate::model::Holder::Agent,
            class: crate::model::Class::Batch,
            pid: None,
            job: None,
            size: Default::default(),
            since: 1,
            seen: 1,
        })
    })
    .unwrap();
    let mut n = 0;
    s.transact(&mut |st| n = st.waiters.len()).unwrap();
    assert_eq!(n, 1);
}

#[test]
fn a_second_lock_times_out_while_the_first_is_held() {
    let d = tempfile::tempdir().unwrap();
    let s = store(d.path());
    let held = s.lock().unwrap();
    // a separate open file description conflicts even inside one process
    let err = store(d.path()).transact(&mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::LockTimeout), "{err}");
    drop(held);
    store(d.path()).transact(&mut |_| {}).unwrap();
}

#[test]
fn leftover_lock_file_is_not_a_lock() {
    // a crashed process leaves card.lock behind; nobody holds the flock
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(LOCK_FILE), b"4242").unwrap();
    std::fs::write(d.path().join("card.json.tmp.4242"), b"{ torn").unwrap();
    store(d.path()).transact(&mut |_| {}).unwrap();
}

#[test]
fn corrupt_state_is_set_aside_and_replaced() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join(STATE_FILE), b"{\"version\": 1, \"leas").unwrap();
    let mut got = None;
    store(d.path())
        .transact(&mut |st| got = Some(st.clone()))
        .unwrap();
    assert_eq!(got.unwrap(), State::default());
    assert!(d.path().join("card.json.corrupt").exists());
    // and the new file is valid
    let text = std::fs::read_to_string(d.path().join(STATE_FILE)).unwrap();
    assert!(serde_json::from_str::<State>(&text).is_ok());
}

#[test]
fn newer_state_version_is_not_overwritten() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join(STATE_FILE),
        br#"{"version": 2, "leases": [], "waiters": []}"#,
    )
    .unwrap();
    let err = store(d.path()).transact(&mut |_| {}).unwrap_err();
    assert!(matches!(err, Error::UnsupportedVersion(2)));
}

#[test]
fn manual_clock_moves() {
    let c = ManualClock::new(10);
    c.advance(5);
    assert_eq!(c.now(), 15);
}
