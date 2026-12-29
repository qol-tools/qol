use anyhow::Context;
use qol_runtime::local_http::Method;
use qol_runtime::Refusal;
use serde::Deserialize;
use std::time::Duration;

use super::super::data::{exchange, request_json, REQUEST_TIMEOUT};
use super::model::UpdatesSnapshot;

const LIST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct ActionResponse {
    success: bool,
    message: String,
}

pub(super) fn load() -> anyhow::Result<UpdatesSnapshot> {
    let route = qol_conventions::api_routes::core_query(qol_conventions::core_queries::UPDATES);
    request_json(Method::Get, &route, None, REQUEST_TIMEOUT)
}

pub(super) fn load_builds() -> anyhow::Result<Vec<qol_conventions::pr_try::ListedBuild>> {
    request_json(
        Method::Get,
        &qol_conventions::api_routes::core_query(qol_conventions::pr_try::BUILDS_QUERY),
        None,
        LIST_TIMEOUT,
    )
}

pub(in super::super) fn action(name: &str, body: Option<&str>) -> anyhow::Result<()> {
    let route = qol_conventions::api_routes::core_action(name);
    let (status, answer) = exchange(Method::Post, &route, body, REQUEST_TIMEOUT)?;
    outcome(status, &answer)
}

fn outcome(status: u16, body: &str) -> anyhow::Result<()> {
    let response: ActionResponse = serde_json::from_str(body)
        .with_context(|| format!("qol-tray answered {status}: {}", body.trim()))?;
    if response.success {
        return Ok(());
    }
    Err(Refusal::new(response.message).into())
}

#[cfg(test)]
mod tests {
    use super::outcome;
    use qol_runtime::could_not;

    #[test]
    fn only_the_tray_message_reaches_the_failure() {
        let cases = [
            (
                r#"{"success":false,"message":"qol-tray is up to date"}"#,
                "Could not update. qol-tray is up to date.",
            ),
            (
                "An update is already running",
                "Could not update. Try again.",
            ),
            ("", "Could not update. Try again."),
        ];
        for (body, text) in cases {
            let error = outcome(409, body).unwrap_err();
            assert_eq!(could_not("update").caused_by(&error).to_string(), text);
        }
        assert!(outcome(200, r#"{"success":true,"message":"Update started"}"#).is_ok());
    }
}
