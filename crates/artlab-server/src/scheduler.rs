//! The scheduler: once a second it requeues jobs whose worker stopped
//! answering, fails jobs that run too long, asks the card gate to open the card
//! for the next card job in line, frees jobs that waited for an OK once the
//! card is ours, puts the running card job back when the gate must give the
//! card away (a game started), and gives the card back when the queue has
//! been idle. Workers (the built-in one and the HTTP ones) claim jobs themselves.

use crate::jobs::{self, BUILTIN_WORKER};
use crate::state::Shared;
use anyhow::Result;
use artlab_core::{now, CardEngine, GateAnswer, GateTick, Job, JobEvent, JobStatus};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The line a queued job shows while no connected worker serves its kind.
pub const NO_WORKER_LINE: &str = "Waiting for a worker that can do this";

/// Runs forever.
pub async fn run(state: Shared) {
    if let Err(e) = jobs::recover(&state).await {
        tracing::error!("recover failed: {e}");
    }
    // the card from before a restart goes back unless a worker still runs a card job on it
    if let Ok(Some(_)) = state.db.lease().await {
        let running_card = running_card_job(&state).await.unwrap_or(None);
        if running_card.is_none() {
            tracing::info!("found a lease from before the restart; releasing it");
            state.gate.close().await;
        }
    }
    loop {
        if let Err(e) = tick(&state).await {
            tracing::error!("scheduler: {e}");
        }
        tokio::select! {
            _ = state.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

fn needs_card(state: &Shared, job: &Job) -> bool {
    state
        .kinds
        .get(job.kind.as_str())
        .is_some_and(|d| d.needs_card)
}

/// The engine a job's kind needs on the card; `None` for a kind that needs no card.
fn card_engine_of(state: &Shared, job: &Job) -> Option<CardEngine> {
    state.kinds.engine_of(job.kind.as_str())
}

async fn running_card_job(state: &Shared) -> Result<Option<String>> {
    Ok(state
        .db
        .jobs_with_status(JobStatus::Running)
        .await?
        .into_iter()
        .find(|j| needs_card(state, j))
        .map(|j| j.id))
}

/// The kinds some connected worker can take right now: the built-in worker's
/// classes plus the classes of HTTP workers seen within two lease times.
async fn served_kinds(state: &Shared) -> Result<BTreeSet<String>> {
    let mut classes: BTreeSet<String> = BTreeSet::new();
    if state.cfg.builtin_worker {
        classes.extend(crate::builtin::CLASSES.iter().map(|c| c.to_string()));
    }
    let fresh = now() - 2 * state.cfg.worker_lease_secs;
    for w in state.db.workers().await? {
        if !w.disabled && w.last_seen.is_some_and(|t| t >= fresh) {
            classes.extend(w.classes.iter().cloned());
        }
    }
    Ok(state
        .kinds
        .all()
        .iter()
        .filter(|k| classes.contains(&k.worker_class))
        .map(|k| k.id.clone())
        .collect())
}

async fn tick(state: &Shared) -> Result<()> {
    let t = now();

    // 1. workers that stopped answering: their jobs go back in line, or fail after the last try
    for job in state.db.expired_running_jobs(t, BUILTIN_WORKER).await? {
        let who = job.worker_id.clone().unwrap_or_default();
        if job.attempts < state.cfg.worker_max_attempts {
            let line = format!("Worker {who} stopped answering; back in line for another try");
            if let Some(j) = state.db.requeue_job(&job.id, &line, None).await? {
                tracing::warn!("job {} back in line: {who} stopped answering", job.id);
                state.emit(JobEvent::Job(j));
                state.claim_wake.notify_waiters();
            }
        } else {
            fail_running(
                state,
                &job,
                &format!(
                    "Worker {who} stopped answering, and the job was tried {} times.",
                    job.attempts
                ),
            )
            .await?;
        }
    }

    // 2. jobs that run too long for their kind
    let running = state.db.jobs_with_status(JobStatus::Running).await?;
    for job in &running {
        let Some(def) = state.kinds.get(job.kind.as_str()) else {
            continue;
        };
        let since = job.claimed_at.or(job.started_at).unwrap_or(job.created_at);
        if t - since > def.max_runtime_secs {
            if job.worker_id.as_deref() == Some(BUILTIN_WORKER)
                && job.kind != artlab_core::kinds::REMOVE_BG
            {
                if let Err(e) = state.image.interrupt().await {
                    tracing::warn!("interrupt failed: {e}");
                }
            }
            fail_running(
                state,
                job,
                &format!(
                    "The job took longer than {} minutes and was stopped.",
                    def.max_runtime_secs / 60
                ),
            )
            .await?;
        }
    }

    // 3. the card. When the gate must give it away (a game started), the
    //    running card job goes back in line first, then the card goes back.
    let running_card = running.iter().find(|j| needs_card(state, j));
    if let GateTick::GiveBack(line) = state.gate.tick(running_card.map(|j| j.id.as_str())).await {
        if let Some(job) = running_card {
            put_back(state, job, &line).await?;
        }
        tracing::info!("giving the card back: {line}");
        state.gate.close().await;
    }
    let mut open_engine = state.gate.open_engine().await;
    if open_engine.is_some() {
        let waiting = state.db.jobs_with_status(JobStatus::WaitingOk).await?;
        for mut job in waiting {
            jobs::move_to(
                state,
                &mut job,
                JobStatus::Queued,
                "The card is free for us, waiting in line",
            )
            .await?;
            state.claim_wake.notify_waiters();
        }
    }

    // 4. the next card job in line asks for the card. When the card is open for
    //    the other engine it is handed over, but only once no card job of the
    //    open engine runs; until then no card job is claimed (handover_pending)
    //    and the job says why it waits.
    let served = served_kinds(state).await?;
    let mut pending = false;
    {
        let card_kinds: Vec<&str> = state
            .kinds
            .all()
            .iter()
            .filter(|k| k.needs_card && served.contains(&k.id))
            .map(|k| k.id.as_str())
            .collect();
        if let Some(mut job) = state.db.next_queued_of_kinds(&card_kinds).await? {
            let want = card_engine_of(state, &job).unwrap_or_default();
            let ask = match open_engine {
                None => true,
                Some(e) if e == want => false,
                Some(e) => {
                    // stop new claims first, then look who runs: a job claimed
                    // a moment ago must be seen
                    state.handover_pending.store(true, Ordering::SeqCst);
                    let busy = state
                        .db
                        .jobs_with_status(JobStatus::Running)
                        .await?
                        .iter()
                        .any(|j| card_engine_of(state, j) == Some(e));
                    if busy {
                        pending = true;
                        let line = format!("Waiting for the card: the {} is busy", e.plain_name());
                        if job.status_line != line {
                            jobs::set_line(state, &job.id, &line).await;
                        }
                    }
                    !busy
                }
            };
            if ask {
                match open_card_for(state, &job).await {
                    GateAnswer::Open => {
                        open_engine = Some(want);
                        state.touch_activity();
                        state.claim_wake.notify_waiters();
                    }
                    GateAnswer::NeedOk => {
                        jobs::move_to(
                            state,
                            &mut job,
                            JobStatus::WaitingOk,
                            "Waiting for your OK to pause the local model",
                        )
                        .await?;
                    }
                    GateAnswer::Wait(text) => {
                        // someone else has the card (a game): the job stays in
                        // line and says so; the gate is asked again next round
                        if job.status_line != text {
                            jobs::set_line(state, &job.id, &text).await;
                        }
                    }
                    GateAnswer::Failed(text) => {
                        if let Ok(Some(fresh)) = state.db.job(&job.id).await {
                            if fresh.status == JobStatus::Queued {
                                job = fresh;
                                job.error = Some(text.clone());
                                job.finished_at = Some(now());
                                let short =
                                    artlab_core::ellipsize(text.trim_end_matches(['.', ' ']), 160);
                                jobs::move_to(
                                state,
                                &mut job,
                                JobStatus::Failed,
                                &format!("Failed: {short}. Try again; if it keeps failing, look at the engine log."),
                            )
                            .await?;
                            }
                        }
                    }
                }
            }
        }
    }
    state.handover_pending.store(pending, Ordering::SeqCst);

    // 5. jobs nobody can take right now say so
    let queued = state.db.jobs_with_status(JobStatus::Queued).await?;
    for job in &queued {
        if !served.contains(job.kind.as_str()) && job.status_line != NO_WORKER_LINE {
            jobs::set_line(state, &job.id, NO_WORKER_LINE).await;
        }
    }

    // 6. idle: give the card back (whichever engine holds it)
    if open_engine.is_some() {
        let card_waiting = queued
            .iter()
            .any(|j| needs_card(state, j) && served.contains(j.kind.as_str()));
        let running_card = running_card_job(state).await?;
        if running_card.is_none()
            && !card_waiting
            && now() - state.last_activity() >= state.cfg.idle_secs
        {
            tracing::info!(
                "queue idle for {} s; releasing the card",
                state.cfg.idle_secs
            );
            state.gate.close().await;
        }
    }
    Ok(())
}

/// Asks the gate for the card; its status lines go to the job while it waits.
async fn open_card_for(state: &Shared, job: &Job) -> GateAnswer {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let st = state.clone();
    let id = job.id.clone();
    let pump = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            jobs::set_line(&st, &id, &line).await;
        }
    });
    let answer = state
        .gate
        .open(job, &move |s| {
            let _ = tx.send(s.to_string());
        })
        .await;
    pump.await.ok();
    answer
}

/// A running card job loses the card (a game started): the built-in worker's
/// engine is told to stop, the job goes back in line with `line` and runs
/// again once the card is ours, with the same number of tries left. An HTTP
/// worker hears it from its next heartbeat or progress answer.
async fn put_back(state: &Shared, job: &Job, line: &str) -> Result<()> {
    if job.worker_id.as_deref() == Some(BUILTIN_WORKER) {
        if let Err(e) = state.image.interrupt().await {
            tracing::warn!("interrupt failed: {e}");
        }
    }
    // the try does not count: the job did not fail, the card was taken away
    if let Some(j) = state.db.requeue_job_uncounted(&job.id, line).await? {
        tracing::warn!("job {} back in line: {line}", job.id);
        state.emit(JobEvent::Job(j));
    }
    Ok(())
}

/// A running job fails because of the scheduler (lease gone for good, too long).
async fn fail_running(state: &Shared, job: &Job, error: &str) -> Result<()> {
    tracing::warn!("job {} failed: {error}", job.id);
    let short = artlab_core::ellipsize(error.trim_end_matches(['.', ' ']), 160);
    let line = format!("Failed: {short}. Try again; if it keeps failing, look at the engine log.");
    let done = match &job.worker_id {
        Some(w) => state.db.fail_job(&job.id, w, error, &line, now()).await?,
        None => {
            let mut j = job.clone();
            j.error = Some(error.to_string());
            j.finished_at = Some(now());
            jobs::move_to(state, &mut j, JobStatus::Failed, &line).await?;
            Some(j)
        }
    };
    if let Some(j) = done {
        state.emit(JobEvent::Job(j));
        state.poke();
    }
    Ok(())
}
