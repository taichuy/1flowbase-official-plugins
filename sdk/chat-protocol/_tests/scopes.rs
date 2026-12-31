use super::*;
#[test]
fn round_trip_scopes_choice_and_history() {
    let mut tools = vec![
        json!({"type":"namespace","name":"a","tools":[{"type":"function","name":"read","parameters":{"type":"object"}}]}),
        json!({"type":"function","function":{"name":"a__read"}}),
        json!({"type":"function","namespace":"b","function":{"name":"read"}}),
    ];
    let mut choice = json!({"type":"tool","namespace":"a","name":"read"});
    let mut history =
        json!([{"namespace":"b","name":"read","id":"x"},{"namespace":"gone","name":"read"}]);
    let aliases = Scopes::project(&mut tools, Some(&mut choice), [&mut history]).unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["function"]["parameters"]["type"], "object");
    assert_eq!(tools[0]["function"]["name"], choice["name"]);
    assert_ne!(choice["name"], "a__read");
    assert_eq!(history[0]["name"], tools[2]["function"]["name"]);
    assert_ne!(history[1]["name"], history[0]["name"]);
    assert_eq!(aliases.0.len(), 2);
    let mut call = ProviderToolCall {
        id: "x".into(),
        namespace: None,
        name: choice["name"].as_str().unwrap().into(),
        arguments: json!({}),
    };
    aliases.restore_call(&mut call);
    assert_eq!(
        (call.namespace.as_deref(), call.name.as_str()),
        (Some("a"), "read")
    );
    let mut event = ProviderStreamEvent::ToolCallDelta {
        call_id: "x".into(),
        delta: json!({"function":{"name":choice["name"]}}),
    };
    aliases.restore_event(&mut event);
    let ProviderStreamEvent::ToolCallDelta { delta, .. } = event else {
        panic!()
    };
    assert_eq!(delta, json!({"namespace":"a","function":{"name":"read"}}));
}
#[test]
fn never_guess_a_missing_or_duplicate_scope() {
    let t = json!({"type":"namespace","name":"a","tools":[{"type":"function","name":"f"}]});
    let mut choice = json!({"type":"tool","namespace":"b","name":"f"});
    assert!(Scopes::project(&mut vec![t.clone()], Some(&mut choice), []).is_err());
    assert!(Scopes::project(&mut vec![t.clone(), t], None, []).is_err());
}
#[test]
fn retired_unscoped_history_reserves_flat_and_nested_names() {
    let mut tools =
        vec![json!({"type":"namespace","name":"a","tools":[{"type":"function","name":"read"}]})];
    let mut choice = json!({"type":"tool","namespace":"a","name":"read"});
    let mut history = json!([{"id":"old","name":"a__read","arguments":{"n":1}},{"id":"nested","function":{"name":"a__read_1","arguments":"{}"}},{"namespace":"a","name":"read","id":"new"}]);
    let before = history.clone();
    let aliases = Scopes::project(&mut tools, Some(&mut choice), [&mut history]).unwrap();
    assert_eq!(
        &history.as_array().unwrap()[..2],
        &before.as_array().unwrap()[..2]
    );
    assert_eq!(choice["name"], "a__read_2");
    assert_eq!(history[2]["name"], choice["name"]);
    assert_eq!(tools[0]["function"]["name"], choice["name"]);
    assert_eq!(aliases.0["a__read_2"], ("a".into(), "read".into()));
}
