//! A task that is nothing but an address: the text there is the task.

use crate::util::{Res, ctx};
use std::io::Read;
use std::time::Duration;

/// Linux passes at most 128 KiB as one argument, which is how a task gets into the container.
const MAX: u64 = 100 << 10;
const TIMEOUT: Duration = Duration::from_secs(60);

/// The address, if `task` is one. `https://` may be missing in front of `host.name/path`.
pub fn address(task: &str) -> Option<String> {
    if task.contains(char::is_whitespace) {
        return None;
    }
    if let Some((scheme, rest)) = task.split_once("://") {
        let web = ["http", "https"].iter().any(|known| scheme.eq_ignore_ascii_case(known));
        return (web && !rest.is_empty()).then(|| task.to_string());
    }
    let (host, path) = task.split_once('/')?;
    let (host, port) = host.split_once(':').unwrap_or((host, "443"));
    let label =
        |label: &str| !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-');
    let (_, top) = host.rsplit_once('.')?;
    let named = host.split('.').all(label) && top.chars().all(char::is_alphabetic);
    (named && port.parse::<u16>().is_ok() && !path.is_empty()).then(|| format!("https://{task}"))
}

/// The text at `url`, or `None` if it is something to look at rather than to pass on: a web page,
/// a binary file, or more than fits into a task.
pub fn read(http: &ureq::Agent, url: &str) -> Res<Option<String>> {
    let request = http.get(url).header("Accept", "text/markdown, text/plain;q=0.9, */*;q=0.5");
    let request = request.config().timeout_global(Some(TIMEOUT)).build();
    let response = request.call().map_err(ctx(url))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{url}: HTTP {}", status.as_u16()));
    }
    let kind = response.headers().get("content-type").and_then(|kind| kind.to_str().ok());
    let kind = kind.unwrap_or_default().to_lowercase();
    if ["text/html", "application/xhtml+xml"].iter().any(|page| kind.starts_with(page)) {
        return Ok(None);
    }
    let mut body = Vec::new();
    response.into_body().into_reader().take(MAX + 1).read_to_end(&mut body).map_err(ctx(url))?;
    if body.len() as u64 > MAX || body.contains(&0) {
        return Ok(None);
    }
    let Ok(text) = String::from_utf8(body) else {
        return Ok(None);
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(format!("{url}: there is no text"));
    }
    Ok(Some(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_addresses() {
        let found = |task| address(task).unwrap_or_default();
        assert_eq!(found("example.com/prompt"), "https://example.com/prompt");
        assert_eq!(found("a.example.com:8443/x.md?y=1"), "https://a.example.com:8443/x.md?y=1");
        assert_eq!(found("http://localhost:3000/prompt"), "http://localhost:3000/prompt");
        assert_eq!(found("HTTPS://example.com"), "HTTPS://example.com");
        for other in [
            "Read example.com/prompt",
            "example.com",
            "README.md",
            "src/main.rs",
            "./src/main.rs",
            "../notes/x",
            "v1.2/notes",
            "example.com/",
            "file:///etc/passwd",
            "https://",
        ] {
            assert_eq!(found(other), "", "{other}");
        }
    }
}
