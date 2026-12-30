//! `/api/throughput[/<days>]`: the speed leaderboard (`crate::throughput`): every engine's and
//! model's calls and turns over the last `days` (default 7, `0` = all) from the store, plus
//! Exposure Inference's own per-request stats for the vault's `EXPOSURE_INFERENCE_KEY`.
//! Only reads.

use std::sync::Arc;
use std::time::Duration;

use axum::response::Response;
use serde_json::{json, Value};

use super::{err, ok, App};
use crate::throughput;

const DEFAULT_DAYS: i64 = 7;
const EXPOSURE: &str = "https://exposureai.org/api/v1/usage";

/// `GET /api/throughput[/<days>]`.
pub(super) async fn get(app: &Arc<App>, days: Option<&str>) -> Response {
    let days = match days.map(str::parse::<i64>) {
        None => DEFAULT_DAYS,
        Some(Ok(d)) if d >= 0 => d,
        _ => return err(400, "days must be a whole number, 0 for all"),
    };
    let now = chrono::Utc::now().timestamp_millis();
    let since = if days == 0 {
        0
    } else {
        now - days * 86_400_000
    };
    let state = app.cfg().state_dir.clone();
    let db = state.join("femme.db");
    let (turns, calls) =
        match tokio::task::spawn_blocking(move || throughput::read(&db, since)).await {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => return err(500, &e),
            Err(e) => return err(500, &e.to_string()),
        };
    let mut errors = Vec::new();
    let exposure = match exposure(&state, since).await {
        Ok(Some(rows)) => throughput::exposure(&rows),
        Ok(None) => Value::Null,
        Err(e) => {
            errors.push(json!(format!("exposure: {e}")));
            Value::Null
        }
    };
    ok(json!({
        "days": days,
        "updated_at": now,
        "models": throughput::board(&turns, &calls),
        "exposure": exposure,
        "errors": errors,
    }))
}

/// This token's own requests on Exposure Inference since `since` (unix ms); `None` while it does not
/// have the endpoint (404 since 2026-12-30): nothing to show is no error.
async fn exposure(state: &std::path::Path, since: i64) -> Result<Option<Vec<Value>>, String> {
    let key = crate::keys::get(state, "EXPOSURE_INFERENCE_KEY")
        .map_err(|e| e.to_string())?
        .ok_or("no EXPOSURE_INFERENCE_KEY in the vault")?;
    let at = chrono::DateTime::from_timestamp_millis(since)
        .unwrap_or_default()
        .to_rfc3339();
    let r = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("femme")
        .build()
        .unwrap_or_default()
        .get(format!(
            "{EXPOSURE}?since={}&limit=5000",
            at.replace('+', "%2B")
        ))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("{} from Exposure", r.status().as_u16()));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let rows = v["rows"].as_array().or_else(|| v.as_array());
    Ok(Some(rows.cloned().unwrap_or_default()))
}
