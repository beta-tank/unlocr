use super::document::build_payload;
use super::transport::{DocumentClient, SseDecoder};
use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};

fn request() -> OcrRequest {
    OcrRequest {
        pages: [5, 7, 8]
            .into_iter()
            .enumerate()
            .map(|(index, page)| PageInput {
                source_document: "range.pdf".into(),
                source_page: page,
                request_index: index,
                data_uri: format!("data:image/png;base64,page{page}"),
                width: 100,
                height: 200,
                width_pt: 300.0,
                height_pt: 600.0,
            })
            .collect(),
        prompt: "Multi page parsing.".into(),
        generation: GenerationOptions {
            max_output_tokens: 321,
            temperature: Some(0.25),
            repeat_penalty: Some(1.3),
            dry_multiplier: Some(1.0),
            dry_base: Some(1.75),
            dry_allowed_length: Some(2),
            dry_penalty_last_n: Some(-1),
        },
    }
}

fn config() -> SglangOcr2Config {
    SglangOcr2Config {
        custom_logit_processor: "opaque-python-test-artifact".into(),
        processor_revision: "sglang-0.5.20.dev13+g75b9b06b02".into(),
        crop_mode: false,
        max_page_tokens: 20000,
    }
}

#[test]
fn failed_remote_bundle_diagnostics_do_not_persist_request_url_or_auth() {
    // A dropped local listener produces a deterministic connection failure; no
    // external endpoint/network access is required for this credential check.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let endpoint = RemoteEndpoint {
        base_url: format!("http://url-user:url-secret@127.0.0.1:{port}/path-secret?token=query-secret#fragment-secret"),
        api_key: Some("bearer-secret".into()),
        model: Some("configured-model".into()),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.png");
    image::RgbImage::new(2, 2).save(&input).unwrap();
    let opts = crate::OcrOptions {
        passwords: vec!["pdf-secret".into()],
        ..Default::default()
    };
    let out = crate::ocr_pages(
        &endpoint,
        std::path::Path::new(""),
        &input,
        &opts,
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(out.completeness, crate::Completeness::Failed);
    assert!(out.stop_reason.is_some());
    crate::write_document_artifacts(dir.path(), "failed", &out).unwrap();
    for file in ["manifest.json", "request-records.json"] {
        let saved = std::fs::read_to_string(dir.path().join("failed.document").join(file)).unwrap();
        for secret in [
            "url-user",
            "url-secret",
            "path-secret",
            "query-secret",
            "fragment-secret",
            "bearer-secret",
            "pdf-secret",
        ] {
            assert!(!saved.contains(secret), "{file} leaked {secret}: {saved}");
        }
    }
}

/// A real HTTP request proves both transports use the same backend builder and
/// preserve image order, instruction count, budget, and provider-specific fields.
#[test]
fn document_http_contract_for_both_profiles_and_transports() {
    for profile in [ProtocolProfile::PinnedLlama, ProtocolProfile::SglangOcr2] {
        let mut bodies = Vec::new();
        for streaming in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let stub = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut length = 0;
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse::<usize>().unwrap();
                    }
                    headers.push_str(&line.to_ascii_lowercase());
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(headers.starts_with("post /v1/chat/completions "));
                if profile == ProtocolProfile::SglangOcr2 {
                    assert!(headers.contains("authorization: bearer test"));
                }
                let text = "<PAGE>first<PAGE><PAGE>last";
                let response = if streaming {
                    format!(
                        "data:{}\n\ndata:{}\n\ndata:[DONE]\n\n",
                        json!({"choices":[{"delta":{"content":text},"finish_reason":"stop"}]}),
                        json!({"choices":[],"usage":{"completion_tokens":12}})
                    )
                } else {
                    json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}],"usage":{"completion_tokens":12}}).to_string()
                };
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
                body
            });
            let mut tokens = String::new();
            let parameters;
            let result = if profile == ProtocolProfile::PinnedLlama {
                let server = Server::for_test(port).unwrap();
                assert!(!server.capabilities().verified);
                parameters = server
                    .document_generation_parameters(&request())
                    .unwrap()
                    .unwrap();
                if streaming {
                    server.ocr_document_stream(
                        &request(),
                        &mut |s| {
                            tokens.push_str(s);
                            true
                        },
                        &|| false,
                    )
                } else {
                    server.ocr_document(&request())
                }
            } else {
                let endpoint = RemoteEndpoint {
                    base_url: format!("http://127.0.0.1:{port}/"),
                    api_key: Some("test".into()),
                    model: Some("Unlimited-OCR-2".into()),
                    profile,
                    sglang: Some(config()),
                };
                parameters = endpoint
                    .document_generation_parameters(&request())
                    .unwrap()
                    .unwrap();
                if streaming {
                    endpoint.ocr_document_stream(
                        &request(),
                        &mut |s| {
                            tokens.push_str(s);
                            true
                        },
                        &|| false,
                    )
                } else {
                    endpoint.ocr_document(&request())
                }
            }
            .unwrap();
            assert!(result.complete, "{result:?}");
            assert_eq!(result.text, "<PAGE>first<PAGE><PAGE>last");
            assert_eq!(result.finish_reason.as_deref(), Some("stop"));
            assert_eq!(result.usage, Some(json!({"completion_tokens":12})));
            if streaming {
                assert_eq!(tokens, result.text);
            }
            let mut body = stub.join().unwrap();
            let mut sent_parameters = body.clone();
            for field in ["messages", "model", "stream", "custom_logit_processor"] {
                sent_parameters.as_object_mut().unwrap().remove(field);
            }
            assert_eq!(
                parameters, sent_parameters,
                "saved effective settings must match HTTP wire"
            );
            assert_eq!(body["max_tokens"], 321);
            assert_eq!(body["temperature"], 0.25);
            let content = body["messages"][0]["content"].as_array().unwrap();
            assert_eq!(body["messages"].as_array().unwrap().len(), 1);
            assert_eq!(content.len(), 4);
            for (i, page) in [5, 7, 8].iter().enumerate() {
                assert_eq!(
                    content[i]["image_url"]["url"],
                    format!("data:image/png;base64,page{page}")
                );
            }
            if profile == ProtocolProfile::PinnedLlama {
                assert_eq!(content[3]["text"], "Multi page parsing.");
                assert_eq!(
                    body["preserved_tokens"],
                    json!(["<PAGE>", "<BLOCK>", "<FORK>"])
                );
                assert!(body.get("special").is_none());
                assert!(body.get("skip_special_tokens").is_none());
                assert_eq!(body["dry_penalty_last_n"], 32768);
            } else {
                assert_eq!(
                    content[3]["text"],
                    "<PAGE><image><PAGE><image><PAGE><image>Multi page parsing."
                );
                assert_eq!(body["skip_special_tokens"], false);
                assert_eq!(body["images_config"], json!({"crop_mode":false}));
                assert_eq!(
                    body["custom_logit_processor"],
                    "opaque-python-test-artifact"
                );
                assert_eq!(
                    body["custom_params"],
                    json!({"ngram_size":35,"window_size":1024,"page_token_id":128827,"eos_token_id":1,"max_page_tokens":20000})
                );
                assert!(body.get("dry_multiplier").is_none());
                assert!(body.get("repeat_penalty").is_none());
            }
            body.as_object_mut().unwrap().remove("stream");
            bodies.push(body);
        }
        assert_eq!(bodies[0], bodies[1]);
    }
}

fn decode(parts: &[&[u8]], accept: bool) -> DocumentOcrResult {
    let mut decoder = SseDecoder::default();
    let mut result = DocumentOcrResult::default();
    let mut transcript = String::new();
    let outcome: Res<()> = (|| {
        for part in parts {
            decoder.feed(part, &mut result, &mut |s| {
                transcript.push_str(s);
                accept
            })?;
        }
        decoder.finish(&mut result, &mut |s| {
            transcript.push_str(s);
            accept
        })
    })();
    if let Err(error) = outcome {
        result.complete = false;
        result.stop_reason = Some(error.to_string());
    }
    if accept
        && result
            .stop_reason
            .as_deref()
            .is_none_or(|s| !s.starts_with("invalid"))
    {
        assert_eq!(transcript, result.text);
    }
    result
}

#[test]
fn sse_every_byte_boundary_keeps_utf8_structural_tokens_and_usage() {
    let wire = concat!(
        ": heartbeat\r\n",
        "data:{\"choices\":[{\"delta\":{\"content\":\"<PA\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"GE>Привет 🐇<PAGE><PAGE>\"}}]}\r\n\r\n",
        "data:{\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data:{\"choices\":[],\"usage\":{\"total_tokens\":123}}\n\n",
        "data:[DONE]\n\n"
    )
    .as_bytes();
    for split in 0..=wire.len() {
        let result = decode(&[&wire[..split], &wire[split..]], true);
        assert_eq!(result.text, "<PAGE>Привет 🐇<PAGE><PAGE>");
        assert!(result.complete, "split {split}: {result:?}");
        assert_eq!(result.usage, Some(json!({"total_tokens":123})));
    }
    let parts: Vec<_> = wire.chunks(1).collect();
    assert!(decode(&parts, true).complete);
}

#[test]
fn sse_incomplete_and_errors_preserve_exact_partial_content() {
    let prefix = b"data:{\"choices\":[{\"delta\":{\"content\":\"<PAGE>partial\"}}]}\n\n";
    for (tail, expected) in [
        (b"data:[DONE]\n\n".as_slice(), "missing_finish_reason"),
        (b"".as_slice(), "interrupted_stream"),
        (
            b"data:{\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n".as_slice(),
            "interrupted_stream",
        ),
        (
            b"data:{\"choices\":[{\"finish_reason\":\"length\"}]}\n\ndata:[DONE]\n\n".as_slice(),
            "length",
        ),
        (
            b"data:{\"error\":{\"message\":\"context exceeded\"}}\n\n".as_slice(),
            "provider error: context exceeded",
        ),
        (b"data:broken json\n\n".as_slice(), "invalid SSE event"),
    ] {
        let result = decode(&[prefix, tail], true);
        assert!(!result.complete);
        assert_eq!(result.text, "<PAGE>partial");
        assert!(result.stop_reason.unwrap().starts_with(expected));
    }
    let result = decode(&[prefix], false);
    assert_eq!(result.text, "<PAGE>partial");
    assert_eq!(result.stop_reason.as_deref(), Some("cancelled"));
    assert!(!result.complete);
    let error = decode(&[b"data:{\"error\":\"before first token\"}\n\n"], true);
    assert!(error.text.is_empty());
    assert_eq!(
        error.stop_reason.as_deref(),
        Some("provider error: before first token")
    );
}

#[test]
fn capability_claims_and_unsupported_requests_are_conservative() {
    let endpoint = RemoteEndpoint::default();
    assert_eq!(endpoint.capabilities(), BackendCapabilities::default());
    assert!(endpoint
        .ocr_document(&request())
        .unwrap_err()
        .to_string()
        .contains("exactly one image"));
    assert!(build_payload(
        ProtocolProfile::SglangOcr2,
        Some("Unlimited-OCR-2"),
        &request(),
        false,
        None
    )
    .is_err());
    for profile in [ProtocolProfile::PinnedLlama, ProtocolProfile::SglangOcr2] {
        let caps = profile.capabilities();
        assert!(caps.multi_image);
        assert!(!caps.verified);
        assert!(!caps.document_session);
        let serialized = serde_json::to_value(&caps).unwrap();
        assert_eq!(
            serde_json::from_value::<BackendCapabilities>(serialized).unwrap(),
            caps
        );
    }
}

#[test]
fn document_cancel_before_connect_and_network_failure_are_results() {
    let config = config();
    let client = DocumentClient {
        base_url: "http://127.0.0.1:0",
        api_key: None,
        model: Some("Unlimited-OCR-2"),
        profile: ProtocolProfile::SglangOcr2,
        sglang: Some(&config),
    };
    let cancelled = client
        .run(&request(), true, &mut |_| panic!("no token"), &|| true)
        .unwrap();
    assert_eq!(cancelled.stop_reason.as_deref(), Some("cancelled"));
    assert!(!cancelled.complete);
    for stream in [false, true] {
        let failed = client
            .run(&request(), stream, &mut |_| true, &|| false)
            .unwrap();
        assert!(!failed.complete);
        assert!(failed.text.is_empty());
        assert!(failed
            .stop_reason
            .unwrap()
            .contains("error sending request"));
    }
}

fn response_stub(response: String) -> (String, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let stub = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse::<usize>().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; length]).unwrap();
        socket.write_all(response.as_bytes()).unwrap();
    });
    (url, stub)
}

#[test]
fn document_http_failures_and_cancel_retain_partial_raw() {
    let partial = "data:{\"choices\":[{\"delta\":{\"content\":\"<PAGE>сырой\"}}]}\n\n";
    let error = "data:{\"error\":{\"message\":\"provider failed\"}}\n\n";
    for (status, body, extra_length, cancel, expected_text, reason) in [
        (
            "200 OK",
            partial.to_owned(),
            100,
            false,
            "<PAGE>сырой",
            "error decoding response body",
        ),
        (
            "200 OK",
            format!("{partial}{error}"),
            0,
            false,
            "<PAGE>сырой",
            "provider error: provider failed",
        ),
        (
            "200 OK",
            error.into(),
            0,
            false,
            "",
            "provider error: provider failed",
        ),
        (
            "200 OK",
            partial.to_owned(),
            0,
            true,
            "<PAGE>сырой",
            "cancelled",
        ),
        (
            "400 Bad Request",
            "context rejected".into(),
            0,
            false,
            "",
            "HTTP error 400",
        ),
    ] {
        let (url, stub) = response_stub(format!("HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len() + extra_length));
        let endpoint = RemoteEndpoint {
            base_url: url,
            profile: ProtocolProfile::PinnedLlama,
            ..Default::default()
        };
        let mut transcript = String::new();
        let result = endpoint
            .ocr_document_stream(
                &request(),
                &mut |s| {
                    transcript.push_str(s);
                    !cancel
                },
                &|| false,
            )
            .unwrap();
        assert!(!result.complete, "{result:?}");
        assert_eq!(result.text, expected_text);
        assert_eq!(transcript, expected_text);
        assert!(
            result.stop_reason.as_deref().unwrap().starts_with(reason),
            "{result:?}"
        );
        stub.join().unwrap();
    }
}

#[test]
fn nonstream_and_json_fallback_keep_length_and_provider_partial_results() {
    for stream in [false, true] {
        for failure in [false, true] {
            let mut value = json!({"choices":[{"message":{"content":"<PAGE>partial"},"finish_reason":"length"}], "usage":{"completion_tokens":321}});
            if failure {
                value["error"] = json!({"message":"provider failed"});
            }
            let body = value.to_string();
            let (url, stub) = response_stub(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
            let endpoint = RemoteEndpoint {
                base_url: url,
                profile: ProtocolProfile::PinnedLlama,
                ..Default::default()
            };
            let mut transcript = String::new();
            let result = if stream {
                endpoint.ocr_document_stream(
                    &request(),
                    &mut |s| {
                        transcript.push_str(s);
                        true
                    },
                    &|| false,
                )
            } else {
                endpoint.ocr_document(&request())
            }
            .unwrap();
            assert_eq!(result.text, "<PAGE>partial");
            assert_eq!(result.finish_reason.as_deref(), Some("length"));
            assert_eq!(result.usage, Some(json!({"completion_tokens":321})));
            assert!(!result.complete);
            assert_eq!(
                result.stop_reason.as_deref(),
                Some(if failure {
                    "provider error: provider failed"
                } else {
                    "length"
                })
            );
            if stream {
                assert_eq!(transcript, result.text);
            }
            stub.join().unwrap();
        }
    }
}

#[test]
fn default_document_adapter_is_single_image_and_keeps_failure_deltas() {
    struct Legacy;
    impl ImageOcr for Legacy {
        fn ocr_image(
            &self,
            prompt: &str,
            uri: &str,
            max: u32,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<u32>,
            _: Option<i32>,
        ) -> Res<OcrResult> {
            assert_eq!(prompt, "Multi page parsing.");
            assert_eq!(uri, "data:image/png;base64,page5");
            assert_eq!(max, 321);
            Ok(OcrResult {
                text: "legacy".into(),
                truncated: true,
            })
        }
        fn ocr_image_stream(
            &self,
            _: &str,
            _: &str,
            _: u32,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<f32>,
            _: Option<u32>,
            _: Option<i32>,
            on_token: &mut dyn FnMut(&str) -> bool,
            _: &dyn Fn() -> bool,
        ) -> Res<OcrResult> {
            on_token("<PAGE>partial");
            Err("legacy failure".into())
        }
    }
    let mut request = request();
    assert!(Legacy.ocr_document(&request).is_err());
    assert!(Legacy
        .ocr_document_stream(&request, &mut |_| true, &|| false)
        .is_err());
    request.pages.truncate(1);
    let result = Legacy.ocr_document(&request).unwrap();
    assert!(!result.complete);
    assert_eq!(result.finish_reason.as_deref(), Some("length"));
    let result = Legacy
        .ocr_document_stream(&request, &mut |_| true, &|| false)
        .unwrap();
    assert_eq!(result.text, "<PAGE>partial");
    assert!(!result.complete);
    assert_eq!(result.stop_reason.as_deref(), Some("legacy failure"));
    let result = Legacy
        .ocr_document_stream(&request, &mut |_| false, &|| false)
        .unwrap();
    assert_eq!(result.text, "<PAGE>partial");
    assert_eq!(result.stop_reason.as_deref(), Some("cancelled"));
}

#[test]
fn sse_error_event_retains_its_own_delta_finish_and_usage() {
    let event = format!(
        "data:{}\n\n",
        json!({
            "choices":[{"delta":{"content":"<PAGE>\r\n partial 🐇 "},"finish_reason":"length"}],
            "usage":{"completion_tokens":321},
            "error":{"message":"processor failed"}
        })
    );
    let result = decode(&[event.as_bytes()], true);
    assert_eq!(result.text, "<PAGE>\r\n partial 🐇 ");
    assert_eq!(result.finish_reason.as_deref(), Some("length"));
    assert_eq!(result.usage, Some(json!({"completion_tokens":321})));
    assert!(!result.complete);
    assert_eq!(
        result.stop_reason.as_deref(),
        Some("provider error: processor failed")
    );
}

#[test]
fn sse_requires_terminated_terminal_event_and_rejects_mixed_or_trailing_data() {
    let prefix = b"data:{\"choices\":[{\"delta\":{\"content\":\"<PAGE>raw\"},\"finish_reason\":\"stop\"}]}\n\n";
    for tail in [b"data:[DONE]".as_slice(), b"data:[DONE]\n".as_slice()] {
        let result = decode(&[prefix, tail], true);
        assert_eq!(result.text, "<PAGE>raw");
        assert!(!result.complete, "accepted unframed terminal: {result:?}");
        assert!(result.stop_reason.unwrap().contains("unterminated"));
    }
    let result = decode(&[prefix, b"data:[DONE]\n\nrogue\n"], true);
    assert!(!result.complete);
    assert!(result.stop_reason.unwrap().contains("after [DONE]"));
    let result = decode(&[b"rogue\n", prefix, b"data:[DONE]\n\n"], true);
    assert!(!result.complete);
    assert!(result.stop_reason.unwrap().contains("mixed"));
    let result = decode(
        &[
            prefix,
            b"data:{\"choices\":[{\"finish_reason\":\"length\"}]}\n\ndata:[DONE]\n\n",
        ],
        true,
    );
    assert!(!result.complete);
    assert!(result.stop_reason.unwrap().contains("conflicting"));
}

#[test]
fn sse_multiline_json_uses_event_boundaries_not_individual_data_lines() {
    let wire = concat!(
        "event: message\n",
        "data:{\"choices\":[\n",
        "data:{\"delta\":{\"content\":\"<PAGE> exact \"},\"finish_reason\":\"stop\"}\n",
        "data:]}\n\n",
        "data:[DONE]\n\n"
    );
    let result = decode(&wire.as_bytes().chunks(1).collect::<Vec<_>>(), true);
    assert!(result.complete, "{result:?}");
    assert_eq!(result.text, "<PAGE> exact ");
    // Two valid JSON values in one SSE event are not two events.
    let malformed = b"data:{\"choices\":[]}\ndata:{\"choices\":[]}\n\ndata:[DONE]\n\n";
    let result = decode(&[malformed], true);
    assert!(!result.complete);
    assert!(result.stop_reason.unwrap().contains("invalid SSE event"));
    let cr_only = wire.replace('\n', "\r");
    let result = decode(&cr_only.as_bytes().chunks(1).collect::<Vec<_>>(), true);
    assert!(result.complete, "{result:?}");
    assert_eq!(result.text, "<PAGE> exact ");
}

#[test]
fn done_does_not_hide_short_http_body() {
    let body = "data:{\"choices\":[{\"delta\":{\"content\":\"<PAGE>partial\"},\"finish_reason\":\"stop\"}]}\n\ndata:[DONE]\n\n";
    let (url, stub) = response_stub(format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len() + 10
    ));
    let endpoint = RemoteEndpoint {
        base_url: url,
        profile: ProtocolProfile::PinnedLlama,
        ..Default::default()
    };
    let result = endpoint
        .ocr_document_stream(&request(), &mut |_| true, &|| false)
        .unwrap();
    assert_eq!(result.text, "<PAGE>partial");
    assert_eq!(result.finish_reason.as_deref(), Some("stop"));
    assert!(!result.complete);
    assert!(result
        .stop_reason
        .unwrap()
        .contains("error decoding response body"));
    stub.join().unwrap();
}

#[test]
fn http_error_preserves_completion_shaped_partial_evidence() {
    for streaming in [false, true] {
        let body = json!({
            "choices":[{"message":{"content":"<PAGE>\r\npartial "},"finish_reason":"length"}],
            "usage":{"completion_tokens":12}, "error":{"message":"generation failed"}
        })
        .to_string();
        let (url, stub) = response_stub(format!("HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
        let endpoint = RemoteEndpoint {
            base_url: url,
            profile: ProtocolProfile::PinnedLlama,
            ..Default::default()
        };
        let mut transcript = String::new();
        let result = if streaming {
            endpoint.ocr_document_stream(
                &request(),
                &mut |s| {
                    transcript.push_str(s);
                    true
                },
                &|| false,
            )
        } else {
            endpoint.ocr_document(&request())
        }
        .unwrap();
        assert_eq!(result.text, "<PAGE>\r\npartial ");
        assert_eq!(result.finish_reason.as_deref(), Some("length"));
        assert_eq!(result.usage, Some(json!({"completion_tokens":12})));
        assert!(!result.complete);
        assert!(result.stop_reason.unwrap().starts_with("HTTP error 500"));
        if streaming {
            assert_eq!(transcript, result.text);
        }
        stub.join().unwrap();
    }
}

#[test]
fn opaque_processor_exact_bytes_and_wire_size_include_json_escaping() {
    let mut config = config();
    config.custom_logit_processor = "\r\n\0\"\\ 🐇 ".repeat(10000);
    let endpoint = RemoteEndpoint {
        model: Some("served\"name".into()),
        profile: ProtocolProfile::SglangOcr2,
        sglang: Some(config.clone()),
        ..Default::default()
    };
    let caps = endpoint.capabilities();
    assert_eq!(caps.max_page_tokens, Some(20000));
    assert_eq!(
        caps.max_output_tokens, None,
        "page guard is not a request limit"
    );
    assert!(caps.request_overhead_bytes > config.custom_logit_processor.len());
    for streaming in [false, true] {
        let body = build_payload(
            endpoint.profile,
            endpoint.model.as_deref(),
            &request(),
            streaming,
            Some(&config),
        )
        .unwrap();
        assert_eq!(
            body["custom_logit_processor"].as_str(),
            Some(config.custom_logit_processor.as_str())
        );
        assert_eq!(
            endpoint
                .document_payload_bytes(&request(), streaming)
                .unwrap(),
            serde_json::to_vec(&body).unwrap().len()
        );
        assert!(
            endpoint
                .document_payload_bytes(&request(), streaming)
                .unwrap()
                > super::document::json_bytes(&request()).unwrap() + 64 * 1024,
            "a fixed 64-KiB backend allowance can undercount the real payload"
        );
    }
}

#[test]
fn legacy_success_does_not_invent_a_known_finish_or_completeness() {
    let result = DocumentOcrResult::legacy(OcrResult {
        text: " exact \r\n".into(),
        truncated: false,
    });
    assert_eq!(result.text, " exact \r\n");
    assert!(!result.complete);
    assert_eq!(result.finish_reason, None);
    assert_eq!(result.stop_reason.as_deref(), Some("legacy_finish_unknown"));
}

#[test]
fn remote_pinned_profile_does_not_claim_local_startup_vision_or_context() {
    let endpoint = RemoteEndpoint {
        profile: ProtocolProfile::PinnedLlama,
        ..Default::default()
    };
    let caps = endpoint.capabilities();
    assert_eq!(caps.context_limit, None);
    assert_eq!(caps.pinned_image_max_tokens, None);
    let options = crate::OcrOptions {
        image_max_tokens: Some(273),
        max_tokens: 1000,
        ..Default::default()
    };
    let plan = crate::planner::plan_document(&[5], &options, &caps).unwrap();
    assert_eq!(plan.effective, crate::ProcessingMode::Pages);
    assert!(plan.windows[0].estimated_input_tokens > 273 * 16);
    assert!(plan.reason.contains("client options cannot establish Base"));
}
