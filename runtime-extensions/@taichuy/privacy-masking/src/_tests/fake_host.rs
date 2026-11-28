use crate::*;
use runtime_extension_sdk::{
    PrivacyMaskingAgentFlowSubjectDto, PrivacyMaskingBuiltinRuleDescriptorDto,
    PrivacyMaskingCallerDto, PrivacyMaskingLogEntryDto, PrivacyMaskingModelInstanceSubjectDto,
    PrivacyMaskingPreviewResult, PrivacyMaskingSubjectKind, PrivacyMaskingSubjectsPage,
    PrivacyMaskingSyncReceipt, PrivacyMaskingWorkspacePolicyDto,
};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::oneshot;

pub(super) struct FakeHost {
    caller_workspace: Mutex<String>,
    pub(super) rows: Mutex<HashMap<String, Value>>,
    pub(super) synced_policies: Mutex<Vec<PrivacyMaskingWorkspacePolicyDto>>,
    pub(super) reject_next_sync: Mutex<Option<Failure>>,
    pub(super) reject_mutation: Mutex<Option<&'static str>>,
    pub(super) pause_next_sync: Mutex<Option<oneshot::Receiver<()>>>,
    events: Mutex<Vec<String>>,
    pub(super) preview_call:
        Mutex<Option<(String, Option<PrivacyMaskingWorkspacePolicyDto>, bool)>>,
    pub(super) logs_query: Mutex<Option<PrivacyMaskingLogsQuery>>,
}

impl FakeHost {
    pub(super) fn new(workspace_id: &str) -> Self {
        Self {
            caller_workspace: Mutex::new(workspace_id.to_string()),
            rows: Mutex::new(HashMap::new()),
            synced_policies: Mutex::new(Vec::new()),
            reject_next_sync: Mutex::new(None),
            reject_mutation: Mutex::new(None),
            pause_next_sync: Mutex::new(None),
            events: Mutex::new(Vec::new()),
            preview_call: Mutex::new(None),
            logs_query: Mutex::new(None),
        }
    }

    pub(super) fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    pub(super) fn set_workspace(&self, ws: &str) {
        *self.caller_workspace.lock().unwrap() = ws.to_string();
    }
}

impl PrivacyHost for FakeHost {
    fn inspect_caller(&self) -> BoxFuture<'_, Option<PrivacyMaskingCallerDto>> {
        let ws = self.caller_workspace.lock().unwrap().clone();
        Box::pin(async move {
            Ok(Some(PrivacyMaskingCallerDto {
                user_id: "user-1".into(),
                tenant_id: "tenant-1".into(),
                current_workspace_id: ws,
                is_root: true,
                effective_display_role: "root".into(),
            }))
        })
    }

    fn list_builtin_rules(&self) -> BoxFuture<'_, Vec<PrivacyMaskingBuiltinRuleDescriptorDto>> {
        Box::pin(async move {
            Ok(vec![
                PrivacyMaskingBuiltinRuleDescriptorDto {
                    builtin_code: "builtin.email".into(),
                    category: "personal".into(),
                    placeholder_kind: "EMAIL".into(),
                    default_enabled: true,
                    display_name_zh: "电子邮箱地址".into(),
                    display_name_en: "Email Addresses".into(),
                    description_zh: "邮箱".into(),
                    description_en: "Email".into(),
                },
                PrivacyMaskingBuiltinRuleDescriptorDto {
                    builtin_code: "builtin.ipv4_public".into(),
                    category: "network".into(),
                    placeholder_kind: "IP".into(),
                    default_enabled: false,
                    display_name_zh: "公网 IPv4 地址".into(),
                    display_name_en: "Public IPv4".into(),
                    description_zh: "IP".into(),
                    description_en: "IP".into(),
                },
            ])
        })
    }

    fn list_subjects(&self) -> BoxFuture<'_, PrivacyMaskingSubjectsPage> {
        Box::pin(async move {
            Ok(PrivacyMaskingSubjectsPage {
                model_provider_instances: vec![PrivacyMaskingModelInstanceSubjectDto {
                    instance_id: "inst-1".into(),
                    display_name: "OpenAI Prod".into(),
                    provider_code: "openai".into(),
                    protocol: "openai_responses".into(),
                    status: "ready".into(),
                    enabled_model_ids: vec!["gpt-4o".into()],
                }],
                agent_flows: vec![PrivacyMaskingAgentFlowSubjectDto {
                    application_id: "app-1".into(),
                    name: "Customer Support Flow".into(),
                    status: "published".into(),
                }],
            })
        })
    }

    fn sync_policy(
        &self,
        policy: PrivacyMaskingWorkspacePolicyDto,
    ) -> BoxFuture<'_, PrivacyMaskingSyncReceipt> {
        Box::pin(async move {
            self.events.lock().unwrap().push("sync_policy".into());
            let pause = self.pause_next_sync.lock().unwrap().take();
            if let Some(pause) = pause {
                pause.await.unwrap();
            }
            if let Some(error) = self.reject_next_sync.lock().unwrap().take() {
                return Err(error);
            }
            if policy
                .rules
                .iter()
                .any(|rule| rule.pattern.as_deref() == Some("["))
            {
                return Err(fail_status("privacy_custom_regex_invalid", 400));
            }
            let enabled_rule_count = policy.rules.iter().filter(|r| r.enabled).count() as u32;
            let active_subject_count =
                policy.subject_bindings.iter().filter(|b| b.enabled).count() as u32;
            let mut synced = self.synced_policies.lock().unwrap();
            synced.push(policy);
            Ok(PrivacyMaskingSyncReceipt {
                policy_version: synced.len() as i64,
                enabled_rule_count,
                active_subject_count,
            })
        })
    }

    fn preview_masking(
        &self,
        text: String,
        policy: Option<PrivacyMaskingWorkspacePolicyDto>,
        restore_output: bool,
    ) -> BoxFuture<'_, PrivacyMaskingPreviewResult> {
        Box::pin(async move {
            *self.preview_call.lock().unwrap() = Some((text.clone(), policy, restore_output));
            Ok(PrivacyMaskingPreviewResult {
                masked_text: text.replace("secret", "{{CUSTOM_abcd2345}}"),
                restored_text: restore_output.then_some(text),
                hits: vec![],
                total_hits: 1,
            })
        })
    }

    fn list_logs(&self, query: PrivacyMaskingLogsQuery) -> BoxFuture<'_, PrivacyMaskingLogsPage> {
        let ws = self.caller_workspace.lock().unwrap().clone();
        Box::pin(async move {
            *self.logs_query.lock().unwrap() = Some(query);
            Ok(PrivacyMaskingLogsPage {
                items: vec![PrivacyMaskingLogEntryDto {
                    log_id: "log-1".into(),
                    workspace_id: ws,
                    flow_run_id: None,
                    application_id: None,
                    provider_instance_id: Some("inst-1".into()),
                    subject_kind: PrivacyMaskingSubjectKind::ModelProviderInstance,
                    subject_id: "inst-1".into(),
                    subject_name: "OpenAI Prod".into(),
                    model_id: "gpt-4o".into(),
                    protocol: "openai_responses".into(),
                    restore_enabled: true,
                    hit_count: 1,
                    restored_count: 1,
                    matched_rules: vec![],
                    created_at: "2026-11-28T00:00:00Z".into(),
                }],
                next_cursor: Some("cursor-next".into()),
            })
        })
    }

    fn plugin_data(&self, operation: Value) -> BoxFuture<'_, Value> {
        Box::pin(async move {
            let op = operation["operation"].as_str().unwrap();
            assert_eq!(operation["target"]["collection_code"], "workspace_config");
            self.events.lock().unwrap().push(op.into());
            let mut rejection = self.reject_mutation.lock().unwrap();
            if *rejection == Some(op) {
                rejection.take();
                return Err(fail("plugin_data_write_failed"));
            }
            let mut rows = self.rows.lock().unwrap();
            if op == "insert" {
                let ws = operation["values"]["workspace_id"]["value"]
                    .as_str()
                    .unwrap();
                assert!(!rows.contains_key(ws), "unexpected duplicate insert");
                rows.insert(ws.into(), operation["values"].clone());
                return Ok(json!({ "affected": 1 }));
            }
            let ws = operation["filters"][0]["value"]["value"].as_str().unwrap();
            match op {
                "find_one" => {
                    Ok(json!({ "row": rows.get(ws).map(|values| json!({ "values": values })) }))
                }
                "update" => {
                    let count = if let Some(existing) = rows.get_mut(ws) {
                        existing
                            .as_object_mut()
                            .unwrap()
                            .extend(operation["values"].as_object().unwrap().clone());
                        1
                    } else {
                        0
                    };
                    Ok(json!({ "affected": count }))
                }
                "delete" => Ok(json!({ "affected": usize::from(rows.remove(ws).is_some()) })),
                _ => panic!("unexpected operation {operation}"),
            }
        })
    }
}
