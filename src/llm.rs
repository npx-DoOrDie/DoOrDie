//! OpenAI-compatible chat completions.

use crate::util::one_line;
use serde_json::{Value, json};
use std::time::Duration;
use ureq::Timeout;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Used when the user names no other API. The model belongs to it and fits no other one.
pub const DEFAULT_URL: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_MODEL: &str = "openrouter/free";
/// Where the user gets a key for it.
pub const DEFAULT_KEYS: &str = "https://openrouter.ai/keys";

pub fn http() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    #[cfg(any(windows, target_vendor = "apple"))]
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier);
    #[cfg(not(any(windows, target_vendor = "apple")))]
    let tls = {
        // Deprecated for lack of post-quantum key exchange; the alternative, AWS-LC, needs CMake
        // and makes the binary much larger.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        TlsConfig::builder().provider(TlsProvider::Rustls).root_certs(RootCerts::WebPki)
    };
    ureq::Agent::config_builder()
        .tls_config(tls.build())
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(30)))
        .user_agent(format!("doordie/{VERSION}"))
        .build()
        .into()
}

#[derive(Clone)]
pub struct Llm {
    pub http: ureq::Agent,
    pub base_url: String,
    pub key: String,
    pub timeout: Duration,
}

pub enum Failure {
    /// Worth another try, after the given delay if the server named one.
    Retry(String, Option<Duration>),
    /// There was no connection. A run waits for it to come back.
    Offline(String),
    /// The conversation does not fit the model.
    TooLong(String),
    Fatal(String),
    /// The API refused the request with this status; the same request won't do better later.
    Refused(u16, String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (Self::Retry(text, _)
        | Self::Offline(text)
        | Self::TooLong(text)
        | Self::Fatal(text)
        | Self::Refused(_, text)) = self;
        f.write_str(text)
    }
}

#[derive(Default, Debug)]
pub struct Reply {
    pub message: Value,
    pub finish: String,
    pub input: u64,
    pub output: u64,
    pub cost: f64,
}

impl Llm {
    pub fn chat(&self, body: &Value) -> Result<Reply, Failure> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut request = self
            .http
            .post(&url)
            .config()
            .timeout_global(Some(self.timeout))
            .build()
            .header("Content-Type", "application/json");
        if !self.key.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", self.key));
        }
        let retry = |error: ureq::Error| Failure::Retry(format!("{url}: {error}"), None);
        let mut response = match request.send(body.to_string()) {
            Err(ureq::Error::BadUri(e)) => {
                return Err(Failure::Fatal(format!("OPENAI_BASE_URL: {e}")));
            }
            Err(error @ ureq::Error::Timeout(Timeout::Resolve | Timeout::Connect))
            | Err(error @ (ureq::Error::HostNotFound | ureq::Error::ConnectionFailed))
            | Err(error @ (ureq::Error::Io(_) | ureq::Error::Tls(_))) => {
                return Err(Failure::Offline(format!("{url}: {error}")));
            }
            other => other.map_err(retry)?,
        };
        let status = response.status().as_u16();
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map(Duration::from_secs);
        let body = response.body_mut().with_config().limit(64 << 20);
        let body = body.lossy_utf8(true).read_to_string().map_err(retry)?;
        parse(status, wait, &body)
    }
}

fn parse(status: u16, wait: Option<Duration>, body: &str) -> Result<Reply, Failure> {
    let json: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
    let choice = &json["choices"][0];
    // Gateways also report upstream failures inside a 200 response.
    let error = [&json["error"], &choice["error"]].into_iter().find(|error| !error.is_null());
    if status >= 400 || error.is_some() || !choice["message"].is_object() {
        let code =
            error.and_then(|error| error["code"].as_u64()).map_or(status, |code| code as u16);
        let detail = error.map_or(body.to_string(), |error| match error["message"].as_str() {
            Some(message) => {
                format!("{message} {}", error["metadata"]["raw"].as_str().unwrap_or(""))
            }
            None => error.to_string(),
        });
        let detail = format!("model API error {code}: {}", one_line(&detail, 600));
        let lower = detail.to_lowercase();
        let too_long = matches!(code, 400 | 413 | 422)
            && ["context", "too long", "too large", "maximum", "max_tokens"]
                .iter()
                .any(|hint| lower.contains(hint))
            && ["token", "length", "long", "large"].iter().any(|hint| lower.contains(hint));
        return Err(if too_long {
            Failure::TooLong(detail)
        } else if matches!(code, 400..=407 | 410..=424 | 426..=428) {
            Failure::Refused(code, detail)
        } else {
            Failure::Retry(detail, wait)
        });
    }
    let mut message = choice["message"].clone();
    // The rest is sent back as received: providers keep their reasoning state in extra fields.
    if let Some(map) = message.as_object_mut() {
        map.retain(|key, value| {
            key == "content" || !(value.is_null() || value.as_array().is_some_and(Vec::is_empty))
        });
        map.insert("role".into(), json!("assistant"));
    }
    let usage = &json["usage"];
    Ok(Reply {
        message,
        finish: choice["finish_reason"].as_str().unwrap_or("").to_string(),
        input: usage["prompt_tokens"].as_u64().unwrap_or(0),
        output: usage["completion_tokens"].as_u64().unwrap_or(0),
        cost: usage["cost"].as_f64().unwrap_or(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_provider_fields() {
        let reply = parse(
            200,
            None,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"hi","refusal":null,"tool_calls":[],"reasoning_details":[{"a":1}]}}],"usage":{"prompt_tokens":3,"completion_tokens":2,"cost":0.5}}"#,
        );
        let reply = reply.unwrap_or_else(|_| panic!("parse failed"));
        assert_eq!(
            reply.message,
            json!({"role": "assistant", "content": "hi", "reasoning_details": [{"a": 1}]})
        );
        assert_eq!((reply.input, reply.output, reply.cost), (3, 2, 0.5));
    }

    #[test]
    fn classifies_failures() {
        let kind = |status, body| match parse(status, None, body) {
            Ok(_) => "ok",
            Err(Failure::Retry(..)) => "retry",
            Err(Failure::TooLong(_)) => "long",
            Err(Failure::Refused(..)) => "refused",
            Err(_) => "other",
        };
        assert_eq!(kind(401, "{}"), "refused");
        assert_eq!(kind(402, r#"{"error":{"message":"no credits"}}"#), "refused");
        assert_eq!(kind(429, "{}"), "retry");
        assert_eq!(kind(502, "<html>"), "retry");
        assert_eq!(kind(200, ""), "retry");
        assert_eq!(kind(200, r#"{"error":{"code":503,"message":"x"}}"#), "retry");
        let long = r#"{"error":{"message":"maximum context length is 10 tokens"}}"#;
        assert_eq!(kind(400, long), "long");
    }
}
