//! Plugin-owned editing state. Only the complete policy snapshot crosses into the Host kernel.
mod data;

use crate::{fail, fail_status, workspace_lock::WorkspaceLock, PrivacyHost, Result};
use data::*;
use runtime_extension_sdk::{
    PluginDataOperation as Op, PluginDataValue as Data, PrivacyMaskingBuiltinRuleDescriptorDto,
    PrivacyMaskingRuleDto, PrivacyMaskingRuleKind, PrivacyMaskingSubjectBindingDto,
    PrivacyMaskingSubjectKind, PrivacyMaskingWorkspacePolicyDto,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use uuid::Uuid;

type Policy = PrivacyMaskingWorkspacePolicyDto;
type Rule = PrivacyMaskingRuleDto;
type Binding = PrivacyMaskingSubjectBindingDto;
type Subject = (PrivacyMaskingSubjectKind, String);
const MIGRATION_VERSION: i64 = 1;
const INITIAL_REVISION: i64 = 1;
const MIGRATION_SELECTION: &str = "migration_v1";

pub(crate) async fn require_workspace_id(host: &dyn PrivacyHost) -> Result<String> {
    let caller = host
        .inspect_caller()
        .await?
        .ok_or_else(|| fail_status("privacy_masking_caller_required", 401))?;
    let ws = caller.current_workspace_id.trim();
    if ws.is_empty() {
        return Err(fail_status("privacy_masking_workspace_required", 400));
    }
    Ok(ws.into())
}

pub(crate) struct LoadedWorkspacePolicy {
    pub workspace_id: String,
    _lock: WorkspaceLock,
    revision: i64,
    published_revision: i64,
    pub policy: Policy,
    pub builtin_catalog: Vec<PrivacyMaskingBuiltinRuleDescriptorDto>,
}

#[derive(Serialize)]
pub(crate) struct Publication {
    saved: bool,
    pending: bool,
    revision: i64,
    published_revision: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
    #[serde(skip)]
    pub sync: Option<Value>,
}

#[derive(Clone, Copy)]
pub(crate) enum Edit<'a> {
    Settings,
    PutRule(&'a Rule),
    DeleteRule(&'a str),
    PutBinding(&'a Binding),
    DeleteBinding(PrivacyMaskingSubjectKind, &'a str),
}

fn rule_identity(workspace: &str, id: &str) -> Row {
    let mut key = workspace_identity(workspace);
    key.insert("rule_id".into(), text(id));
    key
}
fn subject_identity(workspace: &str, kind: PrivacyMaskingSubjectKind, id: &str) -> Row {
    let mut key = workspace_identity(workspace);
    key.extend(fields([
        ("subject_kind", text(kind.as_str())),
        ("subject_id", text(id)),
    ]));
    key
}
fn subject(row: &Row) -> Result<Subject> {
    let kind = PrivacyMaskingSubjectKind::parse(&strings(row, "subject_kind")?)
        .ok_or_else(|| fail("plugin_data_policy_corrupt"))?;
    Ok((kind, strings(row, "subject_id")?))
}
fn definition(row: &Row) -> Result<Value> {
    match row.get("definition") {
        Some(Data::Json(value)) => Ok(value.clone()),
        _ => Err(fail("plugin_data_policy_corrupt")),
    }
}
fn numeric(row: &Row, key: &str) -> Result<Option<i64>> {
    match row.get(key) {
        Some(Data::Number(n)) => n
            .parse()
            .map(Some)
            .map_err(|_| fail("plugin_data_policy_corrupt")),
        None | Some(Data::Null) => Ok(None),
        _ => Err(fail("plugin_data_policy_corrupt")),
    }
}
async fn settings(host: &dyn PrivacyHost, workspace: &str) -> Result<Row> {
    find_one(
        host,
        SETTINGS,
        &[
            "migration_version",
            "revision",
            "published_revision",
            "enabled",
            "allowlist",
        ],
        workspace_identity(workspace),
    )
    .await
}

async fn legacy(host: &dyn PrivacyHost, workspace: &str) -> Result<Option<Policy>> {
    let row = find_one(
        host,
        LEGACY,
        &["policy_json"],
        workspace_identity(workspace),
    )
    .await?;
    match row.get("policy_json") {
        Some(Data::String(raw)) if raw.is_empty() => Ok(None),
        Some(Data::String(raw)) => {
            let value =
                serde_json::from_str(raw).map_err(|_| fail("plugin_data_policy_corrupt"))?;
            parse_snapshot(value).map(Some)
        }
        None | Some(Data::Null) => Ok(None),
        _ => Err(fail("plugin_data_policy_corrupt")),
    }
}

pub(crate) fn parse_snapshot(value: Value) -> Result<Policy> {
    if !["enabled", "rules", "subject_bindings"]
        .iter()
        .all(|key| value.get(key).is_some())
    {
        return Err(fail_status("privacy_policy_snapshot_invalid", 400));
    }
    serde_json::from_value(value).map_err(|_| fail_status("privacy_policy_snapshot_invalid", 400))
}

pub(crate) async fn read_workspace_policy(host: &dyn PrivacyHost) -> Result<LoadedWorkspacePolicy> {
    open_workspace_policy(host, false).await
}

pub(crate) async fn load_workspace_policy(host: &dyn PrivacyHost) -> Result<LoadedWorkspacePolicy> {
    open_workspace_policy(host, true).await
}

async fn open_workspace_policy(
    host: &dyn PrivacyHost,
    migrate_legacy: bool,
) -> Result<LoadedWorkspacePolicy> {
    let workspace_id = require_workspace_id(host).await?;
    let _lock = WorkspaceLock::acquire(&workspace_id).await?;
    let builtin_catalog = host.list_builtin_rules().await?;
    let config = settings(host, &workspace_id).await?;
    let mut policy = match numeric(&config, "migration_version")? {
        Some(MIGRATION_VERSION) => read_normalized(host, &workspace_id, &config).await?,
        None => match legacy(host, &workspace_id).await? {
            Some(mut policy) if migrate_legacy => {
                validate_snapshot(&mut policy, &builtin_catalog)?;
                let policy = persist_validated_snapshot(
                    host,
                    &workspace_id,
                    &builtin_catalog,
                    policy,
                    &[],
                    true,
                )
                .await?;
                return Ok(LoadedWorkspacePolicy {
                    workspace_id,
                    _lock,
                    policy,
                    builtin_catalog,
                    revision: INITIAL_REVISION,
                    published_revision: 0,
                });
            }
            Some(mut policy) => {
                // A read-only contribution can project legacy data, not consume it.
                validate_snapshot(&mut policy, &builtin_catalog)?;
                sort_bindings(&mut policy);
                policy
            }
            None => Policy {
                enabled: true,
                ..Default::default()
            },
        },
        Some(0) => return Err(fail_status("privacy_policy_import_incomplete", 409)),
        _ => return Err(fail_status("privacy_policy_migration_unsupported", 409)),
    };
    merge_builtin_rules(&mut policy, &builtin_catalog);
    Ok(LoadedWorkspacePolicy {
        workspace_id,
        _lock,
        policy,
        builtin_catalog,
        revision: numeric(&config, "revision")?.unwrap_or(0),
        published_revision: numeric(&config, "published_revision")?.unwrap_or(0),
    })
}

async fn read_normalized(host: &dyn PrivacyHost, workspace: &str, config: &Row) -> Result<Policy> {
    let (Some(Data::Boolean(enabled)), Some(Data::Json(allowlist))) =
        (config.get("enabled"), config.get("allowlist"))
    else {
        return Err(fail("plugin_data_policy_corrupt"));
    };
    let mut policy = Policy {
        enabled: *enabled,
        allowlist: serde_json::from_value(allowlist.clone())
            .map_err(|_| fail("plugin_data_policy_corrupt"))?,
        ..Default::default()
    };
    let mut rule_ids = HashSet::new();
    for row in scan(
        host,
        workspace,
        RULES,
        &["rule_id", "definition"],
        &["rule_id"],
    )
    .await?
    {
        let mut value = definition(&row)?;
        let rule_id = strings(&row, "rule_id")?;
        if !rule_ids.insert(rule_id.clone()) {
            return Err(fail_status("privacy_policy_store_conflict", 409));
        }
        value["rule_id"] = rule_id.into();
        policy.rules.push(decode(value)?);
    }
    let mut bindings = HashMap::new();
    for row in scan(
        host,
        workspace,
        BINDINGS,
        &[
            "subject_kind",
            "subject_id",
            "selection_revision",
            "definition",
        ],
        &["subject_kind", "subject_id"],
    )
    .await?
    {
        let key = subject(&row)?;
        let mut value = definition(&row)?;
        value["subject_kind"] = key.0.as_str().into();
        value["subject_id"] = key.1.clone().into();
        let selection = strings(&row, "selection_revision")?;
        if bindings
            .insert(key, (policy.subject_bindings.len(), selection))
            .is_some()
        {
            return Err(fail_status("privacy_policy_store_conflict", 409));
        }
        policy.subject_bindings.push(decode::<Binding>(value)?);
    }
    if !bindings.is_empty() {
        let keys = [
            "subject_kind",
            "subject_id",
            "selection_revision",
            "rule_id",
        ];
        for row in scan(host, workspace, ASSOCIATIONS, &keys, &keys).await? {
            let key = subject(&row)?;
            if let Some((index, active_revision)) = bindings.get(&key) {
                if *active_revision == strings(&row, "selection_revision")? {
                    policy.subject_bindings[*index]
                        .rule_ids
                        .push(strings(&row, "rule_id")?);
                }
            }
        }
    }
    for binding in &mut policy.subject_bindings {
        normalize_log_binding(binding)?;
        binding.rule_ids.sort_unstable();
        if binding.rule_ids.windows(2).any(|ids| ids[0] == ids[1]) {
            return Err(fail_status("privacy_policy_store_conflict", 409));
        }
    }
    sort_bindings(&mut policy);
    Ok(policy)
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| fail("plugin_data_policy_corrupt"))
}

fn builtin_rule(desc: &PrivacyMaskingBuiltinRuleDescriptorDto, idx: usize) -> Rule {
    Rule {
        rule_id: desc.builtin_code.clone(),
        name: desc.display_name_zh.clone(),
        kind: PrivacyMaskingRuleKind::Builtin,
        builtin_code: Some(desc.builtin_code.clone()),
        placeholder_kind: desc.placeholder_kind.clone(),
        pattern: None,
        enabled: desc.default_enabled,
        priority: ((idx + 1) * 10) as i32,
    }
}

fn merge_builtin_rules(policy: &mut Policy, catalog: &[PrivacyMaskingBuiltinRuleDescriptorDto]) {
    let existing = policy
        .rules
        .iter()
        .filter(|r| r.kind == PrivacyMaskingRuleKind::Builtin)
        .filter_map(|r| r.builtin_code.clone())
        .collect::<HashSet<_>>();
    policy.rules.extend(
        catalog
            .iter()
            .enumerate()
            .filter(|(_, d)| !existing.contains(&d.builtin_code))
            .map(|(idx, desc)| builtin_rule(desc, idx)),
    );
    sort_rules(policy);
}

fn sort_rules(policy: &mut Policy) {
    policy.rules.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
}

pub(crate) const ALL_LOGS_NAME: &str = "全部采集来源";

fn normalize_log_binding(binding: &mut Binding) -> Result<()> {
    if binding.subject_kind == PrivacyMaskingSubjectKind::AgentLogs {
        if !PrivacyMaskingSubjectKind::valid_agent_log_id(&binding.subject_id) {
            return Err(fail_status("privacy_subject_id_invalid", 400));
        }
        binding.restore_output = false;
        binding.subject_name = ALL_LOGS_NAME.to_owned();
    }
    Ok(())
}

fn sort_bindings(policy: &mut Policy) {
    policy.subject_bindings.sort_by(|a, b| {
        (a.subject_kind.as_str(), &a.subject_id).cmp(&(b.subject_kind.as_str(), &b.subject_id))
    });
}

fn rule_write(
    workspace: &str,
    rule: &Rule,
    catalog: &[PrivacyMaskingBuiltinRuleDescriptorDto],
    keep_explicit_override: bool,
) -> Result<Op> {
    let identity = rule_identity(workspace, &rule.rule_id);
    if !keep_explicit_override
        && rule.kind == PrivacyMaskingRuleKind::Builtin
        && catalog.iter().enumerate().any(|(idx, desc)| {
            desc.builtin_code == rule.rule_id && builtin_rule(desc, idx) == *rule
        })
    {
        return Ok(delete(RULES, filters(identity)));
    }
    let mut value =
        serde_json::to_value(rule).map_err(|_| fail("privacy_policy_serialize_failed"))?;
    value.as_object_mut().unwrap().remove("rule_id");
    Ok(upsert(
        RULES,
        identity,
        fields([("definition", Data::Json(value))]),
    ))
}

fn binding_write(workspace: &str, binding: &Binding, selection: &str) -> Result<Op> {
    let mut value =
        serde_json::to_value(binding).map_err(|_| fail("privacy_policy_serialize_failed"))?;
    for key in ["subject_kind", "subject_id", "rule_ids"] {
        value.as_object_mut().unwrap().remove(key);
    }
    Ok(upsert(
        BINDINGS,
        subject_identity(workspace, binding.subject_kind, &binding.subject_id),
        fields([
            ("definition", Data::Json(value)),
            ("selection_revision", text(selection)),
        ]),
    ))
}

fn association_writes(workspace: &str, binding: &Binding, selection: &str) -> Vec<Op> {
    binding
        .rule_ids
        .iter()
        .map(|id| {
            let mut key = subject_identity(workspace, binding.subject_kind, &binding.subject_id);
            key.extend(fields([
                ("selection_revision", text(selection)),
                ("rule_id", text(id)),
            ]));
            // Upsert requires non-empty values. Assigning identity's same rule_id is safe.
            upsert(ASSOCIATIONS, key, fields([("rule_id", text(id))]))
        })
        .collect()
}

fn validate_selection(binding: &Binding, rules: &HashSet<&str>) -> Result<()> {
    if !binding
        .rule_ids
        .iter()
        .all(|id| rules.contains(id.as_str()))
    {
        return Err(fail_status("privacy_rule_selection_unknown", 400));
    }
    Ok(())
}

fn snapshot_settings(policy: &Policy, revision: i64, published_revision: i64) -> Row {
    fields([
        ("migration_version", number(MIGRATION_VERSION)),
        ("revision", number(revision)),
        ("published_revision", number(published_revision)),
        ("enabled", Data::Boolean(policy.enabled)),
        ("allowlist", Data::Json(serde_json::json!(policy.allowlist))),
    ])
}

async fn persist_validated_snapshot(
    host: &dyn PrivacyHost,
    workspace: &str,
    catalog: &[PrivacyMaskingBuiltinRuleDescriptorDto],
    mut policy: Policy,
    builtin_override_ids: &[String],
    retire_legacy: bool,
) -> Result<Policy> {
    let rules = policy
        .rules
        .iter()
        .map(|rule| {
            rule_write(
                workspace,
                rule,
                catalog,
                builtin_override_ids.contains(&rule.rule_id),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    stage(host, rules).await?;
    stage(
        host,
        policy
            .subject_bindings
            .iter()
            .flat_map(|binding| association_writes(workspace, binding, MIGRATION_SELECTION))
            .collect(),
    )
    .await?;
    let bindings = policy
        .subject_bindings
        .iter()
        .map(|binding| binding_write(workspace, binding, MIGRATION_SELECTION))
        .collect::<Result<Vec<_>>>()?;
    stage(host, bindings).await?;
    let config = snapshot_settings(&policy, INITIAL_REVISION, 0);
    // Refuse to finalize a changed import file if a prior incomplete run left extra rows.
    let mut stored = read_normalized(host, workspace, &config).await?;
    merge_builtin_rules(&mut policy, catalog);
    merge_builtin_rules(&mut stored, catalog);
    sort_bindings(&mut policy);
    if policy != stored {
        return Err(fail_status("privacy_policy_import_snapshot_conflict", 409));
    }
    let mut final_ops = vec![upsert(SETTINGS, workspace_identity(workspace), config)];
    if retire_legacy {
        // PluginData rejects empty string writes and the legacy fields are NOT NULL.
        // Clear the document by deleting its row in the same transaction as the marker.
        final_ops.push(delete(LEGACY, filters(workspace_identity(workspace))));
    }
    write(host, final_ops).await?;
    // The final transaction only changes settings and the legacy row. The verified
    // normalized snapshot can be returned under the same workspace lock.
    Ok(stored)
}

fn validate_snapshot(
    policy: &mut Policy,
    catalog: &[PrivacyMaskingBuiltinRuleDescriptorDto],
) -> Result<()> {
    let catalog_ids = catalog
        .iter()
        .map(|rule| rule.builtin_code.as_str())
        .collect::<HashSet<_>>();
    let mut ids = HashSet::new();
    for rule in &policy.rules {
        let valid = match rule.kind {
            PrivacyMaskingRuleKind::Builtin => {
                rule.builtin_code.as_deref() == Some(rule.rule_id.as_str())
                    && catalog_ids.contains(rule.rule_id.as_str())
                    && rule.pattern.is_none()
            }
            PrivacyMaskingRuleKind::CustomRegex => {
                !catalog_ids.contains(rule.rule_id.as_str())
                    && rule.builtin_code.is_none()
                    && rule
                        .pattern
                        .as_ref()
                        .is_some_and(|pattern| !pattern.trim().is_empty())
            }
        };
        if !valid
            || rule.name.trim().is_empty()
            || rule.placeholder_kind.trim().is_empty()
            || rule.rule_id.trim().is_empty()
            || !ids.insert(rule.rule_id.as_str())
        {
            return Err(fail_status("privacy_policy_snapshot_invalid", 400));
        }
    }
    ids.extend(catalog_ids);
    let mut subjects = HashSet::new();
    let mut binding_ids = HashSet::new();
    for binding in &mut policy.subject_bindings {
        normalize_log_binding(binding)?;
        if binding.subject_id.trim().is_empty()
            || binding.binding_id.trim().is_empty()
            || !subjects.insert((binding.subject_kind, binding.subject_id.clone()))
            || !binding_ids.insert(binding.binding_id.clone())
        {
            return Err(fail_status("privacy_policy_snapshot_invalid", 400));
        }
        validate_selection(binding, &ids)?;
        binding.rule_ids.sort_unstable();
        binding.rule_ids.dedup();
    }
    Ok(())
}

pub(crate) async fn import_snapshot(
    host: &dyn PrivacyHost,
    expected_workspace: &str,
    mut policy: Policy,
    builtin_override_ids: &[String],
) -> Result<Publication> {
    let workspace = require_workspace_id(host).await?;
    if workspace != expected_workspace {
        return Err(fail_status("privacy_policy_import_workspace_mismatch", 400));
    }
    let _lock = WorkspaceLock::acquire(&workspace).await?;
    let config = settings(host, &workspace).await?;
    if legacy(host, &workspace).await?.is_some()
        || !matches!(numeric(&config, "migration_version")?, None | Some(0))
    {
        return Err(fail_status("privacy_policy_import_already_configured", 409));
    }
    let catalog = host.list_builtin_rules().await?;
    validate_snapshot(&mut policy, &catalog)?;
    if !builtin_override_ids.iter().all(|id| {
        policy
            .rules
            .iter()
            .any(|rule| rule.rule_id == *id && rule.kind == PrivacyMaskingRuleKind::Builtin)
    }) {
        return Err(fail_status("privacy_policy_snapshot_invalid", 400));
    }
    host.preview_masking(String::new(), Some(policy.clone()), false)
        .await?;
    // An interrupted explicit import must never look like a fresh/default workspace.
    let mut incomplete = snapshot_settings(&policy, 0, 0);
    incomplete.insert("migration_version".into(), number(0));
    write(
        host,
        vec![upsert(SETTINGS, workspace_identity(&workspace), incomplete)],
    )
    .await?;
    persist_validated_snapshot(
        host,
        &workspace,
        &catalog,
        policy,
        builtin_override_ids,
        false,
    )
    .await?;
    Ok(Publication {
        saved: true,
        pending: true,
        revision: INITIAL_REVISION,
        published_revision: 0,
        error_code: None,
        sync: None,
    })
}

impl LoadedWorkspacePolicy {
    pub(crate) fn publication(&self) -> Publication {
        Publication {
            saved: self.revision > 0,
            pending: self.revision != self.published_revision,
            revision: self.revision,
            published_revision: self.published_revision,
            error_code: None,
            sync: None,
        }
    }

    // The operation has already applied the edit to self.policy. Persist the matching
    // delta, then publish that policy without applying the edit a second time.
    pub(crate) async fn save_and_publish(
        &mut self,
        host: &dyn PrivacyHost,
        edit: Edit<'_>,
    ) -> Result<Publication> {
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| fail("privacy_policy_revision_exhausted"))?;
        let workspace = &self.workspace_id;
        let mut ops = Vec::new();
        let mut cleanup = None;
        match edit {
            Edit::Settings => {}
            Edit::PutRule(rule) => {
                ops.push(rule_write(workspace, rule, &self.builtin_catalog, false)?)
            }
            Edit::DeleteRule(id) => {
                ops.push(delete(ASSOCIATIONS, filters(rule_identity(workspace, id))));
                ops.push(delete(RULES, filters(rule_identity(workspace, id))));
            }
            Edit::PutBinding(binding) => {
                let rules: HashSet<_> = self
                    .policy
                    .rules
                    .iter()
                    .map(|r| r.rule_id.as_str())
                    .collect();
                validate_selection(binding, &rules)?;
                let selection = Uuid::new_v4().simple().to_string();
                stage(host, association_writes(workspace, binding, &selection)).await?;
                ops.push(binding_write(workspace, binding, &selection)?);
                let mut old = filters(subject_identity(
                    workspace,
                    binding.subject_kind,
                    &binding.subject_id,
                ));
                old.push(not_equal("selection_revision", text(selection)));
                cleanup = Some(delete(ASSOCIATIONS, old));
            }
            Edit::DeleteBinding(kind, id) => {
                let key = subject_identity(workspace, kind, id);
                ops.push(delete(BINDINGS, filters(key.clone())));
                ops.push(delete(ASSOCIATIONS, filters(key)));
            }
        }
        let config = if self.revision == 0 || matches!(edit, Edit::Settings) {
            snapshot_settings(&self.policy, revision, self.published_revision)
        } else {
            fields([("revision", number(revision))])
        };
        ops.push(upsert(SETTINGS, workspace_identity(workspace), config));
        write(host, ops).await?;
        self.revision = revision;
        if let Some(op) = cleanup {
            let _ = write(host, vec![op]).await;
        }
        sort_rules(&mut self.policy);
        sort_bindings(&mut self.policy);
        Ok(self.publish(host).await)
    }

    pub(crate) async fn publish(&mut self, host: &dyn PrivacyHost) -> Publication {
        let mut status = self.publication();
        if !status.pending {
            return status;
        }
        let synced = host.sync_policy(self.policy.clone()).await;
        match synced {
            Err(error) => status.error_code = Some(error.code),
            Ok(receipt) => {
                match write(
                    host,
                    vec![upsert(
                        SETTINGS,
                        workspace_identity(&self.workspace_id),
                        fields([("published_revision", number(self.revision))]),
                    )],
                )
                .await
                {
                    Err(error) => status.error_code = Some(error.code),
                    Ok(()) => {
                        self.published_revision = self.revision;
                        status = self.publication();
                        status.sync = Some(serde_json::json!({
                            "policy_version": receipt.policy_version,
                            "enabled_rule_count": receipt.enabled_rule_count,
                            "active_subject_count": receipt.active_subject_count
                        }));
                    }
                }
            }
        }
        status
    }

    pub(crate) async fn rollback_export(&self, host: &dyn PrivacyHost) -> Result<()> {
        let policy = serde_json::to_string(&self.policy)
            .map_err(|_| fail("privacy_policy_serialize_failed"))?;
        let timestamp = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|_| fail("privacy_policy_timestamp_failed"))?;
        write(
            host,
            vec![upsert(
                LEGACY,
                workspace_identity(&self.workspace_id),
                fields([
                    ("policy_json", text(policy)),
                    ("config_updated_at", text(timestamp)),
                ]),
            )],
        )
        .await
    }
}
