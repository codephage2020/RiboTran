//! Real stdio pipes and the bundled OCR engine. No desktop or network service.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

#[test]
fn ping_cancel_and_recover_during_long_ocr() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ribotran"));
    command.env_clear().current_dir(home.path());
    #[cfg(windows)]
    command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
    for key in [
        "HOME",
        "CFFIXED_USER_HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TMPDIR",
        "TMP",
        "TEMP",
        "RIBOTRAN_CONFIG_DIR",
    ] {
        command.env(key, home.path());
    }
    let mut child = command
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();

    // Judge responsiveness by reply order. An independent watchdog covers
    // both blocking pipe ends and process shutdown.
    let client = thread::spawn(move || {
        let mut send = |message: Value| writeln!(input, "{message}").unwrap();
        let mut read = |id: Value| {
            let line = replies.next().expect("premature MCP EOF").unwrap();
            let mut reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["jsonrpc"], "2.0");
            assert_eq!(reply["id"], id);
            reply["result"].take()
        };
        send(json!({"jsonrpc":"2.0","id":0,"method":"initialize",
            "params":{"protocolVersion":"2025-11-25"}}));
        assert_eq!(read(json!(0))["protocolVersion"], "2025-11-25");
        send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));

        let image = STANDARD.encode(include_bytes!("../../../tests/ocr/long-scroll.png"));
        let ocr = |id: u64| {
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"ribotran_ocr","arguments":{
                "service":"rapid","local_only":true,"image_base64":image}}})
        };
        // The ping must overtake the long request. Only the numeric ID
        // should be cancelled. The queued string ID must still run.
        send(ocr(1));
        send(json!({"jsonrpc":"2.0","id":"1","method":"tools/call",
            "params":{"name":"ribotran_detect","arguments":{"text":"A short English sentence."}}}));
        send(json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
        assert_eq!(read(json!(2)), json!({}));
        send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}));

        assert!(read(json!("1"))["structuredContent"].is_object());

        // Submit the same image after recovery. Close stdin and require the
        // ping, then a real OCR result, then EOF without any late response.
        send(ocr(3));
        send(json!({"jsonrpc":"2.0","id":4,"method":"ping"}));
        drop(input);
        assert_eq!(read(json!(4)), json!({}));
        let result = read(json!(3));
        assert!(
            result["structuredContent"]["text"]
                .as_str()
                .is_some_and(|s| s.chars().count() > 500)
        );
        assert!(replies.next().is_none(), "unexpected late MCP output");
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("MCP pipe test timed out");
        }
        thread::sleep(Duration::from_millis(25));
    }
    client.join().unwrap();
    assert!(child.wait().unwrap().success());
}
