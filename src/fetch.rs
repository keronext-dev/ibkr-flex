use crate::Result;
use chrono::NaiveDate;
use std::time::Duration;

const BASE: &str = "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService";
const THROTTLE_RETRY_DELAY: Duration = Duration::from_secs(60);
const TEMPORARY_RETRY_DELAY: Duration = Duration::from_secs(5);
const THROTTLE_RETRY_ATTEMPTS: usize = 2;

pub async fn download_report(
    token: &str,
    query_id: &str,
    date_start: NaiveDate,
    date_end: NaiveDate,
) -> Result<String> {
    let client = reqwest::Client::builder()
        .user_agent("ibkr-flex-cli/0.1")
        .build()
        .map_err(|error| error.to_string())?;
    let from = date_start.format("%Y%m%d").to_string();
    let to = date_end.format("%Y%m%d").to_string();
    let reference = send_request_with_throttle_retry(&client, token, query_id, &from, &to).await?;

    for _ in 0..5 {
        let report = client
            .get(format!("{BASE}/GetStatement"))
            .query(&[("t", token), ("q", &reference), ("v", "3")])
            .send()
            .await
            .map_err(|error| error.to_string())?
            .text()
            .await
            .map_err(|error| error.to_string())?;
        if !report.trim_start().starts_with('<') {
            return Ok(report);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    Err("IBKR n'a pas généré le rapport dans le délai imparti.".to_owned())
}

async fn send_request_with_throttle_retry(
    client: &reqwest::Client,
    token: &str,
    query_id: &str,
    from: &str,
    to: &str,
) -> Result<String> {
    for attempt in 0..=THROTTLE_RETRY_ATTEMPTS {
        let response = client
            .get(format!("{BASE}/SendRequest"))
            .query(&[
                ("t", token),
                ("q", query_id),
                ("v", "3"),
                ("fd", from),
                ("td", to),
            ])
            .send()
            .await
            .map_err(|error| error.to_string())?
            .text()
            .await
            .map_err(|error| error.to_string())?;
        if let Some(reference) = xml(&response, "ReferenceCode")
            .filter(|_| response.contains("<Status>Success</Status>"))
        {
            return Ok(reference.to_owned());
        }
        let error_code = xml(&response, "ErrorCode");
        if error_code.is_some_and(is_temporary_error) && attempt < THROTTLE_RETRY_ATTEMPTS {
            let delay = if error_code == Some("1018") {
                THROTTLE_RETRY_DELAY
            } else {
                TEMPORARY_RETRY_DELAY
            };
            println!(
                "IBKR est temporairement indisponible ; nouvelle tentative dans {} secondes…",
                delay.as_secs()
            );
            tokio::time::sleep(delay).await;
            continue;
        }
        return Err(format!(
            "IBKR SendRequest : {}",
            xml(&response, "ErrorMessage").unwrap_or("réponse invalide")
        ));
    }
    unreachable!("retry loop always returns")
}

/// Retries only Flex V3 errors that IBKR explicitly marks as transient. Token,
/// query, account and IP errors must be corrected by the user instead.
fn is_temporary_error(code: &str) -> bool {
    matches!(
        code,
        "1001" | "1004" | "1005" | "1006" | "1007" | "1008" | "1009" | "1018" | "1019" | "1021"
    )
}

fn xml<'a>(value: &'a str, element: &str) -> Option<&'a str> {
    value
        .split_once(&format!("<{element}>"))?
        .1
        .split_once(&format!("</{element}>"))
        .map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_documented_temporary_ibkr_errors() {
        for code in [
            "1001", "1004", "1005", "1006", "1007", "1008", "1009", "1018", "1019", "1021",
        ] {
            assert!(is_temporary_error(code), "{code} must be retried");
        }
        for code in [
            "1003", "1010", "1011", "1012", "1013", "1014", "1015", "1016", "1017", "1020",
        ] {
            assert!(!is_temporary_error(code), "{code} must not be retried");
        }
    }
}
