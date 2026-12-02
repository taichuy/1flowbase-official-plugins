use super::*;
use serde_json::json;
const TS: &str = "2026-10-11T08:00:00Z";
fn adapter() -> ClaudeAdapter {
    ClaudeAdapter {
        client_home: PathBuf::from("/synthetic/.claude"),
    }
}
fn record(row: Value) -> Position {
    Position {
        line: row,
        start: 50,
        end: 10000,
        bytes: vec![],
    }
}
fn user(id: &str, content: Value) -> Value {
    json!({"type":"user","sessionId":"session","uuid":id,"timestamp":TS,"message":{"role":"user","content":content}})
}
fn convert(a: &ClaudeAdapter, c: &mut ClaudeContext, row: Value) -> Vec<AgentLogEvent> {
    a.convert(&record(row), c).unwrap()
}
#[test]
fn every_native_block_and_usage_share_the_real_prompt_turn() {
    let a = adapter();
    let prompt = user("prompt-uuid", json!("please read a file"));
    let mut c = a.create_context(&prompt).unwrap();
    convert(&a, &mut c, prompt);
    let row = json!({"type":"assistant","sessionId":"session","uuid":"assistant-a","parentUuid":"prompt-uuid","timestamp":TS,"message":{"id":"response","model":"source-model","role":"assistant","content":[{"type":"thinking","thinking":"reasoning","signature":"native-signature"},{"type":"text","text":"checking"},{"type":"tool_use","id":"call-a","name":"Read","input":{"file_path":"/fixture/a"}},{"type":"tool_use","id":"call-b","name":"Bash","input":{"command":"true"}},{"type":"redacted_thinking","data":"private-native-data"}],"usage":{"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":10}}});
    let facts = convert(&a, &mut c, row.clone());
    assert_eq!(facts.len(), 6);
    assert!(facts.iter().all(|e| e.source_task_id == "prompt-uuid"
        && e.source_session_id == "session"
        && e.raw == row));
    assert_eq!(facts[0].kind, Kind::Assistant);
    assert_eq!(facts[0].phase.as_deref(), Some("reasoning"));
    assert_eq!(facts[2].call_id.as_deref(), Some("call-a"));
    assert_eq!(facts[3].call_id.as_deref(), Some("call-b"));
    assert_eq!(facts[4].phase.as_deref(), Some("redacted_reasoning"));
    let usage = facts[5].usage.as_ref().unwrap();
    assert_eq!(usage.input_tokens, Some(140));
    assert_eq!(usage.basis, AgentLogUsageBasis::Cumulative);
    assert_eq!(usage.response_id.as_deref(), Some("response"));
    assert_eq!(usage.input_cache_hit_tokens, Some(30));
    assert_eq!(usage.cache_write_tokens, Some(10));
    assert_eq!(usage.total_tokens, None);
    let result = user(
        "tool-result-uuid",
        json!([{"type":"tool_result","tool_use_id":"call-a","content":[{"type":"text","text":"file"}]},{"type":"tool_result","tool_use_id":"call-b","content":"done","is_error":true}]),
    );
    let facts = convert(&a, &mut c, result);
    assert_eq!(facts.len(), 2);
    assert!(facts
        .iter()
        .all(|e| e.source_task_id == "prompt-uuid" && e.kind == Kind::ToolResult));
    assert_eq!(facts[1].phase.as_deref(), Some("error"));
    let facts = convert(&a, &mut c, user("followup-uuid", json!("continue")));
    assert_eq!(facts[0].source_task_id, "followup-uuid");
    assert_eq!(facts[0].model_id, None);
}
#[test]
fn initial_snapshot_meta_and_compact_context_do_not_create_fake_turns() {
    let a = adapter();
    let mut c = a
        .create_context(&json!({"type":"file-history-snapshot","messageId":"snapshot"}))
        .unwrap();
    assert!(convert(
        &a,
        &mut c,
        json!({"type":"file-history-snapshot","messageId":"snapshot"})
    )
    .is_empty());
    let mut meta = user("meta", json!("injected"));
    meta["isMeta"] = json!(true);
    assert!(convert(&a, &mut c, meta)[0].source_task_id.is_empty());
    convert(&a, &mut c, user("real", json!("real prompt")));
    let mut compact = user("summary", json!("summary"));
    compact["isCompactSummary"] = json!(true);
    let fact = &convert(&a, &mut c, compact)[0];
    assert!(fact.inherited);
    assert_eq!(fact.source_task_id, "real");
    assert!(a.create_context(&json!({"type":"unsupported"})).is_err());
}
#[test]
fn terminal_requires_native_proof_and_transcript_timestamp() {
    let a = adapter();
    let prompt = user("turn", json!("prompt"));
    let mut c = a.create_context(&prompt).unwrap();
    convert(&a, &mut c, prompt);
    let mut row = json!({"type":"assistant","sessionId":"session","timestamp":TS,"message":{"content":[{"type":"text","text":"done"}],"stop_reason":null}});
    assert!(!convert(&a, &mut c, row.clone())
        .iter()
        .any(|e| e.kind == Kind::TaskEnd));
    row["message"]["stop_reason"] = json!("end_turn");
    assert!(convert(&a, &mut c, row.clone())
        .iter()
        .any(|e| e.kind == Kind::TaskEnd));
    row["timestamp"] = json!("bad");
    assert!(a.convert(&record(row), &mut c).is_err());
    let facts = convert(
        &a,
        &mut c,
        json!({"type":"system","subtype":"turn_duration","sessionId":"session","timestamp":TS,"durationMs":120}),
    );
    assert_eq!(facts[0].kind, Kind::TaskEnd);
    assert_eq!(facts[0].source_task_id, "turn");
}
#[test]
fn custom_file_and_native_home_roots_remain_targeted() {
    let a = adapter();
    assert_eq!(
        a.roots(&a.client_home),
        vec![a.client_home.join("projects")]
    );
    assert_eq!(
        a.roots(Path::new("/fixture/current.jsonl")),
        vec![PathBuf::from("/fixture/current.jsonl")]
    );
}

#[test]
fn inclusive_input_preserves_unknown_and_rejects_overflow() {
    assert_eq!(inclusive_input(Some(3), Some(5), Some(7)), Some(15));
    assert_eq!(inclusive_input(None, Some(5), Some(7)), None);
    assert_eq!(inclusive_input(Some(3), None, Some(7)), None);
    assert_eq!(inclusive_input(Some(3), Some(5), None), None);
    assert_eq!(inclusive_input(Some(i64::MAX), Some(1), Some(0)), None);
    assert_eq!(
        inclusive_input(Some(9_007_199_254_740_991), Some(1), Some(0)),
        None
    );
}

#[test]
fn anthropic_usage_input_includes_read_and_creation_cache() {
    let adapter = adapter();
    let first = user("prompt-usage", json!("usage"));
    let mut context = adapter.create_context(&first).unwrap();
    adapter.convert(&record(first), &mut context).unwrap();
    let row = json!({"type":"assistant","sessionId":"session","uuid":"assistant-usage","timestamp":TS,
        "message":{"id":"response-usage","role":"assistant","content":[{"type":"text","text":"answer"}],
        "usage":{"input_tokens":3,"output_tokens":2,"cache_read_input_tokens":5,"cache_creation_input_tokens":7}}});
    let facts = adapter.convert(&record(row), &mut context).unwrap();
    let usage = facts.iter().find_map(|fact| fact.usage.as_ref()).unwrap();
    assert_eq!(usage.input_tokens, Some(15));
    assert_eq!(usage.input_cache_hit_tokens, Some(5));
    assert_eq!(usage.cache_write_tokens, Some(7));
}

#[test]
fn native_meta_compact_and_api_error_do_not_become_user_or_success() {
    let rows: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/source-classification.json")).unwrap();
    let a = adapter();
    let mut c = a.create_context(&rows[0]).unwrap();
    let user_facts = convert(&a, &mut c, rows[0].clone());
    assert_eq!(user_facts[0].kind, Kind::User);
    c.model = Some("real-model".into());
    let meta = convert(&a, &mut c, rows[1].clone());
    assert_eq!(meta[0].kind, Kind::Context);
    assert_eq!(meta[0].source_task_id, "real");
    let compact = convert(&a, &mut c, rows[2].clone());
    assert_eq!(compact[0].kind, Kind::Context);
    assert!(compact[0].inherited);
    let error = convert(&a, &mut c, rows[3].clone());
    assert_eq!(c.model.as_deref(), Some("real-model"));
    assert!(error
        .iter()
        .all(|fact| fact.raw == rows[3] && fact.model_id.as_deref() == Some("real-model")));
    assert_eq!(error[0].kind, Kind::Context);
    assert_eq!(error[0].phase.as_deref(), Some("api_error"));
    let terminal = error.last().unwrap();
    assert_eq!(terminal.kind, Kind::TaskEnd);
    assert_eq!(terminal.phase.as_deref(), Some("error"));
    assert!(!error
        .iter()
        .any(|fact| fact.phase.as_deref() == Some("final_answer") || fact.kind == Kind::Usage));
    let duration = convert(
        &a,
        &mut c,
        json!({"type":"system","subtype":"turn_duration",
        "sessionId":"session","timestamp":TS,"durationMs":1}),
    );
    assert_eq!(duration[0].phase.as_deref(), Some("error"));
    convert(&a, &mut c, user("next", json!("next input")));
    assert!(!c.terminal_failure);
}

#[test]
fn synthetic_model_without_native_api_error_cannot_replace_real_model() {
    let a = adapter();
    let prompt = user("real", json!("prompt"));
    let mut c = a.create_context(&prompt).unwrap();
    convert(&a, &mut c, prompt);
    c.model = Some("real-model".into());
    convert(
        &a,
        &mut c,
        json!({"type":"assistant","sessionId":"session","timestamp":TS,
        "message":{"model":"<synthetic>","content":[{"type":"text","text":"diagnostic"}]}}),
    );
    assert_eq!(c.model.as_deref(), Some("real-model"));
}

#[test]
fn cli_transcript_noise_cannot_open_turns() {
    let a = adapter();
    let p = user("real", json!("explain <command-name>/model</command-name>"));
    let mut c = a.create_context(&p).unwrap();
    assert_eq!(convert(&a, &mut c, p)[0].kind, Kind::User);
    for content in [
        json!("<command-name>/model</command-name>\n<command-args/>"),
        json!("<local-command-stdout>ok</local-command-stdout>"),
        json!("<local-command-caveat>note</local-command-caveat>"),
        json!([{"type":"text","text":"[Request interrupted by user]"}]),
    ] {
        let raw = user("noise", content);
        let e = convert(&a, &mut c, raw.clone());
        assert_eq!(e[0].kind, Kind::Context);
        assert_eq!(e[0].source_task_id, "real");
        assert_eq!(e[0].raw, raw);
    }
}
#[test]
fn streamed_answer_requires_completion_and_survives_checkpoint() {
    let a = adapter();
    let p = user("turn", json!("ask"));
    let mut c = a.create_context(&p).unwrap();
    convert(&a, &mut c, p);
    let msg = |content: Value, stop: Value| json!({"type":"assistant","timestamp":TS,"message":{"content":content,"stop_reason":stop}});
    let end = json!({"type":"system","subtype":"turn_duration","timestamp":TS});
    for content in [json!("first"), json!([{"type":"text","text":"last"}])] {
        assert!(convert(&a, &mut c, msg(content, Value::Null))
            .iter()
            .all(|e| e.phase.as_deref() != Some("final_answer")));
    }
    let mut c = serde_json::from_value(serde_json::to_value(c).unwrap()).unwrap();
    let events = convert(&a, &mut c, end.clone());
    assert!(events.iter().any(|e| e.kind == Kind::Assistant
        && e.phase.as_deref() == Some("final_answer")
        && e.content.as_deref() == Some("last")));
    assert_eq!(events.last().unwrap().kind, Kind::TaskEnd);
    convert(&a, &mut c, msg(json!("planning"), Value::Null));
    convert(
        &a,
        &mut c,
        msg(
            json!([{"type":"tool_use","name":"read"}]),
            json!("tool_use"),
        ),
    );
    assert_eq!(convert(&a, &mut c, end).len(), 1);
    assert_eq!(
        convert(&a, &mut c, msg(json!("done"), json!("end_turn")))[0]
            .phase
            .as_deref(),
        Some("final_answer")
    );
}

#[test]
fn empty_end_turn_confirms_pending_answer_exactly_once() {
    let a = adapter();
    let prompt = user("turn", json!("ask"));
    let mut c = a.create_context(&prompt).unwrap();
    convert(&a, &mut c, prompt);
    let frames = [
        json!({"type":"assistant","timestamp":TS,"message":{"content":[{"type":"text","text":"answer"}],"stop_reason":null}}),
        json!({"type":"assistant","timestamp":TS,"message":{"content":[],"stop_reason":"end_turn"}}),
        json!({"type":"system","subtype":"turn_duration","timestamp":TS}),
    ];
    for (index, frame) in frames.into_iter().enumerate() {
        let facts = convert(&a, &mut c, frame);
        let answers: Vec<_> = facts
            .iter()
            .filter(|f| f.phase.as_deref() == Some("final_answer"))
            .map(|f| (f.kind, f.content.as_deref()))
            .collect();
        if index == 1 {
            assert_eq!(answers, [(Kind::Assistant, Some("answer"))]);
        } else {
            assert!(answers.is_empty());
        }
    }
}
