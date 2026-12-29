use super::document::{build_payload, completion_result};
use super::{
    block_on, finish_reason, provider_error, DocumentOcrResult, OcrRequest, ProtocolProfile,
    SglangOcr2Config,
};
use crate::Res;
use serde_json::Value;
use std::time::Duration;

// Bound framing/JSON buffering even if a peer never terminates a line/event.
// These are transport guards, not estimates of document context or model memory.
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Byte buffering happens before UTF-8 decoding. No HTTP chunk is itself a string.
#[derive(Default)]
pub(crate) struct SseDecoder {
    pending: Vec<u8>,
    event: Vec<u8>,
    raw: Vec<u8>,
    received: usize,
    skip_lf: bool,
    pub(crate) saw_sse: bool,
    pub(crate) done: bool,
}

impl SseDecoder {
    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        result: &mut DocumentOcrResult,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Res<()> {
        self.received = self
            .received
            .checked_add(bytes.len())
            .ok_or("response size overflow")?;
        if self.received > MAX_RESPONSE_BYTES {
            return Err("response exceeds transport byte limit".into());
        }
        // Scan each incoming byte only once; draining the front of an entire
        // HTTP chunk for every line is quadratic for large coalesced chunks.
        for part in bytes.split_inclusive(|&b| b == b'\n' || b == b'\r') {
            // CR, LF and CRLF are SSE line endings. Remember CR across HTTP
            // chunks so the following LF does not invent a blank event boundary.
            let part = if self.skip_lf {
                self.skip_lf = false;
                part.strip_prefix(b"\n").unwrap_or(part)
            } else {
                part
            };
            if part.is_empty() {
                continue;
            }
            if self.pending.len().saturating_add(part.len()) > MAX_EVENT_BYTES {
                return Err("SSE line exceeds transport byte limit".into());
            }
            self.pending.extend_from_slice(part);
            if part.ends_with(b"\n") || part.ends_with(b"\r") {
                self.skip_lf = part.ends_with(b"\r");
                let line = std::mem::take(&mut self.pending);
                self.line(&line[..line.len() - 1], result, on_token)?;
            }
        }
        Ok(())
    }

    fn line(
        &mut self,
        line: &[u8],
        result: &mut DocumentOcrResult,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Res<()> {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if self.done {
            if line.is_empty() || line.starts_with(b":") {
                return Ok(());
            }
            return Err("unexpected data after [DONE]".into());
        }
        if line.is_empty() {
            if !self.event.is_empty() {
                self.dispatch(result, on_token)?;
            }
        } else if let Some(data) = line.strip_prefix(b"data:") {
            self.saw_sse = true;
            let data = data.strip_prefix(b" ").unwrap_or(data);
            if self
                .event
                .len()
                .saturating_add(data.len())
                .saturating_add(1)
                > MAX_EVENT_BYTES
            {
                return Err("SSE event exceeds transport byte limit".into());
            }
            if !self.event.is_empty() {
                self.event.push(b'\n');
            }
            self.event.extend_from_slice(data);
        } else if !line.starts_with(b":")
            && !line.starts_with(b"event:")
            && !line.starts_with(b"id:")
            && !line.starts_with(b"retry:")
        {
            if self.saw_sse {
                return Err("unexpected unframed data in SSE response".into());
            }
            if self.raw.len().saturating_add(line.len()).saturating_add(1) > MAX_EVENT_BYTES {
                return Err("completion JSON exceeds transport byte limit".into());
            }
            self.raw.extend_from_slice(line);
            self.raw.push(b'\n');
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        result: &mut DocumentOcrResult,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Res<()> {
        let data = std::mem::take(&mut self.event);
        if data.trim_ascii() == b"[DONE]" {
            self.done = true;
            return Ok(());
        }
        let value: Value =
            serde_json::from_slice(&data).map_err(|e| format!("invalid SSE event: {e}"))?;
        if let Some(usage) = value.get("usage").filter(|v| !v.is_null()) {
            result.usage = Some(usage.clone());
        }
        let mut conflicting_finish = false;
        if let Some(reason) = finish_reason(&value) {
            conflicting_finish = result
                .finish_reason
                .as_ref()
                .is_some_and(|old| old != &reason);
            if !conflicting_finish {
                result.finish_reason = Some(reason);
            }
        }
        // Error events may also carry a final delta, usage and a finish reason.
        // Capture all available evidence before surfacing the provider failure.
        let error = provider_error(&value);
        let mut accepted = true;
        if let Some(token) = value["choices"][0]["delta"]["content"].as_str() {
            // Retain even the delta whose callback requests cancellation.
            result.text.push_str(token);
            accepted = on_token(token);
        }
        if let Some(error) = error {
            return Err(format!("provider error: {error}").into());
        }
        if !accepted {
            return Err("cancelled".into());
        }
        if conflicting_finish {
            return Err("conflicting SSE finish reasons".into());
        }
        if !value["choices"].is_array()
            || (!value["choices"][0]["delta"]["content"].is_null()
                && !value["choices"][0]["delta"]["content"].is_string())
            || (!value["choices"][0]["finish_reason"].is_null()
                && !value["choices"][0]["finish_reason"].is_string())
        {
            return Err("unexpected SSE response shape".into());
        }
        Ok(())
    }

    pub(crate) fn finish(
        &mut self,
        result: &mut DocumentOcrResult,
        on_token: &mut dyn FnMut(&str) -> bool,
    ) -> Res<()> {
        let unterminated = !self.pending.is_empty() || !self.event.is_empty();
        let pending = std::mem::take(&mut self.pending);
        if !pending.is_empty() {
            self.line(&pending, result, on_token)?;
        }
        if !self.event.is_empty() {
            // Retain valid partial content at EOF, but an unframed terminal
            // event (including [DONE]) cannot establish transport completeness.
            self.dispatch(result, on_token)?;
        }
        if !self.saw_sse {
            let value: Value = serde_json::from_slice(&self.raw)
                .map_err(|e| format!("invalid completion response: {e}"))?;
            *result = completion_result(&value);
            if value["choices"][0]["message"]["content"].is_string() && !on_token(&result.text) {
                result.complete = false;
                result.stop_reason = Some("cancelled".into());
            }
        } else {
            if !self.raw.is_empty() {
                result.stop_reason = Some("mixed JSON/unframed and SSE response".into());
            } else if unterminated {
                result.stop_reason = Some("interrupted_stream: unterminated SSE event".into());
            } else if !self.done {
                result.stop_reason = Some("interrupted_stream: missing [DONE]".into());
            }
            result.finalize();
        }
        Ok(())
    }
}

async fn cancelled(should_cancel: &dyn Fn() -> bool) {
    loop {
        if should_cancel() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn response_bytes(
    response: &mut reqwest::Response,
    should_cancel: &dyn Fn() -> bool,
) -> Res<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            chunk = response.chunk() => chunk?,
            _ = cancelled(should_cancel) => return Err("cancelled".into()),
        };
        let Some(chunk) = chunk else { return Ok(body) };
        if body.len().saturating_add(chunk.len()) > MAX_EVENT_BYTES {
            return Err("completion/error JSON exceeds transport byte limit".into());
        }
        body.extend_from_slice(&chunk);
    }
}

pub(crate) struct DocumentClient<'a> {
    pub base_url: &'a str,
    pub api_key: Option<&'a str>,
    pub model: Option<&'a str>,
    pub profile: ProtocolProfile,
    pub sglang: Option<&'a SglangOcr2Config>,
}

impl DocumentClient<'_> {
    pub(crate) fn payload_bytes(&self, request: &OcrRequest, stream: bool) -> Res<usize> {
        super::document::json_bytes(&build_payload(
            self.profile,
            self.model,
            request,
            stream,
            self.sglang,
        )?)
    }

    pub(crate) fn run(
        &self,
        request: &OcrRequest,
        stream: bool,
        on_token: &mut dyn FnMut(&str) -> bool,
        should_cancel: &dyn Fn() -> bool,
    ) -> Res<DocumentOcrResult> {
        let body = build_payload(self.profile, self.model, request, stream, self.sglang)?;
        if should_cancel() {
            return Ok(DocumentOcrResult::stopped("cancelled"));
        }
        let mut result = DocumentOcrResult::default();
        let outcome: Res<()> = block_on(async {
            let client = reqwest::Client::new();
            let mut req = client
                .post(format!(
                    "{}/v1/chat/completions",
                    self.base_url.trim_end_matches('/')
                ))
                .timeout(Duration::from_secs(600))
                .json(&body);
            if let Some(key) = self.api_key {
                req = req.bearer_auth(key);
            }
            let mut response = tokio::select! {
                r = req.send() => r?,
                _ = cancelled(should_cancel) => return Err("cancelled".into()),
            };
            let status = response.status();
            if !status.is_success() {
                let bytes = response_bytes(&mut response, should_cancel).await?;
                // Some providers return a completion-shaped partial result with
                // an HTTP failure. Status still wins, but retain its evidence.
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    result = completion_result(&value);
                    result.complete = false;
                    if stream && !result.text.is_empty() && !on_token(&result.text) {
                        return Err("cancelled".into());
                    }
                }
                let text = String::from_utf8_lossy(&bytes);
                return Err(format!("HTTP error {status}: {text}").into());
            }
            if !stream {
                let bytes = response_bytes(&mut response, should_cancel).await?;
                let value: Value = serde_json::from_slice(&bytes)?;
                result = completion_result(&value);
                return Ok(());
            }
            let mut decoder = SseDecoder::default();
            loop {
                if should_cancel() {
                    return Err("cancelled".into());
                }
                let bytes = tokio::select! {
                    r = response.chunk() => r?,
                    _ = cancelled(should_cancel) => return Err("cancelled".into()),
                };
                let Some(bytes) = bytes else {
                    break;
                };
                decoder.feed(&bytes, &mut result, &mut |token| {
                    !should_cancel() && on_token(token)
                })?;
                if should_cancel() {
                    return Err("cancelled".into());
                }
                // Read through HTTP EOF even after [DONE]. A short declared
                // Content-Length or broken chunk framing must not become success.
            }
            if should_cancel() {
                return Err("cancelled".into());
            }
            decoder.finish(&mut result, &mut |token| {
                !should_cancel() && on_token(token)
            })?;
            if should_cancel() {
                return Err("cancelled".into());
            }
            Ok(())
        });
        if let Err(error) = outcome {
            result.complete = false;
            // Stop reasons are durable artifact metadata. reqwest's Display
            // normally includes the request URL, possibly containing tokens.
            result.stop_reason = Some(match error.downcast::<reqwest::Error>() {
                Ok(error) => error.without_url().to_string(),
                Err(error) => error.to_string(),
            });
        }
        if let Some(reason) = &mut result.stop_reason {
            // Also redact known connection/auth values echoed in provider error
            // diagnostics. Exact assistant text/usage are separate raw evidence
            // and are deliberately never rewritten by this metadata cleanup.
            if !self.base_url.is_empty() {
                *reason = reason.replace(self.base_url, "[endpoint omitted]");
            }
            if let Some(key) = self.api_key.filter(|key| !key.is_empty()) {
                *reason = reason.replace(key, "[auth omitted]");
            }
        }
        Ok(result)
    }
}

pub(crate) fn legacy_result(result: DocumentOcrResult) -> Res<super::OcrResult> {
    if let Some(reason) = result.stop_reason.as_deref() {
        match reason {
            "length" | "missing_finish_reason" => {}
            "cancelled" => return Err("stopped".into()),
            other => return Err(other.to_string().into()),
        }
    }
    Ok(super::OcrResult {
        text: result.text,
        truncated: result.finish_reason.as_deref() == Some("length"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unterminated_line_and_multiline_event_have_bounded_buffers() {
        let mut result = DocumentOcrResult::default();
        let mut decoder = SseDecoder::default();
        let bytes = vec![b'x'; MAX_EVENT_BYTES];
        decoder.feed(&bytes, &mut result, &mut |_| true).unwrap();
        let error = decoder.feed(b"x", &mut result, &mut |_| true).unwrap_err();
        assert!(error.to_string().contains("line exceeds"));

        let mut decoder = SseDecoder::default();
        let line = format!("data:{}\n", " ".repeat(MAX_EVENT_BYTES / 2 + 2));
        decoder
            .feed(line.as_bytes(), &mut result, &mut |_| true)
            .unwrap();
        let error = decoder
            .feed(line.as_bytes(), &mut result, &mut |_| true)
            .unwrap_err();
        assert!(error.to_string().contains("event exceeds"));
    }
}
