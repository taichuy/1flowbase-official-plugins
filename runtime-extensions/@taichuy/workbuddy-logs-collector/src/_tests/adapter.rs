use super::*;
use serde_json::json;

fn adapter() -> WorkBuddyAdapter {
    WorkBuddyAdapter::new("home".into(), None)
}
fn context(a: &WorkBuddyAdapter) -> WorkBuddyContext {
    a.create_context_for_path(
        Path::new("session.jsonl"),
        &json!({"type":"file-history-snapshot"}),
    )
    .unwrap()
}
fn convert(
    a: &WorkBuddyAdapter,
    c: &mut WorkBuddyContext,
    line: Value,
) -> Result<Vec<AgentLogEvent>> {
    a.convert(
        &Position {
            bytes: line.to_string().into_bytes(),
            line,
            start: 0,
            end: 0,
        },
        c,
    )
}
fn events(a: &WorkBuddyAdapter, c: &mut WorkBuddyContext, mut row: Value) -> Vec<AgentLogEvent> {
    row["timestamp"] = json!(1787730997535i64);
    let facts = convert(a, c, row.clone()).unwrap();
    assert!(facts
        .iter()
        .all(|e| e.raw == row && e.provider_code.is_none()));
    facts
}
fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("workbuddy-{name}-{}", std::process::id()))
}
#[test]
fn session_start_authorizes_a_future_transcript_but_not_a_sibling_directory() {
    use agent_logs_collector::{configure, validate_source};
    let home = temp("roots");
    let a = WorkBuddyAdapter::new(home.clone(), None);
    let cfg = configure(
        &home.join("private/config.json"),
        "https://example.invalid/events".into(),
        &home,
        "fixture".into(),
    )
    .unwrap();
    let projects = home.join("projects");
    let future = projects.join("proj/new-session.jsonl");
    assert!(!future.exists());
    assert_eq!(validate_source(&cfg, &a, &future).unwrap(), future);
    assert!(validate_source(&cfg, &a, &home.join("audit-log/x.jsonl")).is_err());
    for source in [&projects, &projects.join("proj"), &future] {
        assert_eq!(a.roots(source), [source.clone()]);
    }
    fs::remove_dir_all(home).unwrap();
}
#[test]
fn reminder_example_does_not_replace_the_user_query() {
    let reminder =
        "<system-reminder source='skill'><user_query>fake example</user_query></system-reminder>";
    assert_eq!(
        prompt(&format!(
            "{reminder}\n<user_query>real question</user_query>"
        ))
        .as_deref(),
        Some("real question")
    );
    assert_eq!(
        prompt(&format!("{reminder}\nplain question")).as_deref(),
        Some("plain question")
    );
}
#[test]
fn headers_identity_and_timestamps() {
    let a = adapter();
    let mut c = context(&a);
    assert_eq!(c.session, "session");
    assert!(a.create_context(&json!({"data":123})).is_err());
    assert_eq!(
        a.source_identity_seed(Path::new("dir/x.jsonl"), b"{}"),
        b"x:{}"
    );
    assert!(
        convert(&a, &mut c, json!({"type":"session-meta","sessionId":"new"}))
            .unwrap()
            .is_empty()
    );
    assert_eq!(c.session, "new");
    for bad in [json!(-1), json!(1.5), json!(null), json!("today")] {
        assert!(convert(&a, &mut c, json!({"timestamp":bad})).is_err());
    }
    assert_eq!(timestamp(&json!(1234)).unwrap(), "1970-01-01T00:00:01.234Z");
    assert_eq!(
        timestamp(&json!("2025-01-01T10:00:00+01:00")).unwrap(),
        "2025-01-01T10:00:00+01:00"
    );
}
#[test]
fn real_prompts_meta_and_reasoning() {
    let a = adapter();
    let mut c = context(&a);
    let f = events(
        &a,
        &mut c,
        json!({"type":"message","role":"user","providerData":{"conversationRequestId":"q","model":"model"},"reasoningEffort":"high","content":[{"type":"input_text","text":"metadata <user_query> ask </user_query><image_local_path>ignored</image_local_path>"}]}),
    );
    assert_eq!(f[0].kind, Kind::User);
    assert_eq!(f[0].content.as_deref(), Some("ask"));
    assert_eq!(f[0].source_task_id, "q");
    let f = events(
        &a,
        &mut c,
        json!({"type":"message","role":"user","id":"summary","isCompactSummary":true,"content":"summary"}),
    );
    assert!(f[0].inherited);
    assert_eq!(f[0].kind, Kind::Context);
    assert_eq!(f[0].source_task_id, "q");
    let f = events(
        &a,
        &mut c,
        json!({"type":"reasoning","rawContent":[{"type":"reasoning_text","text":"reason"}],"content":"fallback"}),
    );
    assert_eq!(f[0].phase.as_deref(), Some("reasoning"));
    assert_eq!(f[0].content.as_deref(), Some("reason"));
    assert_eq!(f[0].reasoning_effort.as_deref(), Some("high"));
    assert_eq!(prompt("<system-reminder x>one\ntwo</system-reminder> native <system-reminder>note</system-reminder>").as_deref(),Some("native"));
    let f = events(
        &a,
        &mut c,
        json!({"type":"message","role":"user","id":"next","providerData":{"model":"auto"},"content":[{"type":"image_blob_ref"}]}),
    );
    assert!(f[0].content.is_none() && f[0].model_id.is_none() && f[0].reasoning_effort.is_none());
}
#[test]
fn usage_is_inclusive_and_deduplicated_after_checkpoint_resume() {
    let a = adapter();
    let mut c = context(&a);
    events(&a, &mut c, json!({"type":"message","role":"user","id":"q"}));
    let provider = json!({"messageId":"response","rawUsage":{"prompt_tokens":23,"completion_tokens":4,"prompt_cache_hit_tokens":9,"prompt_cache_write_tokens":2}});
    let tool = json!({"type":"function_call","name":"Read","callId":"c","arguments":{"path":"f"},"providerData":provider,"message":{"usage":{"cache_read_input_tokens":0}}});
    let f = events(&a, &mut c, tool.clone());
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].kind, Kind::ToolCall);
    assert_eq!(f[0].call_id.as_deref(), Some("c"));
    assert_eq!(f[0].content.as_deref(), Some("{\"path\":\"f\"}"));
    let u = f[1].usage.as_ref().unwrap();
    assert_eq!(
        (
            u.input_tokens,
            u.output_tokens,
            u.input_cache_hit_tokens,
            u.cache_write_tokens,
            u.total_tokens
        ),
        (Some(23), Some(4), Some(9), Some(2), Some(27))
    );
    let mut c = serde_json::from_value(serde_json::to_value(c).unwrap()).unwrap();
    assert_eq!(events(&a, &mut c, tool.clone()).len(), 1);
    let final_row = json!({"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"answer"}],"providerData":provider});
    let f = events(&a, &mut c, final_row.clone());
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].phase.as_deref(), Some("final_answer"));
    assert_eq!(f[1].kind, Kind::TaskEnd);
    assert_eq!(f[1].content, f[0].content);
    events(
        &a,
        &mut c,
        json!({"type":"message","role":"user","id":"next"}),
    );
    let f = events(&a, &mut c, final_row);
    assert_eq!(f.len(), 3);
    assert_eq!(f[1].kind, Kind::Usage);
    let u=usage(&json!({"message":{"usage":{"input_tokens":8,"cache_read_input_tokens":0}},"providerData":{"usage":{"outputTokens":2}}})).unwrap();
    assert_eq!(u.input_cache_hit_tokens, Some(0));
    assert_eq!(u.total_tokens, Some(10));
}
#[test]
fn distinguishes_commentary_failure_and_cancellation() {
    let a = adapter();
    let mut c = context(&a);
    events(
        &a,
        &mut c,
        json!({"type":"message","role":"user","id":"q","message":{"model":"actual"}}),
    );
    let mut row =
        json!({"type":"message","role":"assistant","status":"completed","content":"commentary"});
    let f = events(&a, &mut c, row.clone());
    assert_eq!(f.len(), 1);
    assert!(f[0].phase.is_none());
    row["status"] = json!("aborted");
    let f = events(&a, &mut c, row.clone());
    assert_eq!(f[0].kind, Kind::Assistant);
    assert_eq!(f[1].kind, Kind::TaskEnd);
    assert_eq!(f[1].phase.as_deref(), Some("cancelled"));
    assert!(f[1].content.is_none());
    row["isApiErrorMessage"] = json!(true);
    row["providerData"] = json!({"model":"bad"});
    let f = events(&a, &mut c, row);
    assert_eq!(f[0].kind, Kind::Context);
    assert_eq!(f[0].model_id.as_deref(), Some("actual"));
    assert_eq!(f[1].kind, Kind::TaskEnd);
    assert!(f[1].phase.is_none());
}
#[test]
fn subagent_root_needs_no_fabricated_user_and_only_explicit_links() {
    let home = temp("links");
    let a = WorkBuddyAdapter::new(home.clone(), Some(home.join("subagent-parents.json")));
    let mut child = a
        .create_context_for_path(
            Path::new("session/subagents/agent-child.jsonl"),
            &json!({"type":"reasoning"}),
        )
        .unwrap();
    let row = json!({"type":"reasoning","content":"reason"});
    let f = events(&a, &mut child, row.clone());
    assert_eq!(f[0].source_task_id, "agent-child:root");
    assert!(f[0].parent_source_task_id.is_none());
    let mut parent = context(&a);
    events(
        &a,
        &mut parent,
        json!({"type":"message","role":"user","id":"q"}),
    );
    let f = events(
        &a,
        &mut parent,
        json!({"type":"function_call_result","callId":"c","output":{"agentId":"agent-child"}}),
    );
    assert_eq!(f[0].kind, Kind::ToolResult);
    assert_eq!(
        f[0].content.as_deref(),
        Some("{\"agentId\":\"agent-child\"}")
    );
    let f = events(&a, &mut child, row);
    assert_eq!(f[0].parent_source_task_id.as_deref(), Some("q"));
    let f = events(
        &a,
        &mut child,
        json!({"type":"message","role":"user","id":"child-turn"}),
    );
    assert_eq!(f[0].source_task_id, "child-turn");
    fs::remove_dir_all(home).unwrap();
}
