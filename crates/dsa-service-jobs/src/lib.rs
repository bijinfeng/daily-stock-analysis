//! Cooperative job queue with cancellation tokens, retries, progress and in-memory status.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub id: String,
    pub kind: String,
    pub state: JobState,
    pub attempts: u32,
    pub progress: f32,
    pub message: String,
    pub payload: Value,
}

#[derive(Clone)]
pub struct JobContext {
    token: CancellationToken,
    progress: Arc<Mutex<f32>>,
}

impl JobContext {
    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub fn set_progress(&self, value: f32) {
        if let Ok(mut progress) = self.progress.lock() {
            *progress = value.clamp(0.0, 1.0);
        }
    }

    pub async fn cancelled(&self) {
        self.token.cancelled().await;
    }
}

#[derive(Clone, Default)]
pub struct JobQueue {
    jobs: Arc<Mutex<BTreeMap<String, JobSnapshot>>>,
    tokens: Arc<Mutex<BTreeMap<String, CancellationToken>>>,
    // Ownership spans retries, including their briefly queued state.
    claimed: Arc<Mutex<BTreeSet<String>>>,
}

struct RunGuard {
    queue: JobQueue,
    id: String,
    token: CancellationToken,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        // Also runs when the caller drops/aborts the future or the runner panics.
        if self
            .queue
            .get(&self.id)
            .is_some_and(|job| !is_terminal(&job.state))
        {
            self.token.cancel();
        }
        self.queue
            .set_state(&self.id, JobState::Failed, "execution interrupted".into());
        self.queue.claimed.lock().unwrap().remove(&self.id);
    }
}

fn is_terminal(state: &JobState) -> bool {
    !matches!(state, JobState::Queued | JobState::Running)
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("job {0} not found")]
    NotFound(String),
    #[error("job {0} exceeded timeout")]
    Timeout(String),
    #[error("job {0} was cancelled")]
    Cancelled(String),
    #[error("job runner failed: {0}")]
    Runner(String),
    #[error("job {0} is already claimed or terminal")]
    NotRunnable(String),
}

impl JobQueue {
    pub fn enqueue(&self, kind: impl Into<String>, payload: Value) -> String {
        let id = Uuid::new_v4().to_string();
        let snapshot = JobSnapshot {
            id: id.clone(),
            kind: kind.into(),
            state: JobState::Queued,
            attempts: 0,
            progress: 0.0,
            message: String::new(),
            payload,
        };
        self.jobs.lock().unwrap().insert(id.clone(), snapshot);
        self.tokens
            .lock()
            .unwrap()
            .insert(id.clone(), CancellationToken::new());
        id
    }

    pub fn get(&self, id: &str) -> Option<JobSnapshot> {
        self.jobs.lock().unwrap().get(id).cloned()
    }

    pub fn list(&self) -> Vec<JobSnapshot> {
        self.jobs.lock().unwrap().values().cloned().collect()
    }

    pub fn cancel(&self, id: &str) -> Result<(), JobError> {
        let token = self
            .tokens
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| JobError::NotFound(id.into()))?;
        token.cancel();
        if let Some(job) = self.jobs.lock().unwrap().get_mut(id) {
            if matches!(job.state, JobState::Queued | JobState::Running) {
                job.state = JobState::Cancelled;
                job.message = "cancelled by user".into();
            }
        }
        Ok(())
    }

    /// Runs a job with bounded retries and a wall-clock timeout.
    pub async fn run<F>(
        &self,
        id: &str,
        attempts: u32,
        timeout: Duration,
        runner: F,
    ) -> Result<JobSnapshot, JobError>
    where
        F: Fn(JobContext, u32) -> BoxFuture<Result<(), String>> + Send + Sync + 'static,
    {
        let token = self
            .tokens
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| JobError::NotFound(id.into()))?;
        let _guard = {
            let mut claimed = self.claimed.lock().unwrap();
            let jobs = self.jobs.lock().unwrap();
            let job = jobs.get(id).ok_or_else(|| JobError::NotFound(id.into()))?;
            if claimed.contains(id) {
                return Err(JobError::NotRunnable(id.into()));
            }
            match job.state {
                JobState::Cancelled => return Err(JobError::Cancelled(id.into())),
                JobState::TimedOut => return Err(JobError::Timeout(id.into())),
                JobState::Succeeded | JobState::Failed => {
                    return Err(JobError::NotRunnable(id.into()));
                }
                _ => {}
            }
            claimed.insert(id.to_owned());
            RunGuard {
                queue: self.clone(),
                id: id.to_owned(),
                token: token.clone(),
            }
        };
        let progress = Arc::new(Mutex::new(0.0));
        let max_attempts = attempts.max(1);
        for attempt in 1..=max_attempts {
            if token.is_cancelled() {
                self.set_state(id, JobState::Cancelled, "cancelled by user".into());
                return Err(JobError::Cancelled(id.into()));
            }
            if !self.set_attempt(id, attempt) {
                return Self::outcome(self.get(id).expect("claimed job exists"));
            }
            self.set_state(
                id,
                JobState::Running,
                format!("attempt {attempt}/{max_attempts}"),
            );
            let ctx = JobContext {
                token: token.clone(),
                progress: progress.clone(),
            };
            let result = tokio::select! {
                _ = token.cancelled() => {
                    self.set_state(id, JobState::Cancelled, "cancelled by user".into());
                    return Err(JobError::Cancelled(id.into()));
                }
                _ = tokio::time::sleep(timeout) => {
                    token.cancel();
                    let snapshot = self.finish(id, JobState::TimedOut, "execution timed out".into(), &progress);
                    return Self::outcome(snapshot);
                }
                result = runner(ctx.clone(), attempt) => result,
            };
            match result {
                Ok(()) => {
                    ctx.set_progress(1.0);
                    let snapshot =
                        self.finish(id, JobState::Succeeded, "completed".into(), &progress);
                    return Self::outcome(snapshot);
                }
                Err(message) if attempt == max_attempts => {
                    let snapshot = self.finish(id, JobState::Failed, message, &progress);
                    return Self::outcome(snapshot);
                }
                Err(message) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    self.set_state(id, JobState::Queued, format!("retrying after: {message}"));
                }
            }
        }
        Err(JobError::Runner("no attempts executed".into()))
    }

    fn set_state(&self, id: &str, state: JobState, message: String) {
        if let Some(job) = self.jobs.lock().unwrap().get_mut(id) {
            if !is_terminal(&job.state) {
                job.state = state;
                job.message = message;
            }
        }
    }

    fn outcome(snapshot: JobSnapshot) -> Result<JobSnapshot, JobError> {
        match snapshot.state {
            JobState::Succeeded => Ok(snapshot),
            JobState::Cancelled => Err(JobError::Cancelled(snapshot.id)),
            JobState::TimedOut => Err(JobError::Timeout(snapshot.id)),
            _ => Err(JobError::Runner(snapshot.message)),
        }
    }

    fn set_attempt(&self, id: &str, attempt: u32) -> bool {
        if let Some(job) = self.jobs.lock().unwrap().get_mut(id) {
            if !is_terminal(&job.state) {
                job.attempts = attempt;
                return true;
            }
        }
        false
    }

    /// Fail infrastructure work without rewriting a terminal outcome that won
    /// earlier (for example user cancellation before dispatch).
    pub fn fail(&self, id: &str, message: impl Into<String>) -> Result<JobSnapshot, JobError> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs
            .get_mut(id)
            .ok_or_else(|| JobError::NotFound(id.into()))?;
        if !is_terminal(&job.state) {
            job.state = JobState::Failed;
            job.message = message.into();
        }
        Ok(job.clone())
    }

    fn finish(
        &self,
        id: &str,
        state: JobState,
        message: String,
        progress: &Arc<Mutex<f32>>,
    ) -> JobSnapshot {
        let value = *progress.lock().unwrap();
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.get_mut(id).expect("job exists");
        if !is_terminal(&job.state) {
            job.state = state;
            job.message = message;
            job.progress = value;
        }
        job.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_attempt_metadata_is_immutable() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        queue.set_attempt(&id, 1);
        queue.cancel(&id).unwrap();
        let before = queue.get(&id).unwrap();
        // Models cancellation between the token check and entering the retry.
        queue.set_attempt(&id, 2);
        assert_eq!(queue.get(&id).unwrap().attempts, before.attempts);
    }

    #[tokio::test]
    async fn terminal_jobs_never_execute_again() {
        for end in [
            JobState::Succeeded,
            JobState::Failed,
            JobState::TimedOut,
            JobState::Cancelled,
        ] {
            let queue = JobQueue::default();
            let id = queue.enqueue("probe", serde_json::json!({}));
            if end == JobState::Cancelled {
                queue.cancel(&id).unwrap();
            } else {
                let expected = end.clone();
                let _ = queue
                    .run(&id, 1, Duration::from_millis(5), move |_, _| {
                        let expected = expected.clone();
                        Box::pin(async move {
                            match expected {
                                JobState::Failed => Err("business error".into()),
                                JobState::TimedOut => std::future::pending().await,
                                _ => Ok(()),
                            }
                        })
                    })
                    .await;
            }
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = calls.clone();
            let result = queue
                .run(&id, 1, Duration::from_secs(1), move |_, _| {
                    observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Box::pin(async { Ok(()) })
                })
                .await;
            assert!(result.is_err(), "terminal {end:?} must reject a second run");
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert_eq!(queue.get(&id).unwrap().state, end);
        }
    }

    #[tokio::test]
    async fn pre_dispatch_cancellation_keeps_its_error_mapping() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        queue.cancel(&id).unwrap();
        let result = queue
            .run(&id, 1, Duration::from_secs(1), |_, _| {
                panic!("cancelled job must not dispatch")
            })
            .await;
        assert!(matches!(result, Err(JobError::Cancelled(_))));
    }

    #[tokio::test]
    async fn concurrent_run_has_only_one_owner() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let started = Arc::new(tokio::sync::Notify::new());
        let first = tokio::spawn({
            let queue = queue.clone();
            let id = id.clone();
            let started = started.clone();
            async move {
                queue
                    .run(&id, 1, Duration::from_secs(5), move |_, _| {
                        started.notify_one();
                        Box::pin(std::future::pending())
                    })
                    .await
            }
        });
        started.notified().await;
        let result = queue
            .run(&id, 1, Duration::from_secs(1), |_, _| {
                Box::pin(async { Ok(()) })
            })
            .await;
        first.abort();
        let _ = first.await;
        assert!(
            result.is_err(),
            "another owner must not dispatch an active job"
        );
    }

    #[tokio::test]
    async fn abort_or_panic_marks_execution_interrupted() {
        for panic in [false, true] {
            let queue = JobQueue::default();
            let id = queue.enqueue("probe", serde_json::json!({}));
            let started = Arc::new(tokio::sync::Notify::new());
            let handle = tokio::spawn({
                let queue = queue.clone();
                let id = id.clone();
                let started = started.clone();
                async move {
                    queue
                        .run(&id, 1, Duration::from_secs(5), move |_, _| {
                            started.notify_one();
                            Box::pin(async move {
                                assert!(!panic, "executor panic");
                                std::future::pending().await
                            })
                        })
                        .await
                }
            });
            started.notified().await;
            if !panic {
                handle.abort();
            }
            assert!(handle.await.is_err());
            assert_eq!(queue.get(&id).unwrap().state, JobState::Failed);
        }
    }

    #[tokio::test]
    async fn interrupted_runner_signals_cooperative_children() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let captured = Arc::new(Mutex::new(None));
        let started = Arc::new(tokio::sync::Notify::new());
        let handle = tokio::spawn({
            let queue = queue.clone();
            let id = id.clone();
            let captured = captured.clone();
            let started = started.clone();
            async move {
                queue
                    .run(&id, 1, Duration::from_secs(5), move |ctx, _| {
                        *captured.lock().unwrap() = Some(ctx);
                        started.notify_one();
                        Box::pin(std::future::pending())
                    })
                    .await
            }
        });
        started.notified().await;
        handle.abort();
        let _ = handle.await;
        assert_eq!(queue.get(&id).unwrap().state, JobState::Failed);
        assert!(captured.lock().unwrap().as_ref().unwrap().is_cancelled());
    }

    #[tokio::test]
    async fn cancellation_inside_successful_runner_wins() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let cancel_queue = queue.clone();
        let cancel_id = id.clone();
        let result = queue
            .run(&id, 1, Duration::from_secs(1), move |_, _| {
                cancel_queue.cancel(&cancel_id).unwrap();
                Box::pin(async { Ok(()) })
            })
            .await;
        assert!(matches!(result, Err(JobError::Cancelled(_))));
        assert_eq!(queue.get(&id).unwrap().state, JobState::Cancelled);
    }

    #[tokio::test]
    async fn cancellation_during_retry_never_reopens_a_job() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let cancel_queue = queue.clone();
        let cancel_id = id.clone();
        let result = queue
            .run(&id, 2, Duration::from_secs(1), move |_, attempt| {
                assert_eq!(attempt, 1);
                cancel_queue.cancel(&cancel_id).unwrap();
                Box::pin(async { Err("retryable".into()) })
            })
            .await;
        assert!(matches!(result, Err(JobError::Cancelled(_))));
        assert_eq!(queue.get(&id).unwrap().state, JobState::Cancelled);
        assert_eq!(queue.get(&id).unwrap().attempts, 1);
    }

    #[tokio::test]
    async fn retry_backoff_retains_claim_and_cancelled_attempt_count() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let first_attempt = Arc::new(tokio::sync::Notify::new());
        let owner = tokio::spawn({
            let queue = queue.clone();
            let id = id.clone();
            let first_attempt = first_attempt.clone();
            async move {
                queue
                    .run(&id, 2, Duration::from_secs(1), move |_, attempt| {
                        assert_eq!(attempt, 1, "cancellation must prevent retry dispatch");
                        first_attempt.notify_one();
                        Box::pin(async { Err("retry".into()) })
                    })
                    .await
            }
        });
        first_attempt.notified().await;
        assert!(matches!(
            queue
                .run(&id, 1, Duration::from_secs(1), |_, _| panic!(
                    "second owner during backoff"
                ))
                .await,
            Err(JobError::NotRunnable(_))
        ));
        queue.cancel(&id).unwrap();
        assert!(matches!(owner.await.unwrap(), Err(JobError::Cancelled(_))));
        assert_eq!(queue.get(&id).unwrap().attempts, 1);
    }

    #[tokio::test]
    async fn retries_until_success() {
        let queue = JobQueue::default();
        let id = queue.enqueue("probe", serde_json::json!({}));
        let snapshot = queue
            .run(&id, 3, Duration::from_secs(1), |_ctx, attempt| {
                Box::pin(async move {
                    if attempt < 3 {
                        Err("not yet".into())
                    } else {
                        Ok(())
                    }
                })
            })
            .await
            .unwrap();
        assert_eq!(snapshot.state, JobState::Succeeded);
        assert_eq!(snapshot.attempts, 3);
        assert_eq!(snapshot.progress, 1.0);
    }

    #[tokio::test]
    async fn honours_timeout() {
        let queue = JobQueue::default();
        let id = queue.enqueue("slow", serde_json::json!({}));
        let result = queue
            .run(&id, 1, Duration::from_millis(10), |_ctx, _| {
                Box::pin(async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Ok(())
                })
            })
            .await;
        assert!(matches!(result, Err(JobError::Timeout(_))));
    }

    #[tokio::test]
    async fn cancellation_stops_running_job() {
        let queue = JobQueue::default();
        let id = queue.enqueue("long", serde_json::json!({}));
        let handle = tokio::spawn({
            let queue = queue.clone();
            let id = id.clone();
            async move {
                queue
                    .run(&id, 1, Duration::from_secs(5), |_ctx, _| {
                        Box::pin(async {
                            tokio::time::sleep(Duration::from_secs(4)).await;
                            Ok(())
                        })
                    })
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        queue.cancel(&id).unwrap();
        assert!(matches!(handle.await.unwrap(), Err(JobError::Cancelled(_))));
    }
}
