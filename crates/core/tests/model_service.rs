//! End-to-end request tests against a loopback HTTP server. No model service is contacted.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use ribotran_core::config::{ModelAuthentication, ModelRequestFormat, Settings, TRANSLATE_ID};
use ribotran_core::prompt::ProcessingRequest;
use ribotran_core::provider;

fn read_request(socket: &mut TcpStream) -> (String, String) {
    let mut reader = BufReader::new(socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).expect("read headers"), 0);
    }
    let headers = headers.to_ascii_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .or_else(|| headers.starts_with("get ").then_some(0))
        .expect("request length");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("read body");
    (headers, String::from_utf8(body).unwrap())
}

fn spawn_server(response: Vec<u8>) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = listener.local_addr().expect("address");
    let handle = thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept");
        let (_, body) = read_request(&mut socket);
        socket.write_all(&response).expect("write response");
        socket.flush().ok();
        body
    });
    (format!("http://{address}/v1/chat/completions"), handle)
}

fn settings_for(endpoint: String) -> Settings {
    let mut settings = Settings::default();
    settings.model.endpoint = endpoint;
    settings.model.format = ModelRequestFormat::ChatCompletions;
    settings.model.model = "test-model".to_string();
    settings.model.auth = Some(ModelAuthentication::None);
    settings
}

#[test]
fn model_diagnostics_hide_credentials_without_changing_the_request() {
    let content = "echo key-primary api-from-query token-from-header private-from-body";
    let json = format!(r#"{{"choices":[{{"message":{{"content":"{content}"}}}}]}}"#);
    let sse = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{content}\"}}}}]}}\n\ndata: [DONE]\n\n"
    );
    let error = format!(r#"{{"error":{{"message":"{content}"}}}}"#);
    for (status, mime, payload) in [
        ("200 OK", "application/json", json),
        ("200 OK", "text/event-stream", sse),
        ("400 Bad Request", "application/json", error),
    ] {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let (endpoint, server) = spawn_server(response.into_bytes());
        let mut settings = settings_for(format!("{endpoint}?key=api-from-query&version=preview"));
        settings
            .model
            .headers
            .insert("X-Custom-Token".into(), "token-from-header".into());
        settings.model.body.insert(
            "options".into(),
            serde_json::json!([{
                "clientSecret":"private-from-body", "password":42, "max_tokens":123,
                "note":"echo private-from-body",
            }]),
        );
        let report = provider::check(&settings, "key-primary");
        let sent = server.join().unwrap();
        assert!(sent.contains("private-from-body"));
        assert_eq!(report.ok, status.starts_with("200"));
        assert_eq!(report.endpoint, endpoint);
        assert_eq!(report.url, endpoint);
        let options = &report.body.as_ref().unwrap()["options"][0];
        assert_eq!(options["max_tokens"], 123);
        assert_eq!(options["password"], "••••");
        assert_eq!(options["clientSecret"], "••••");
        let shown = format!("{report:?}");
        for secret in content.split_whitespace().skip(1) {
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}

#[test]
fn a_revoked_policy_stops_a_queued_model_check() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut settings = settings_for(format!("http://{}/v1", listener.local_addr().unwrap()));
    let cancel = AtomicBool::new(true);
    let report = provider::check_with_cancel(&settings, "", &cancel);
    assert!(matches!(
        report.error,
        Some(provider::ModelError::Cancelled)
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    settings.local_only = true;
    settings.model.endpoint = "https://user:describe-me@example.net/v1?key=query-value#frag".into();
    let blocked = provider::check(&settings, "");
    assert!(!blocked.ok);
    assert_eq!(blocked.endpoint, "https://example.net/v1");
    assert!(blocked.url.is_empty());
}

#[test]
fn redirect_responses_stop_model_and_webhook_posts_at_the_selected_endpoint() {
    use ribotran_core::service::{ServiceEntry, ServiceKind, definition};
    use ribotran_core::translate::{NoSecrets, ServiceError};

    // The loopback listener accepts one request. Replaying to the relative
    // location would fail with a transport error instead of the original 3xx.
    for status in [307, 308] {
        let body = "private-redirect-body";
        let response = format!(
            "HTTP/1.1 {status} Redirect\r\nLocation: /other?key=private-redirect-target\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes();
        let (endpoint, server) = spawn_server(response.clone());
        let mut settings = settings_for(endpoint);
        settings.model.auth = Some(ModelAuthentication::Bearer);
        let report = provider::check(&settings, "sample-model-key");
        assert!(server.join().unwrap().contains("hello"));
        let error = report.error.unwrap();
        assert_eq!(error.status_code(), Some(status));
        assert!(error.explanation().contains("最终地址"));
        assert!(error.reason().contains("最终地址"));
        assert_eq!(report.status, Some(status));
        assert!(report.transcript.is_empty());
        assert!(!format!("{error:?}").contains("private-redirect"));

        let (endpoint, server) = spawn_server(response);
        let def = definition(ServiceKind::Collection, "webhook").unwrap();
        let mut entry = ServiceEntry::new(def.kind, def.id);
        entry.options.insert("endpoint".into(), endpoint);
        let error = ribotran_core::collection::collect(def, &entry, &NoSecrets, "hello", "你好")
            .unwrap_err();
        assert!(server.join().unwrap().contains("hello"));
        assert!(error.explanation().contains("最终地址"));
        assert_eq!(
            error,
            ServiceError::Http {
                status,
                body: String::new()
            }
        );
    }
}

#[test]
fn streams_a_chat_completion_reply() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"你\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"好\"}}]}\n\n",
        "data: [DONE]\n\n",
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
    )
    .into_bytes();
    let (endpoint, server) = spawn_server(response);
    let settings = settings_for(endpoint);
    let request = ProcessingRequest::panel(
        "hello".to_string(),
        TRANSLATE_ID.to_string(),
        "简体中文".to_string(),
        "English".to_string(),
    );
    let cancel = AtomicBool::new(false);
    let mut output = String::new();
    provider::send_recovering_length(&request, &settings, "", &cancel, &mut |delta| {
        output.push_str(delta);
    })
    .expect("stream");
    assert_eq!(output, "你好");
    let request_body = server.join().expect("server");
    assert!(request_body.contains("\"model\":\"test-model\""));
    assert!(request_body.contains("\"stream\":true"));
    assert!(request_body.contains("hello"));
}

#[test]
fn reads_a_non_streamed_reply() {
    let body = r#"{"choices":[{"message":{"content":"你好"}}]}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes();
    let (endpoint, server) = spawn_server(response);
    let settings = settings_for(endpoint);
    let request = ProcessingRequest::panel(
        "hello".to_string(),
        TRANSLATE_ID.to_string(),
        "简体中文".to_string(),
        "English".to_string(),
    );
    let cancel = AtomicBool::new(false);
    let mut output = String::new();
    provider::send_recovering_length(&request, &settings, "", &cancel, &mut |delta| {
        output.push_str(delta);
    })
    .expect("reply");
    assert_eq!(output, "你好");
    server.join().expect("server");
}

#[test]
fn reports_a_provider_error_without_leaking_the_key() {
    let body = r#"{"error":{"message":"bad key sk-secret-key"}}"#;
    let response = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes();
    let (endpoint, server) = spawn_server(response);
    let mut settings = settings_for(endpoint);
    settings.model.auth = Some(ModelAuthentication::Bearer);
    let request = ProcessingRequest::panel(
        "hello".to_string(),
        TRANSLATE_ID.to_string(),
        "简体中文".to_string(),
        "English".to_string(),
    );
    let cancel = AtomicBool::new(false);
    let error = provider::send_recovering_length(
        &request,
        &settings,
        "sk-secret-key",
        &cancel,
        &mut |_| {},
    )
    .expect_err("must fail");
    assert_eq!(error.status_code(), Some(401));
    assert!(!error.to_string().contains("sk-secret-key"));
    assert!(error.to_string().contains("••••"));
    server.join().expect("server");
}

#[test]
fn recovers_from_a_context_length_rejection() {
    let first = "First paragraph has enough words to split.";
    let second = "Second paragraph also has enough words to split apart.";
    let text = format!("{first} {second}");
    let request = ProcessingRequest::panel(
        text.clone(),
        TRANSLATE_ID.to_string(),
        "简体中文".to_string(),
        "English".to_string(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let server = thread::spawn(move || {
        // On macOS accepted sockets inherit the listener's nonblocking mode.
        // Serve exactly one rejection and two replies, allowing headers to arrive after accept.
        for (expected, reply) in [
            (text.as_str(), None),
            (first, Some("第一段")),
            (second, Some("第二段")),
        ] {
            let (mut socket, _) = listener.accept().expect("accept");
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let (_, body) = read_request(&mut socket);
            let message: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(message["messages"][1]["content"], expected);
            let response = if let Some(reply) = reply {
                let delta = serde_json::json!({"choices":[{"delta":{"content":reply}}]});
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {delta}\n\ndata: [DONE]\n\n"
                )
            } else {
                let body = r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#;
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            socket
                .write_all(response.as_bytes())
                .expect("write response");
        }
    });
    let settings = settings_for(format!("http://{address}/v1/chat/completions"));
    let cancel = AtomicBool::new(false);
    let mut output = String::new();
    provider::send_recovering_length(&request, &settings, "", &cancel, &mut |delta| {
        output.push_str(delta);
    })
    .expect("recovered");
    assert_eq!(output, "第一段 第二段");
    server.join().expect("server");
}

#[test]
fn streams_responses_and_anthropic_messages_and_rejects_empty_streams() {
    use ModelRequestFormat::*;
    for (format, data, done) in [
        (
            Responses,
            r#"{"type":"response.output_text.delta","delta":"你好"}"#,
            r#"{"type":"response.completed"}"#,
        ),
        (
            AnthropicMessages,
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"你好"}}"#,
            r#"{"type":"message_stop"}"#,
        ),
        (ChatCompletions, r#"{"choices":[]}"#, "[DONE]"),
    ] {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {data}\n\ndata: {done}\n\n"
        );
        let (endpoint, server) = spawn_server(response.into_bytes());
        let mut settings = settings_for(endpoint);
        settings.model.format = format;
        let report = provider::check(&settings, "");
        server.join().unwrap();
        if format == ChatCompletions {
            assert!(matches!(
                report.error,
                Some(provider::ModelError::EmptyResult)
            ));
        } else {
            assert!(report.ok, "{:?}", report.error);
            assert_eq!(report.reply, "你好");
        }
    }
}

#[test]
fn reuses_the_connection_without_carrying_headers_or_waiting_for_a_late_http_chunk() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = settings_for(format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    ));
    let (finished, finish) = std::sync::mpsc::channel();
    let timeout = Duration::from_secs(3);
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(timeout)).unwrap();
        let (headers, _) = read_request(&mut socket);
        assert!(headers.contains("authorization: bearer first-key"));
        let reply = r#"{"choices":[{"message":{"content":"甲"}}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();

        // Read the next request on this same connection after switching auth.
        let (headers, _) = read_request(&mut socket);
        assert!(!headers.contains("authorization:"));
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"乙\"}}]}\n\ndata: [DONE]\n\n";
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n", body.len()).unwrap();
        // A gateway may send the final HTTP chunk long after the last token.
        finish
            .recv_timeout(timeout)
            .expect("client returned at [DONE]");
        socket.write_all(b"0\r\n\r\n").unwrap();
    });

    let request = ProcessingRequest::panel(
        "hello".into(),
        TRANSLATE_ID.into(),
        "简体中文".into(),
        "English".into(),
    );
    let mut output = String::new();
    for (auth, key) in [
        (ModelAuthentication::Bearer, "first-key"),
        (ModelAuthentication::None, ""),
    ] {
        settings.model.auth = Some(auth);
        let prepared = provider::prepare(&request, &settings, key, timeout).unwrap();
        provider::send(&prepared, &AtomicBool::new(false), None, &mut |text| {
            output.push_str(text)
        })
        .unwrap();
    }
    finished.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(output, "甲乙");
}

#[test]
fn request_timeout_applies_while_waiting_for_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let settings = settings_for(format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    ));
    let request = ProcessingRequest::panel(
        "hello".into(),
        TRANSLATE_ID.into(),
        "简体中文".into(),
        "English".into(),
    );
    let prepared = provider::prepare(&request, &settings, "", Duration::from_millis(100)).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        thread::sleep(Duration::from_millis(500));
        let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}");
    });
    let error = provider::send(&prepared, &AtomicBool::new(false), None, &mut |_| {}).unwrap_err();
    server.join().unwrap();
    assert!(
        matches!(error, provider::ModelError::Transport(_)),
        "{error:?}"
    );
}

#[test]
fn redacts_custom_sensitive_headers_in_provider_error_bodies() {
    let body = r#"{"error":{"message":"invalid x-api-key custom-secret-token-42"}}"#;
    let response = format!(
        "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes();
    let (endpoint, server) = spawn_server(response);
    let mut settings = settings_for(endpoint);
    settings
        .model
        .headers
        .insert("x-api-key".into(), "custom-secret-token-42".into());
    let request = ProcessingRequest::panel(
        "hello".to_string(),
        TRANSLATE_ID.to_string(),
        "简体中文".to_string(),
        "English".to_string(),
    );
    let error = provider::send_recovering_length(
        &request,
        &settings,
        "",
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect_err("must fail");
    assert_eq!(error.status_code(), Some(403));
    assert!(!error.to_string().contains("custom-secret-token-42"));
    assert!(error.to_string().contains("••••"));
    server.join().expect("server");
}

mod local_models {
    use super::*;
    use ribotran_core::config::WritingService;
    use ribotran_core::language::Lang;
    use ribotran_core::service::{ServiceDefinition, ServiceEntry, ServiceKind, definition};
    use ribotran_core::translate::NoSecrets;
    use ribotran_core::{local, recognize, translate, tts};
    use serde_json::{Value, json};

    const QWEN: &str = r#"{"models":[{"name":"qwen3:1.7b"}]}"#;
    const ANSWER: &str = r#"{"message":{"content":"  你好  "},"done":true}"#;

    struct Runtime {
        port: u16,
        worker: thread::JoinHandle<Vec<Value>>,
    }

    impl Runtime {
        fn new(responses: Vec<(&'static str, &'static [u8])>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let worker = thread::spawn(move || {
                let mut requests = Vec::new();
                for (path, bytes) in responses {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let (headers, body) = read_request(&mut socket);
                    assert!(headers.starts_with(path), "{headers}");
                    assert!(!headers.contains("authorization:"));
                    if !body.is_empty() {
                        requests.push(serde_json::from_str(&body).unwrap());
                    }
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    )
                    .unwrap();
                    socket.write_all(bytes).unwrap();
                }
                requests
            });
            Self { port, worker }
        }

        fn service(
            &self,
            kind: ServiceKind,
            id: &str,
        ) -> (&'static ServiceDefinition, ServiceEntry) {
            let mut entry = ServiceEntry::new(kind, id);
            entry.options.insert("port".into(), self.port.to_string());
            (definition(kind, id).unwrap(), entry)
        }
    }

    #[test]
    fn translation_prompt_reaches_the_local_model_without_replacing_the_target_or_source() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", QWEN.as_bytes()),
            ("post /api/chat ", ANSWER.as_bytes()),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        translate::translate_with_prompt(
            def,
            &entry,
            &NoSecrets,
            "Do you have time?",
            Lang::En,
            Lang::ZhCn,
            Some("Use a formal register."),
        )
        .unwrap();
        let sent = &runtime.worker.join().unwrap()[0];
        let instruction = sent["messages"][0]["content"].as_str().unwrap();
        assert!(instruction.contains("formal register") && instruction.contains("zh-Hans"));
        assert_eq!(sent["messages"][1]["content"], "Do you have time?");
    }

    #[test]
    fn local_drafts_stream_snapshots_and_keep_the_schema_and_service_pinned() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", br#"{"models":[{"model":"qwen3:0.6b"}]}"#),
            (
                "post /api/chat ",
                br#"{"message":{"content":"First"},"done":false}
{"message":{"content":" answer "},"done":true,"done_reason":"stop"}"#,
            ),
        ]);
        let mut settings = Settings::default();
        let (_, mut entry) = runtime.service(ServiceKind::Translate, "qwen3-small");
        entry.options.insert("model".into(), "cloud".into());
        settings.set_service_entry(entry);
        let mut snapshots = vec![];
        let schema = json!({"type":"object","properties":{"meaning":{"type":"string"}}});
        let value = local::draft(
            &settings,
            WritingService::Qwen3Small,
            "Keep it brief",
            "query",
            Some(&schema),
            &AtomicBool::new(false),
            |s| snapshots.push(s.to_owned()),
        )
        .unwrap();
        assert_eq!(value, "First answer");
        assert_eq!(snapshots, ["First", "First answer"]);
        let sent = &runtime.worker.join().unwrap()[0];
        assert_eq!(sent["model"], "qwen3:0.6b");
        assert_eq!(sent["messages"][0]["content"], "Keep it brief");
        assert_eq!(sent["messages"][1]["content"], "query");
        assert_eq!(sent["think"], false);
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["format"], schema);
    }

    #[test]
    fn incomplete_drafts_and_runtime_errors_never_become_finished_edits() {
        for body in [
            r#"{"message":{"content":"partial"},"done":false}"#,
            r#"{"message":{"content":"partial"},"done":true,"done_reason":"length"}"#,
            r#"{"error":"private details","done":true}"#,
            r#"{"message":{"content":" "},"done":true}"#,
            "invalid stream",
        ] {
            let runtime = Runtime::new(vec![
                ("get /api/tags ", QWEN.as_bytes()),
                ("post /api/chat ", body.as_bytes()),
            ]);
            let mut settings = Settings::default();
            settings.set_service_entry(runtime.service(ServiceKind::Translate, "qwen3").1);
            let err = local::draft(
                &settings,
                WritingService::Qwen3,
                "edit",
                "private text",
                None,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap_err();
            assert!(!err.explanation().contains("private"));
            runtime.worker.join().unwrap();
        }
    }

    #[test]
    fn cancelled_or_nonlocal_drafts_do_not_send_the_source() {
        let runtime = Runtime::new(vec![(
            "get /api/tags ",
            br#"{"models":[{"name":"qwen3:1.7b","remote_model":"remote"}]}"#,
        )]);
        let mut settings = Settings::default();
        settings.set_service_entry(runtime.service(ServiceKind::Translate, "qwen3").1);
        for cancelled in [true, false] {
            let err = local::draft(
                &settings,
                WritingService::Qwen3,
                "edit",
                "private text",
                None,
                &AtomicBool::new(cancelled),
                |_| panic!("unexpected text"),
            )
            .unwrap_err();
            assert_eq!(err.explanation().contains("停止"), cancelled);
        }
        assert!(runtime.worker.join().unwrap().is_empty());
    }

    #[test]
    fn local_weekday_retry_keeps_the_original_input_and_stays_on_the_same_service() {
        let wrong = br#"{"message":{"content":"Next Tuesday afternoon."},"done":true}"#;
        let right = br#"{"message":{"content":"Next Monday afternoon."},"done":true}"#;
        let source = "下周一下午。";
        for (outcome, correct) in [(right.as_slice(), true), (wrong.as_slice(), false)] {
            let runtime = Runtime::new(vec![
                ("get /api/tags ", QWEN.as_bytes()),
                ("post /api/chat ", wrong),
                ("post /api/chat ", outcome),
            ]);
            let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
            let result =
                translate::translate(def, &entry, &NoSecrets, source, Lang::ZhCn, Lang::En);
            if correct {
                assert_eq!(result.unwrap().text, "Next Monday afternoon.");
            } else {
                assert!(result.unwrap_err().to_string().contains("星期"));
            }
            let requests = runtime.worker.join().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["model"], requests[1]["model"]);
            let retry = &requests[1]["messages"];
            assert!(retry[0]["content"].as_str().unwrap().contains("Monday"));
            assert_eq!(retry[1]["content"], source);
        }
    }

    #[test]
    fn an_earliest_time_is_never_returned_as_a_deadline() {
        let wrong =
            br#"{"message":{"content":"I can arrive by 8:40 a.m. at the earliest."},"done":true}"#;
        let right = br#"{"message":{"content":"I can arrive no earlier than 8:40."},"done":true}"#;
        for (second, ok) in [(right.as_slice(), true), (wrong.as_slice(), false)] {
            let runtime = Runtime::new(vec![
                ("get /api/tags ", QWEN.as_bytes()),
                ("post /api/chat ", wrong),
                ("post /api/chat ", second),
            ]);
            let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
            let source = "我最早八点四十才能到。";
            let result =
                translate::translate(def, &entry, &NoSecrets, source, Lang::ZhCn, Lang::En);
            if ok {
                assert_eq!(result.unwrap().text, "I can arrive no earlier than 8:40.");
            } else {
                assert!(result.unwrap_err().to_string().contains("时间限制"));
            }
            let requests = runtime.worker.join().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["model"], requests[1]["model"]);
            let retry = &requests[1]["messages"];
            assert!(
                retry[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("no earlier than")
            );
            assert_eq!(retry[1]["content"], source);
        }
    }

    #[test]
    fn retry_only_the_conflicting_relative_dates_with_the_original_text() {
        let wrong = br#"{"message":{"content":"Tomorrow, then in three days."},"done":true}"#;
        let right =
            br#"{"message":{"content":"In two days, then three days from now."},"done":true}"#;
        for (second, ok) in [(right.as_slice(), true), (wrong.as_slice(), false)] {
            let runtime = Runtime::new(vec![
                ("get /api/tags ", QWEN.as_bytes()),
                ("post /api/chat ", wrong),
                ("post /api/chat ", second),
            ]);
            let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
            let source = "后天，然后是大后天。";
            let result =
                translate::translate(def, &entry, &NoSecrets, source, Lang::ZhCn, Lang::En);
            if ok {
                assert_eq!(
                    result.unwrap().text,
                    "In two days, then three days from now."
                );
            } else {
                assert!(result.unwrap_err().to_string().contains("相对日期"));
            }
            let requests = runtime.worker.join().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["model"], requests[1]["model"]);
            let retry = &requests[1]["messages"];
            assert!(
                retry[0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("day after tomorrow, three days from today")
            );
            assert_eq!(retry[1]["content"], source);
        }
    }

    #[test]
    fn local_translation_preserves_time_context_and_separates_examples_from_input() {
        for (from, to, source, clue) in [
            (
                Lang::ZhCn,
                Lang::En,
                "我后天再来。",
                "the day after tomorrow",
            ),
            (Lang::En, Lang::ZhCn, "The train leaves at noon.", "中午"),
            (Lang::En, Lang::ZhCn, "See you soon.", "告别语"),
            (Lang::En, Lang::ZhCn, "See you later this week.", "本周"),
        ] {
            let answer = if to == Lang::En {
                br#"{"message":{"content":"I'll be back the day after tomorrow."},"done":true}"#
                    .as_slice()
            } else {
                ANSWER.as_bytes()
            };
            let runtime = Runtime::new(vec![
                ("get /api/tags ", br#"{"models":[{"model":"qwen3:0.6b"}]}"#),
                ("post /api/chat ", answer),
            ]);
            let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3-small");
            translate::translate(def, &entry, &NoSecrets, source, from, to).unwrap();
            let request = &runtime.worker.join().unwrap()[0];
            let messages = request["messages"].as_array().unwrap();
            assert!(messages[0]["content"].as_str().unwrap().contains(clue));
            let (last, examples) = messages.split_last().unwrap();
            assert_eq!(last["role"], "user");
            assert!(last["content"].as_str().unwrap().contains(source));
            assert!(
                examples
                    .iter()
                    .all(|m| !m["content"].as_str().unwrap().contains(source))
            );
        }
    }

    #[test]
    fn a_saved_ollama_prompt_keeps_the_original_source_even_for_conditional_requests() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", QWEN.as_bytes()),
            ("post /api/chat ", ANSWER.as_bytes()),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let original = "Do not ship the order until the budget is approved.";
        translate::translate_with_prompt(
            def,
            &entry,
            &NoSecrets,
            original,
            Lang::En,
            Lang::ZhCn,
            Some("Keep word order."),
        )
        .unwrap();
        let request = &runtime.worker.join().unwrap()[0];
        assert_eq!(request["messages"].as_array().unwrap().len(), 2);
        assert_eq!(request["messages"][1]["content"], original);
    }

    #[test]
    fn qwen_keeps_literals_in_the_source_free_of_extra_markup() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", QWEN.as_bytes()),
            ("post /api/chat ", ANSWER.as_bytes()),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let source = "Please keep {name} and file.txt unchanged.";
        translate::translate(def, &entry, &NoSecrets, source, Lang::En, Lang::ZhCn).unwrap();
        assert_eq!(
            runtime.worker.join().unwrap()[0]["messages"][1]["content"],
            source
        );
    }

    #[test]
    fn qwen_uses_the_pinned_model_and_keeps_input_separate_from_instructions() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", QWEN.as_bytes()),
            ("post /api/chat ", ANSWER.as_bytes()),
        ]);
        let (def, mut entry) = runtime.service(ServiceKind::Translate, "qwen3");
        entry.options.insert("model".into(), "cloud-model".into());
        let result =
            translate::translate(def, &entry, &NoSecrets, "Hello", Lang::En, Lang::ZhCn).unwrap();
        assert_eq!(result.text, "你好");
        let sent = &runtime.worker.join().unwrap()[0];
        assert_eq!(sent["model"], "qwen3:1.7b");
        assert_eq!(sent["think"], false);
        assert_eq!(sent["stream"], false);
        assert_eq!(
            sent["messages"][1],
            json!({"role":"user","content":"Translate this text into Simplified Chinese:\n<text>Hello</text>"})
        );
        assert!(
            sent["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("zh-Hans")
        );
    }

    #[test]
    fn missing_and_remote_aliases_receive_no_text_or_implicit_pull() {
        for tags in [
            r#"{"models":[]}"#,
            r#"{"models":[{"name":"qwen3:1.7b","remote_host":"example.invalid"}]}"#,
            r#"{"models":[{"name":"qwen3:1.7b","remote_model":"remote"}]}"#,
        ] {
            let runtime = Runtime::new(vec![("get /api/tags ", tags.as_bytes())]);
            let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
            let error =
                translate::translate(def, &entry, &NoSecrets, "private", Lang::En, Lang::ZhCn)
                    .unwrap_err();
            assert!(error.explanation().contains("下载"));
            assert!(runtime.worker.join().unwrap().is_empty());
        }
    }

    #[test]
    fn local_services_accept_only_valid_loopback_ports() {
        for (kind, id) in [
            (ServiceKind::Translate, "translategemma"),
            (ServiceKind::Recognize, "glm-ocr"),
            (ServiceKind::Tts, "kokoro"),
            (ServiceKind::Tts, "phonon"),
        ] {
            let def = definition(kind, id).unwrap();
            let mut entry = ServiceEntry::new(kind, id);
            local::validate(def, &entry).unwrap();
            for port in [
                "0",
                "65536",
                "-1",
                "localhost:1234",
                "1234/path",
                "80@example.org",
            ] {
                entry.options.insert("port".into(), port.into());
                assert!(local::validate(def, &entry).is_err());
            }
        }
    }

    #[test]
    fn incomplete_chat_responses_are_rejected() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", QWEN.as_bytes()),
            (
                "post /api/chat ",
                br#"{"message":{"content":"half"},"done":false}"#,
            ),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let err = translate::translate(def, &entry, &NoSecrets, "Hello", Lang::En, Lang::ZhCn)
            .unwrap_err();
        assert!(err.explanation().contains("中断"));
        assert_eq!(runtime.worker.join().unwrap().len(), 1);
    }

    #[test]
    fn a_model_download_reports_dns_issues_without_forwarding_signed_urls() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", br#"{"models":[]}"#),
            ("post /api/pull ", br#"{"error":"https://example.org?signature=private resolves to non-public 198.18.0.1"}"#),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let message = local::prepare_ollama(def, &entry, |_| true)
            .unwrap_err()
            .explanation();
        assert!(message.contains("HTTPS_PROXY"));
        assert!(!message.contains("private"));
        assert_eq!(runtime.worker.join().unwrap().len(), 1);
    }

    #[test]
    fn discovery_checks_the_selected_kokoro_voice_and_speed() {
        let runtime = Runtime::new(vec![(
            "get /v1/audio/voices ",
            br#"{"voices":["af_heart",{"id":"zf_xiaobei","name":"Xiaobei"}]}"#,
        )]);
        let mut inventory = local::Inventory::default();
        let (def, mut entry) = runtime.service(ServiceKind::Tts, "kokoro");
        inventory.check(def, &entry).unwrap();
        entry.options.insert("voice".into(), "af_missing".into());
        assert!(inventory.check(def, &entry).unwrap_err().contains("声线"));
        for voice in ["af_heart", "zf_xiaobei", "af_heart+af_bella", "nova"] {
            entry.options.insert("voice".into(), voice.into());
            inventory.check(def, &entry).unwrap();
        }
        entry.options.insert("speed".into(), "0".into());
        assert!(inventory.check(def, &entry).unwrap_err().contains("语速"));
        assert!(runtime.worker.join().unwrap().is_empty());
    }

    #[test]
    fn preparation_reports_progress_and_verifies_installation() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", br#"{"models":[]}"#),
            (
                "post /api/pull ",
                br#"{"digest":"first","completed":4,"total":10}
{"digest":"first","completed":10,"total":10}
{"digest":"second","completed":2,"total":5}
{"digest":"first","completed":6,"total":10}
{"digest":"second","completed":5,"total":5}
{"status":"verifying sha256 digest"}
{"status":"success"}"#,
            ),
            ("get /api/tags ", QWEN.as_bytes()),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let mut progress = Vec::new();
        local::prepare_ollama(def, &entry, |bytes| {
            progress.push(bytes);
            true
        })
        .unwrap();
        assert_eq!(progress, [0, 4, 10, 12, 12, 15, 15]);
        assert_eq!(
            runtime.worker.join().unwrap(),
            [json!({"model":"qwen3:1.7b","stream":true})]
        );
    }

    #[test]
    fn cancellation_during_pull_stops_before_verification() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", br#"{"models":[]}"#),
            (
                "post /api/pull ",
                b"{\"completed\":9,\"total\":10}\n{\"status\":\"success\"}\n",
            ),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        let err = local::prepare_ollama(def, &entry, |bytes| bytes < 9).unwrap_err();
        assert!(err.explanation().contains("停止"));
        assert_eq!(runtime.worker.join().unwrap().len(), 1);
    }

    #[test]
    fn one_discovery_checks_all_models_on_the_same_port_with_one_request() {
        let runtime = Runtime::new(vec![("get /api/tags ", QWEN.as_bytes())]);
        let mut inventory = local::Inventory::default();
        let (def, entry) = runtime.service(ServiceKind::Translate, "qwen3");
        inventory.check(def, &entry).unwrap();
        let (def, entry) = runtime.service(ServiceKind::Tts, "phonon");
        assert!(
            inventory
                .check(def, &entry)
                .unwrap_err()
                .contains("pull phonon")
        );
        assert!(runtime.worker.join().unwrap().is_empty());
    }

    #[test]
    fn glm_sends_a_single_base64_image_and_rejects_truncated_output() {
        let runtime = Runtime::new(vec![
            ("get /api/tags ", br#"{"models":[{"name":"glm-ocr:q8_0"}]}"#),
            (
                "post /api/chat ",
                br#"{"message":{"content":"partial"},"done_reason":"length"}"#,
            ),
        ]);
        let (def, entry) = runtime.service(ServiceKind::Recognize, "glm-ocr");
        let error = recognize::recognize(def, &entry, &NoSecrets, b"abc", Lang::ZhCn, Lang::En)
            .unwrap_err();
        assert!(error.explanation().contains("长度"));
        let sent = &runtime.worker.join().unwrap()[0];
        assert_eq!(sent["messages"][0]["images"], json!(["YWJj"]));
        assert_eq!(sent["messages"][0]["content"], "Text Recognition:\n");
        assert!(sent.get("think").is_none());
    }

    #[test]
    fn kokoro_missing_dictionary_is_actionable_and_keeps_local_paths_private() {
        for (detail, expected) in [
            ("missing /private/unidic/dicdir/mecabrc", "UniDic"),
            ("unexpected error at /private/model", "HTTP 500"),
        ] {
            let body = json!({"detail":{"error":"processing_error","message":detail}}).to_string();
            let (url, worker) = spawn_server(format!(
                "HTTP/1.1 500 Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).into_bytes());
            let def = definition(ServiceKind::Tts, "kokoro").unwrap();
            let mut entry = ServiceEntry::new(ServiceKind::Tts, "kokoro");
            let port = url::Url::parse(&url).unwrap().port().unwrap();
            entry.options.insert("port".into(), port.to_string());
            let error = tts::synthesize(def, &entry, &NoSecrets, "こんにちは", "ja").unwrap_err();
            assert!(error.explanation().contains(expected));
            assert!(!error.explanation().contains("/private/"));
            assert!(worker.join().unwrap().contains("jf_alpha"));
        }
    }

    #[test]
    fn kokoro_auto_voice_respects_language_and_speed_and_checks_wav() {
        let runtime = Runtime::new(vec![("post /v1/audio/speech ", b"invalid audio")]);
        let (def, mut entry) = runtime.service(ServiceKind::Tts, "kokoro");
        entry.options.insert("speed".into(), "1.3".into());
        let err = tts::synthesize(def, &entry, &NoSecrets, "早安", "zh").unwrap_err();
        assert!(err.explanation().contains("WAV"));
        let sent = &runtime.worker.join().unwrap()[0];
        assert_eq!(
            sent,
            &json!({"model":"kokoro", "input":"早安","voice":"zf_xiaobei","speed":1.3,"response_format":"wav","stream":false})
        );
    }
}
