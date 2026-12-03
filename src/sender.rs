//! Discord webhook sender: honors X-RateLimit-* headers and 429 responses.
use serde_json::json;
use std::time::Duration;

pub struct Sender {
    agent: ureq::Agent,
    url: String,
    pub max_retries: u32,
    pub backoff_base: Duration,
}

/// blocks[0] goes in `content`, the rest become embed descriptions.
pub fn payload(blocks: &[String]) -> String {
    let mut v = json!({
        "content": blocks[0],
        // Logs must never ping anyone.
        "allowed_mentions": { "parse": [] },
    });
    if blocks.len() > 1 {
        let embeds: Vec<_> = blocks[1..].iter().map(|b| json!({ "description": b })).collect();
        v["embeds"] = json!(embeds);
    }
    v.to_string()
}

/// If the bucket is exhausted (remaining == 0), how long to wait before the next request.
pub fn parse_reset_wait(remaining: Option<&str>, reset_after: Option<&str>) -> Option<Duration> {
    let rem: i64 = remaining?.trim().parse().ok()?;
    if rem > 0 {
        return None;
    }
    let secs: f64 = reset_after?.trim().parse().ok()?;
    if secs.is_finite() && secs > 0.0 {
        Some(Duration::from_secs_f64(secs.min(3600.0)))
    } else {
        None
    }
}

/// Wait time for a 429: JSON body `retry_after` (seconds, float), else Retry-After header, else 1s.
pub fn parse_retry_after(header: Option<&str>, body: &str) -> Duration {
    let from_body = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("retry_after").and_then(|x| x.as_f64()));
    let from_header = header.and_then(|h| h.trim().parse::<f64>().ok());
    let secs = from_body.or(from_header).unwrap_or(1.0);
    Duration::from_secs_f64(secs.clamp(0.0, 3600.0))
}

impl Sender {
    pub fn new(url: &str) -> Self {
        // ureq built with the `native-certs` feature trusts the system certificate store.
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            // Never follow redirects: a redirected POST would leak the webhook URL to the target.
            .redirects(0)
            .user_agent(concat!("discord-log-pipe/", env!("CARGO_PKG_VERSION")))
            .build();
        Sender {
            agent,
            url: url.to_string(),
            max_retries: 5,
            backoff_base: Duration::from_millis(500),
        }
    }

    fn redact(&self, s: String) -> String {
        s.replace(&self.url, "<webhook>")
    }

    /// Send one request, sleeping as the rate limiter demands. Blocks until sent or given up.
    pub fn send(&self, blocks: &[String]) -> Result<(), String> {
        let body = payload(blocks);
        let mut failures = 0u32;
        let mut limited = 0u32;
        loop {
            let res = self
                .agent
                .post(&self.url)
                .set("Content-Type", "application/json")
                .send_string(&body);
            match res {
                Ok(resp) => {
                    if let Some(d) = parse_reset_wait(
                        resp.header("x-ratelimit-remaining"),
                        resp.header("x-ratelimit-reset-after"),
                    ) {
                        std::thread::sleep(d);
                    }
                    return Ok(());
                }
                Err(ureq::Error::Status(429, resp)) => {
                    limited += 1;
                    if limited > 50 {
                        return Err("rate limited too many times, dropping batch".into());
                    }
                    let h = resp.header("retry-after").map(str::to_string);
                    let text = resp.into_string().unwrap_or_default();
                    std::thread::sleep(parse_retry_after(h.as_deref(), &text));
                }
                Err(ureq::Error::Status(code, resp)) if code >= 500 => {
                    failures += 1;
                    if failures > self.max_retries {
                        return Err(format!("discord returned {code}, giving up"));
                    }
                    drop(resp);
                    std::thread::sleep(self.backoff_base * 2u32.pow(failures - 1));
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let text = resp.into_string().unwrap_or_default();
                    return Err(self.redact(format!("discord returned {code}: {text}")));
                }
                Err(e) => {
                    failures += 1;
                    if failures > self.max_retries {
                        return Err(self.redact(format!("request failed: {e}")));
                    }
                    std::thread::sleep(self.backoff_base * 2u32.pow(failures - 1));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_content_only() {
        let p: serde_json::Value = serde_json::from_str(&payload(&["```ansi\nx\n```".into()])).unwrap();
        assert_eq!(p["content"], "```ansi\nx\n```");
        assert!(p.get("embeds").is_none());
        assert_eq!(p["allowed_mentions"]["parse"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn payload_with_embeds() {
        let p: serde_json::Value = serde_json::from_str(&payload(&["a".into(), "b".into(), "c".into()])).unwrap();
        assert_eq!(p["embeds"][0]["description"], "b");
        assert_eq!(p["embeds"][1]["description"], "c");
    }

    #[test]
    fn reset_wait() {
        assert_eq!(parse_reset_wait(Some("0"), Some("1.5")), Some(Duration::from_millis(1500)));
        assert_eq!(parse_reset_wait(Some("3"), Some("1.5")), None);
        assert_eq!(parse_reset_wait(None, Some("1.5")), None);
        assert_eq!(parse_reset_wait(Some("0"), None), None);
        assert_eq!(parse_reset_wait(Some("0"), Some("nan")), None);
    }

    #[test]
    fn retry_after_sources() {
        assert_eq!(parse_retry_after(None, r#"{"retry_after": 0.25, "global": false}"#), Duration::from_millis(250));
        assert_eq!(parse_retry_after(Some("3"), "not json"), Duration::from_secs(3));
        assert_eq!(parse_retry_after(None, ""), Duration::from_secs(1));
    }
}
