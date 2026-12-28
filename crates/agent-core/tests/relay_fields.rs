//! Fields a relay adds to the items it streams back are not replayed.
//!
//! The ticket (gpt-6.2-astra over a Responses relay, 2026-12-09): one assistant
//! item came back with `"SSE-Keep-Alive": true`. The engine kept the item as
//! it was and sent it with every later request; the upstream refused each of
//! them with a bare 400 ("The request could not be processed. Please check
//! the request parameters."), at any size, before and after a compaction,
//! until the conversation lost the item.

#[path = "support/fake_model.rs"]
mod fake_model;

use fake_model::{read_request_body, setup, temp_dir};
use lynshen_agent_core::{AgentCore, AgentEvent, ApprovalMode};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const REFUSAL: &str = r#"{"error":{"code":"invalid_request","message":"The request could not be processed. Please check the request parameters.","type":"invalid_request_error","param":null}}"#;

/// A key no Responses API field is spelled like (lowercase snake_case).
fn foreign_key(value: &Value) -> Option<String> {
    let is_field = |key: &str| {
        key.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    let items = value["input"].as_array()?;
    for item in items {
        let map = item.as_object()?;
        let parts = ["content", "summary", "output"]
            .iter()
            .filter_map(|key| map.get(*key).and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_object);
        for key in map.keys().chain(parts.flat_map(|part| part.keys())) {
            if !is_field(key) {
                return Some(key.clone());
            }
        }
        if map.get("type").and_then(Value::as_str) == Some("reasoning") {
            for key in ["duration", "source", "started_at", "status", "text"] {
                if map.contains_key(key) {
                    return Some(key.to_string());
                }
            }
        }
    }
    None
}

/// The relay: its first answer carries the stray field on each item; it
/// refuses, as the real one did, any request that sends such a field back.
fn start_relay(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let seen = Arc::clone(&seen);
            thread::spawn(move || {
                let body = read_request_body(&mut stream);
                let first = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(body.clone());
                    seen.len() == 1
                };
                if foreign_key(&body).is_some() {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{REFUSAL}",
                        REFUSAL.len()
                    );
                    return;
                }
                let items = if first {
                    vec![
                        json!({ "type": "reasoning", "summary": [{ "type": "summary_text", "text": "look first", "SSE-Keep-Alive": true }],
                                "encrypted_content": "opaque", "duration": 3 }),
                        json!({ "type": "message", "role": "assistant", "phase": "commentary", "status": "completed",
                                "SSE-Keep-Alive": true,
                                "content": [{ "type": "output_text", "text": "Reading the notes.", "annotations": [] }] }),
                        json!({ "type": "function_call", "call_id": "call_1", "name": "read",
                                "arguments": json!({ "path": "notes.txt" }).to_string(), "SSE-Keep-Alive": true }),
                    ]
                } else {
                    vec![json!({ "type": "message", "role": "assistant",
                                 "content": [{ "type": "output_text", "text": "all done" }] })]
                };
                let mut out = String::new();
                for item in items {
                    if let Some(text) = item["content"][0]["text"].as_str() {
                        let delta = json!({ "type": "response.output_text.delta", "delta": text });
                        out.push_str(&format!("data: {delta}\n\n"));
                    }
                    let done = json!({ "type": "response.output_item.done", "item": item });
                    out.push_str(&format!("data: {done}\n\n"));
                }
                let completed = json!({ "type": "response.completed", "response": {
                    "usage": { "input_tokens": 100, "output_tokens": 1 } } });
                out.push_str(&format!("data: {completed}\n\n"));
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{out}"
                );
            });
        }
    });
    format!("http://{address}/v1")
}

/// config.json pointed at the relay, until dropped.
struct Relay {
    config: PathBuf,
    original: String,
}

impl Relay {
    fn start(seen: Arc<Mutex<Vec<Value>>>) -> Self {
        let config = PathBuf::from(std::env::var("HOME").unwrap())
            .join(".lynshen")
            .join("config.json");
        let original = fs::read_to_string(&config).unwrap();
        let mut changed: Value = serde_json::from_str(&original).unwrap();
        changed["base_url"] = json!(start_relay(seen));
        changed["protocol"] = json!("responses");
        changed["models"] = json!([{
            "name": "fake-model", "context_window": 400_000, "max_output_tokens": 4096,
            "reasoning_efforts": ["low", "high"]
        }]);
        changed["reasoning_effort"] = json!("high");
        fs::write(&config, changed.to_string()).unwrap();
        Self { config, original }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = fs::write(&self.config, &self.original);
    }
}

fn pump(core: &mut AgentCore) -> Vec<AgentEvent> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        let batch = core.poll_events();
        let ready = batch
            .iter()
            .any(|event| matches!(event, AgentEvent::Status(status) if status == "ready"));
        seen.extend(batch);
        if ready {
            return seen;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out");
}

#[test]
fn a_field_a_relay_added_to_an_item_is_not_sent_back() {
    let _guard = setup();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let relay = Relay::start(Arc::clone(&seen));
    let dir = temp_dir("relay-fields");
    fs::write(dir.join("notes.txt"), "the notes\n").unwrap();
    let mut core = AgentCore::open(dir.clone()).unwrap();
    core.set_approval_mode(ApprovalMode::FullAccess);

    core.submit_user_message("read the notes".to_string());
    let events = pump(&mut core);

    let errors: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Error(error) => Some(error.clone()),
            _ => None,
        })
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::AssistantDelta(text) if text.contains("all done"))),
        "the turn did not finish"
    );

    // The second request replays the first answer's items, without the field
    // and with everything the API reads from them.
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "one request per round, no failed one");
    let replay = &seen[1];
    assert_eq!(foreign_key(replay), None);
    let input = replay["input"].as_array().unwrap();
    let reasoning = input
        .iter()
        .find(|item| item["type"] == "reasoning")
        .unwrap();
    assert_eq!(reasoning["encrypted_content"], "opaque");
    assert_eq!(reasoning["summary"][0]["text"], "look first");
    assert!(reasoning.get("duration").is_none());
    let commentary = input
        .iter()
        .find(|item| item["role"] == "assistant")
        .unwrap();
    assert_eq!(commentary["phase"], "commentary");
    assert_eq!(commentary["content"][0]["text"], "Reading the notes.");
    let call = input
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap();
    assert_eq!(call["call_id"], "call_1");
    assert!(input
        .iter()
        .any(|item| item["type"] == "function_call_output" && item["call_id"] == "call_1"));
    drop(seen);
    drop(relay);
}
