use crate::*;
use runtime_extension_sdk::{
    PluginDataFilter, PluginDataFilterOperator, PluginDataRow, PluginDataTarget, PluginDataValue,
};
use runtime_extension_sdk::{
    PrivacyMaskingAgentFlowSubjectDto, PrivacyMaskingBuiltinRuleDescriptorDto,
    PrivacyMaskingCallerDto, PrivacyMaskingLogEntryDto, PrivacyMaskingModelInstanceSubjectDto,
    PrivacyMaskingPreviewResult, PrivacyMaskingSubjectKind, PrivacyMaskingSubjectsPage,
    PrivacyMaskingSyncReceipt, PrivacyMaskingWorkspacePolicyDto,
};
use std::collections::{BTreeMap, HashMap};

type Row = BTreeMap<String, PluginDataValue>;
type Tables = HashMap<String, Vec<Row>>;
use std::sync::Mutex;

pub(super) struct FakeHost {
    caller_workspace: Mutex<String>,
    pub(super) rows: Mutex<Tables>,
    pub(super) synced_policies: Mutex<Vec<PrivacyMaskingWorkspacePolicyDto>>,
    pub(super) reject_next_sync: Mutex<Option<Failure>>,
    pub(super) reject_write: Mutex<Option<Box<dyn FnMut(&[PluginDataOperation]) -> bool + Send>>>,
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
            reject_write: Mutex::new(None),
            preview_call: Mutex::new(None),
            logs_query: Mutex::new(None),
        }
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
            if let Some(error) = self.reject_next_sync.lock().unwrap().take() {
                return Err(error);
            }
            let enabled_rule_count = policy.rules.iter().filter(|r| r.enabled).count() as u32;
            let active_subject_count =
                policy.subject_bindings.iter().filter(|b| b.enabled).count() as u32;
            let mut snapshots = self.synced_policies.lock().unwrap();
            snapshots.push(policy);
            Ok(PrivacyMaskingSyncReceipt {
                policy_version: snapshots.len() as i64,
                enabled_rule_count,
                active_subject_count,
            })
        })
    }

    fn plugin_data(
        &self,
        operations: Vec<PluginDataOperation>,
    ) -> BoxFuture<'_, Vec<PluginDataOperationResult>> {
        use PluginDataOperation::*;
        use PluginDataOperationResult::*;
        Box::pin(async move {
            PluginDataRequest {
                idempotency_key: None,
                operations: operations.clone(),
            }
            .validate()
            .unwrap();
            let mut failure = self.reject_write.lock().unwrap();
            if failure.as_mut().is_some_and(|fail| fail(&operations)) {
                *failure = None;
                return Err(fail_status("test_storage_failure", 503));
            }
            let mut tables = self.rows.lock().unwrap();
            let mut results = Vec::new();
            for op in operations {
                let (Find { ref target, .. }
                | FindOne { ref target, .. }
                | Upsert { ref target, .. }
                | Delete { ref target, .. }) = op
                else {
                    panic!("unexpected operation: {op:?}")
                };
                let PluginDataTarget::OwnedCollection { collection_code } = target else {
                    panic!("unexpected target")
                };
                let collection_code = collection_code.clone();
                // System-bound owned collections share one physical table across callers.
                let table_key = collection_code.clone();
                let outcome = match op {
                    Find {
                        fields,
                        filters,
                        order,
                        page,
                        ..
                    } => {
                        assert!(!order.is_empty());
                        let mut found = tables
                            .get(&table_key)
                            .into_iter()
                            .flatten()
                            .filter(|row| matches(row, &filters))
                            .collect::<Vec<_>>();
                        found.sort_by_cached_key(|row| {
                            order
                                .iter()
                                .map(|item| match &row[&item.field] {
                                    PluginDataValue::String(s) => s.clone(),
                                    _ => panic!("unexpected order field"),
                                })
                                .collect::<Vec<_>>()
                        });
                        Rows {
                            rows: found
                                .into_iter()
                                .skip(page.offset as usize)
                                .take(page.limit as usize)
                                .map(|row| project(row, &fields))
                                .collect(),
                        }
                    }
                    FindOne {
                        fields, filters, ..
                    } => OptionalRow {
                        row: tables
                            .get(&table_key)
                            .into_iter()
                            .flatten()
                            .find(|row| matches(row, &filters))
                            .map(|row| project(row, &fields)),
                    },
                    Upsert {
                        identity, values, ..
                    } => {
                        let rows = tables.entry(table_key).or_default();
                        if let Some(row) = rows.iter_mut().find(|row| {
                            identity
                                .iter()
                                .all(|(key, value)| row.get(key) == Some(value))
                        }) {
                            row.extend(values);
                        } else {
                            let mut row = identity;
                            row.extend(values);
                            let required: &[&str] = match collection_code.as_str() {
                                "workspace_settings" => &[
                                    "workspace_id",
                                    "enabled",
                                    "allowlist",
                                    "revision",
                                    "published_revision",
                                    "migration_version",
                                ],
                                "workspace_config" => {
                                    &["workspace_id", "policy_json", "config_updated_at"]
                                }
                                "rules" => &["workspace_id", "rule_id", "definition"],
                                "subject_bindings" => &[
                                    "workspace_id",
                                    "subject_kind",
                                    "subject_id",
                                    "selection_revision",
                                    "definition",
                                ],
                                "subject_rule_associations" => &[
                                    "workspace_id",
                                    "subject_kind",
                                    "subject_id",
                                    "selection_revision",
                                    "rule_id",
                                ],
                                _ => &[],
                            };
                            assert!(required.iter().all(|&key| row
                                .get(key)
                                .is_some_and(|value| *value != PluginDataValue::Null)));
                            rows.push(row);
                        }
                        Mutation { affected: 1 }
                    }
                    Delete { filters, .. } => {
                        let mut affected = 0;
                        assert!(!filters.is_empty());
                        if let Some(rows) = tables.get_mut(&table_key) {
                            let count = rows.len();
                            rows.retain(|row| !matches(row, &filters));
                            affected = count - rows.len();
                        }
                        Mutation {
                            affected: affected as u64,
                        }
                    }
                    _ => unreachable!(),
                };
                results.push(outcome);
            }
            Ok(results)
        })
    }

    fn preview_masking(
        &self,
        text: String,
        policy: Option<PrivacyMaskingWorkspacePolicyDto>,
        restore_output: bool,
    ) -> BoxFuture<'_, PrivacyMaskingPreviewResult> {
        Box::pin(async move {
            if policy
                .as_ref()
                .is_some_and(|p| p.rules.iter().any(|r| r.pattern.as_deref() == Some("[")))
            {
                return Err(fail_status("privacy_custom_regex_invalid", 400));
            }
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
}

fn matches(row: &Row, filters: &[PluginDataFilter]) -> bool {
    filters.iter().all(|f| match f.operator {
        PluginDataFilterOperator::Equal => row.get(&f.field) == f.value.as_ref(),
        PluginDataFilterOperator::NotEqual => row.get(&f.field) != f.value.as_ref(),
        _ => panic!("unexpected operator"),
    })
}
fn project(row: &Row, fields: &[String]) -> PluginDataRow {
    PluginDataRow {
        values: fields
            .iter()
            .map(|field| {
                (
                    field.clone(),
                    row.get(field).cloned().unwrap_or(PluginDataValue::Null),
                )
            })
            .collect(),
    }
}
