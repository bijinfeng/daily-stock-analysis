//! Trusted Bot facade over the existing analysis admission and supervisor.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BotAnalysisOrigin {
    pub platform: String,
    pub user_id: String,
    pub chat_id: String,
    pub chat_type: String,
    pub message_id: String,
}

enum Observation {
    Pending,
    Claimed,
    Terminal(Value),
}

impl PortfolioAnalysisJobs {
    /// A single-stock, trusted in-process submission; HTTP clients cannot inject
    /// routing metadata. Uses the exact parser/admission/executor used by HTTP.
    pub fn submit_bot_analysis(
        &self,
        symbol: &str,
        origin: BotAnalysisOrigin,
        registry: Option<LlmRegistry>,
    ) -> Result<(StatusCode, Value), ApiError> {
        if origin.platform.trim().is_empty()
            || origin.user_id.trim().is_empty()
            || origin.chat_id.trim().is_empty()
        {
            return Err(ApiError::unprocessable(
                "bot analysis requires platform, user and chat identity",
            ));
        }
        let request = parse_analyze_body(&Bytes::from(
            json!({
                "stock_code": symbol, "async_mode": true, "report_type": "simple"
            })
            .to_string(),
        ))?;
        if request.codes.len() != 1 || !request.rejected.is_empty() {
            return Err(ApiError::unprocessable(
                "bot analysis requires exactly one valid symbol",
            ));
        }
        self.submit_analysis_with_origin(request, registry, Some(&origin))
    }

    /// Recover outstanding Bot deliveries after supervisor startup recovery.
    /// No execution is replayed. Claims remain durable across adapter restarts.
    pub fn pending_bot_deliveries(&self) -> Result<Vec<(String, BotAnalysisOrigin)>, ApiError> {
        self.reconcile_pending()?;
        let conn = self
            .service
            .database()
            .connection()
            .map_err(storage_error)?;
        let mut stmt = conn
            .prepare(
                "SELECT id, json_extract(payload, '$.bot_origin') FROM dsa_jobs \
             WHERE kind = 'analysis' AND json_type(payload, '$.bot_origin') = 'object' \
             AND COALESCE(json_extract(payload, '$.bot_terminal_claimed'), 0) = 0",
            )
            .map_err(storage_error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage_error)?;
        rows.map(|row| {
            let (id, raw) = row.map_err(storage_error)?;
            Ok((id, serde_json::from_str(&raw).map_err(storage_error)?))
        })
        .collect()
    }

    fn observe_bot_terminal(
        &self,
        id: &str,
        origin: &BotAnalysisOrigin,
    ) -> Result<Observation, ApiError> {
        self.snapshot(|| {
            let (_, state, mut payload) = load_job(self.service.database(), id)?
                .ok_or_else(|| ApiError::not_found("bot analysis task not found"))?;
            if payload["bot_origin"] != serde_json::to_value(origin).map_err(storage_error)? {
                return Err(ApiError::unprocessable("bot task origin does not match"));
            }
            if matches!(state.as_str(), "pending" | "running") {
                return Ok((Observation::Pending, vec![id.to_owned()]));
            }
            let conn = self.service.database().connection().map_err(storage_error)?;
            // Claim BEFORE transport I/O: at-most-once send attempt, not an
            // exactly-once receipt guarantee across a crash or network failure.
            let changed = conn.execute(
                "UPDATE dsa_jobs SET payload = json_set(payload, '$.bot_terminal_claimed', json('true')) \
                 WHERE id = ?1 AND kind = 'analysis' AND state NOT IN ('pending', 'running') \
                 AND COALESCE(json_extract(payload, '$.bot_terminal_claimed'), 0) = 0",
                [id],
            ).map_err(storage_error)?;
            if changed == 0 {
                let claimed: bool = conn.query_row(
                    "SELECT COALESCE(json_extract(payload, '$.bot_terminal_claimed'), 0) = 1 FROM dsa_jobs WHERE id = ?1",
                    [id], |row| row.get(0),
                ).map_err(storage_error)?;
                return if claimed { Ok((Observation::Claimed, vec![])) }
                    else { Err(storage_error("bot terminal claim was not persisted")) };
            }
            let claimed: bool = conn.query_row(
                "SELECT COALESCE(json_extract(payload, '$.bot_terminal_claimed'), 0) = 1 FROM dsa_jobs WHERE id = ?1",
                [id], |row| row.get(0),
            ).map_err(storage_error)?;
            if !claimed { return Err(storage_error("bot terminal claim was not persisted")); }
            payload["task_id"] = json!(id);
            payload["status"] = json!(job_status(&state));
            Ok((Observation::Terminal(payload), vec![]))
        })
    }

    /// Non-consuming observation. Delivery owners may cancel this future or
    /// decide their platform is unavailable without losing notification rights.
    pub async fn wait_bot_terminal_ready(
        &self,
        id: &str,
        origin: &BotAnalysisOrigin,
    ) -> Result<Value, ApiError> {
        let mut receiver = self.subscribe();
        loop {
            let (_, state, mut payload) = self
                .read_task(id)?
                .ok_or_else(|| ApiError::not_found("bot analysis task not found"))?;
            if payload["bot_origin"] != serde_json::to_value(origin).map_err(storage_error)? {
                return Err(ApiError::unprocessable("bot task origin does not match"));
            }
            if !matches!(state.as_str(), "pending" | "running") {
                payload["task_id"] = json!(id);
                payload["status"] = json!(job_status(&state));
                return Ok(payload);
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), receiver.recv()).await;
        }
    }

    /// Acquire only when the original platform is eligible and a send attempt
    /// will immediately follow. Competing delivery owners get None.
    pub fn claim_bot_terminal(
        &self,
        id: &str,
        origin: &BotAnalysisOrigin,
    ) -> Result<Option<Value>, ApiError> {
        match self.observe_bot_terminal(id, origin)? {
            Observation::Terminal(payload) => Ok(Some(payload)),
            Observation::Pending | Observation::Claimed => Ok(None),
        }
    }

    /// Subscribe before reading to cover instant completion; always re-read
    /// durable state after wakeup, lag, or timer. Only one observer can claim.
    pub async fn wait_bot_terminal(
        &self,
        id: &str,
        origin: &BotAnalysisOrigin,
    ) -> Result<Option<Value>, ApiError> {
        let mut receiver = self.subscribe();
        loop {
            match self.observe_bot_terminal(id, origin) {
                Ok(Observation::Terminal(payload)) => return Ok(Some(payload)),
                Ok(Observation::Claimed) => return Ok(None),
                Ok(Observation::Pending) => {}
                // Callers may retry a storage/reconciliation error; a fresh
                // subscription always starts with another durable read.
                Err(error) => return Err(error),
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), receiver.recv()).await;
        }
    }
}
