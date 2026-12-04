use super::*;
#[test]
fn subagent_hook_prefers_child_then_falls_back_to_parent_transcript() {
    let mut input = json!({"hook_event_name":"SubagentStop","transcript_path":"/fixture/parent.jsonl","agent_transcript_path":"/fixture/child.jsonl"});
    assert_eq!(
        selected_transcript(&input).unwrap(),
        Some(PathBuf::from("/fixture/child.jsonl"))
    );
    input
        .as_object_mut()
        .unwrap()
        .remove("agent_transcript_path");
    assert_eq!(
        selected_transcript(&input).unwrap(),
        Some(PathBuf::from("/fixture/parent.jsonl"))
    );
    for event in ["SubagentStart", "PreCompact", "PostCompact"] {
        assert!(selected_transcript(&json!({"hook_event_name":event}))
            .unwrap()
            .is_none());
    }
    input["hook_event_name"] = json!("Stop");
    assert_eq!(
        selected_transcript(&input).unwrap(),
        Some(PathBuf::from("/fixture/parent.jsonl"))
    );
    input["hook_event_name"] = json!("unsupported");
    assert_eq!(selected_transcript(&input).unwrap(), None);
}
#[test]
fn installation_is_idempotent_and_preserves_unrelated_handlers_and_settings() {
    let original = json!({"model":"existing","permissions":{"allow":["Read"]},"disableAllHooks":false,"hooks":{"Stop":[{"matcher":"x","hooks":[{"type":"command","command":"existing","statusMessage":"other"}]}],"Notification":[{"hooks":[{"type":"command","command":"notify"}]}]}});
    let mut doc = original.clone();
    merge_settings(&mut doc, "owned", "collector hook", true).unwrap();
    let once = doc.clone();
    merge_settings(&mut doc, "owned", "collector hook", true).unwrap();
    assert_eq!(once, doc);
    assert_eq!(doc["model"], original["model"]);
    assert_eq!(doc["permissions"], original["permissions"]);
    assert_eq!(
        doc["hooks"]["Notification"],
        original["hooks"]["Notification"]
    );
    assert_eq!(doc["hooks"]["Stop"][0], original["hooks"]["Stop"][0]);
    merge_settings(&mut doc, "owned", "collector hook", false).unwrap();
    assert_eq!(doc["hooks"]["Stop"], original["hooks"]["Stop"]);
    assert!(EVENTS
        .iter()
        .filter(|e| **e != "Stop")
        .all(|e| doc["hooks"][*e].as_array().unwrap().is_empty()));
}
#[test]
fn reinstall_changes_only_this_config_identity() {
    let mut doc = json!({});
    merge_settings(&mut doc, "installation-a", "old", true).unwrap();
    merge_settings(&mut doc, "installation-b", "other", true).unwrap();
    merge_settings(&mut doc, "installation-a", "new", true).unwrap();
    assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 2);
    merge_settings(&mut doc, "installation-a", "new", false).unwrap();
    assert_eq!(doc["hooks"]["Stop"][0]["hooks"][0]["command"], "other");
}
#[test]
fn malformed_settings_fail_before_register_can_write() {
    assert!(merge_settings(&mut json!({"hooks":{"Stop":{}}}), "owned", "cmd", true).is_err());
    assert!(merge_settings(&mut json!([]), "owned", "cmd", true).is_err());
}
#[test]
fn foreign_groups_without_handler_arrays_survive_install_and_uninstall() {
    let groups = json!([{"matcher":"custom"}, {"hooks":"foreign"}]);
    let mut doc = json!({"hooks":{"Stop":groups}});
    merge_settings(&mut doc, "owned", "cmd", true).unwrap();
    assert_eq!(doc["hooks"]["Stop"][2]["hooks"][0]["command"], "cmd");
    merge_settings(&mut doc, "owned", "cmd", false).unwrap();
    assert_eq!(doc["hooks"]["Stop"], groups);
}
#[cfg(windows)]
#[test]
fn rebase_matches_whole_components_only() {
    let source = Path::new(r"C:\Users\Example");
    let suffix = r"projects\Proj\new-session.jsonl";
    assert_eq!(
        rebase_source_prefix(Path::new(r"c:\users\EXAMPLE").join(suffix), source),
        source.join(suffix)
    );
    let outside = Path::new(r"c:\users\example-other").join(suffix);
    assert_eq!(rebase_source_prefix(outside.clone(), source), outside);
}
#[test]
fn command_keeps_apostrophes_and_spaces_in_a_single_argument() {
    if !cfg!(windows) {
        assert_eq!(
            command(Path::new("/tmp/a b/bin"), Path::new("/tmp/c'd/config")),
            "'/tmp/a b/bin' hook --config '/tmp/c'\\''d/config'"
        );
    } else {
        assert!(command(Path::new("C:/a b/bin.exe"), Path::new("C:/config"))
            .contains("-EncodedCommand"));
    }
}
#[test]
fn register_backs_up_original_bytes_only_once() {
    let root = std::env::temp_dir().join(format!("workbuddy-settings-{}", std::process::id()));
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let settings = home.join("settings.json");
    let original=br#"{ "enabledPlugins": ["existing"], "hooks": {"Stop": [{"matcher":"foreign", "hooks":[]}]}}"#;
    fs::write(&settings, original).unwrap();
    let cfg = root.join("private/config.json");
    agent_logs_collector::configure(
        &cfg,
        "https://example.invalid/events".into(),
        &home,
        "fixture".into(),
    )
    .unwrap();
    register(&cfg, &home, true).unwrap();
    let mut doc: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    doc["extra"] = json!(1);
    fs::write(&settings, doc.to_string()).unwrap();
    register(&cfg, &home, true).unwrap();
    register(&cfg, &home, false).unwrap();
    let doc: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(doc["extra"], 1);
    assert_eq!(doc["enabledPlugins"], json!(["existing"]));
    assert_eq!(
        doc["hooks"]["Stop"],
        json!([{"matcher":"foreign","hooks":[]}])
    );
    assert_eq!(
        fs::read(cfg.with_file_name("settings.backup.json")).unwrap(),
        original
    );
    fs::remove_dir_all(root).unwrap();
}
