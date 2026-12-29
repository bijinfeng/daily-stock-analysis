//! Cooperative job queue with cancellation tokens, retries, progress and in-memory status.

use std::collections::BTreeMap;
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
        let progress = Arc::new(Mutex::new(0.0));
        let max_attempts = attempts.max(1);
        for attempt in 1..=max_attempts {
            if token.is_cancelled() {
                self.set_state(id, JobState::Cancelled, "cancelled by user".into());
                return Err(JobError::Cancelled(id.into()));
            }
            self.set_attempt(id, attempt);
            self.set_state(id, JobState::Running, format!("attempt {attempt}/{max_attempts}"));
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
                    self.set_state(id, JobState::TimedOut, "execution timed out".into());
                    return Err(JobError::Timeout(id.into()));
                }
                result = runner(ctx.clone(), attempt) => result,
            };
            match result {
                Ok(()) => {
                    ctx.set_progress(1.0);
                    let snapshot = self.finish(id, JobState::Succeeded, "completed".into(), &progress);
                    return Ok(snapshot);
                }
                Err(message) if attempt == max_attempts => {
                    self.set_state(id, JobState::Failed, message.clone());
                    return Err(JobError::Runner(message));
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
            job.state = state;
            job.message = message;
        }
    }

    fn set_attempt(&self, id: &str, attempt: u32) {
        if let Some(job) = self.jobs.lock().unwrap().get_mut(id) {
            job.attempts = attempt;
        }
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
        job.state = state;
        job.message = message;
        job.progress = value;
        job.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

