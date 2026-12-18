//! Client for the m3u8 server's Server-Sent Events endpoint
//! (`GET /jobs/{id}/events`). Servers without it (the old tunnel-server)
//! answer 404, and the caller falls back to polling `GET /jobs/{id}`.

use m3u8_protocol::M3u8JobStatus;
use reqwest::Client;

pub struct JobEventStream {
    resp: reqwest::Response,
    /// Raw bytes not yet forming a complete event (may end mid UTF-8 char).
    buf: Vec<u8>,
    queue: std::collections::VecDeque<String>,
}

/// Opens the per-job event stream. Returns `None` if the server does not
/// support it or the request fails; the caller should poll instead.
/// `client` must not have an overall request timeout (use the stream client).
pub async fn open_job_events(
    client: &Client,
    base: &str,
    token: &str,
    job_id: &str,
) -> Option<JobEventStream> {
    let resp = client
        .get(format!("{base}/jobs/{job_id}/events"))
        .header("X-API-Token", token)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .ok()?;
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    (resp.status().is_success() && is_sse).then(|| JobEventStream {
        resp,
        buf: Vec::new(),
        queue: Default::default(),
    })
}

impl JobEventStream {
    /// Next status update. `None` when the stream ended; `Some(Err)` on a
    /// network or parse error (the caller should fall back to polling).
    /// Cancel-safe: dropping the future loses no data.
    pub async fn next_status(&mut self) -> Option<anyhow::Result<M3u8JobStatus>> {
        loop {
            if let Some(data) = self.queue.pop_front() {
                return Some(serde_json::from_str(&data).map_err(Into::into));
            }
            match self.resp.chunk().await {
                Ok(Some(bytes)) => {
                    // JSON payloads never contain raw CR, so dropping CRs
                    // normalizes CRLF framing without touching data.
                    self.buf
                        .extend(bytes.iter().copied().filter(|&b| b != b'\r'));
                    if let Some(pos) = self.buf.windows(2).rposition(|w| w == b"\n\n") {
                        let rest = self.buf.split_off(pos + 2);
                        let mut complete = String::from_utf8_lossy(&self.buf).into_owned();
                        self.buf = rest;
                        self.queue.extend(take_sse_data(&mut complete, "status"));
                    }
                }
                Ok(None) => return None,
                Err(e) => return Some(Err(e.into())),
            }
        }
    }
}

/// Removes complete SSE events from `buf` and returns the `data` payloads of
/// events named `event_name`. Incomplete trailing data stays in `buf`.
pub fn take_sse_data(buf: &mut String, event_name: &str) -> Vec<String> {
    let normalized = buf.replace("\r\n", "\n");
    let Some(end) = normalized.rfind("\n\n") else {
        *buf = normalized;
        return vec![];
    };
    let (complete, rest) = normalized.split_at(end + 2);
    let mut out = Vec::new();
    for block in complete.split("\n\n") {
        let mut name = "message";
        let mut data: Vec<&str> = Vec::new();
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                name = v.trim();
            } else if let Some(v) = line.strip_prefix("data:") {
                data.push(v.strip_prefix(' ').unwrap_or(v));
            }
        }
        if name == event_name && !data.is_empty() {
            out.push(data.join("\n"));
        }
    }
    *buf = rest.to_string();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_complete_events_and_keeps_partial() {
        let mut buf = String::from(
            ": keep-alive\n\nevent: status\ndata: {\"a\":1}\n\nevent: other\ndata: x\n\nevent: status\r\ndata: {\"a\"",
        );
        assert_eq!(
            take_sse_data(&mut buf, "status"),
            vec!["{\"a\":1}".to_string()]
        );
        assert_eq!(buf, "event: status\ndata: {\"a\"");
        buf.push_str(":2}\n\n");
        assert_eq!(
            take_sse_data(&mut buf, "status"),
            vec!["{\"a\":2}".to_string()]
        );
        assert!(buf.is_empty());
    }

    #[test]
    fn multi_line_data() {
        let mut buf = String::from("event: status\ndata: line1\ndata: line2\n\n");
        assert_eq!(
            take_sse_data(&mut buf, "status"),
            vec!["line1\nline2".to_string()]
        );
    }
}
