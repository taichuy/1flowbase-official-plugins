use crate::{fail, PrivacyHost, Result};
use runtime_extension_sdk::{
    PluginDataFilter as Filter, PluginDataFilterOperator as Operator, PluginDataOperation as Op,
    PluginDataOperationResult as Outcome, PluginDataOrder, PluginDataOrderDirection,
    PluginDataPage, PluginDataTarget as Target, PluginDataValue as Data,
};
use std::collections::BTreeMap;

pub(super) const SETTINGS: &str = "workspace_settings";
pub(super) const LEGACY: &str = "workspace_config";
pub(super) const RULES: &str = "rules";
pub(super) const BINDINGS: &str = "subject_bindings";
pub(super) const ASSOCIATIONS: &str = "subject_rule_associations";
const PAGE_LIMIT: u32 = 100;
const BATCH_LIMIT: usize = 64;
pub(super) type Row = BTreeMap<String, Data>;

fn target(collection: &str) -> Target {
    Target::OwnedCollection {
        collection_code: collection.into(),
    }
}

pub(super) fn text(value: impl Into<String>) -> Data {
    Data::String(value.into())
}
pub(super) fn number(value: i64) -> Data {
    Data::Number(value.to_string())
}
pub(super) fn fields<const N: usize>(items: [(&str, Data); N]) -> Row {
    items
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect()
}
// System-bound PluginData has one physical scope; workspace ownership is an explicit row key.
pub(super) fn workspace_identity(workspace: &str) -> Row {
    fields([("workspace_id", text(workspace))])
}
pub(super) fn strings(row: &Row, key: &str) -> Result<String> {
    match row.get(key) {
        Some(Data::String(value)) => Ok(value.clone()),
        _ => Err(fail("plugin_data_policy_corrupt")),
    }
}
pub(super) fn filters(identity: Row) -> Vec<Filter> {
    identity
        .into_iter()
        .map(|(field, value)| Filter {
            field,
            operator: Operator::Equal,
            value: Some(value),
        })
        .collect()
}
pub(super) fn not_equal(field: &str, value: Data) -> Filter {
    Filter {
        field: field.into(),
        operator: Operator::NotEqual,
        value: Some(value),
    }
}
pub(super) fn upsert(collection: &str, identity: Row, values: Row) -> Op {
    Op::Upsert {
        target: target(collection),
        identity,
        values,
    }
}
pub(super) fn delete(collection: &str, filters: Vec<Filter>) -> Op {
    Op::Delete {
        target: target(collection),
        filters,
    }
}

pub(super) async fn find_one(
    host: &dyn PrivacyHost,
    collection: &str,
    columns: &[&str],
    identity: Row,
) -> Result<Row> {
    let result = host
        .plugin_data(vec![Op::FindOne {
            target: target(collection),
            fields: columns.iter().map(|&field| field.into()).collect(),
            filters: filters(identity),
        }])
        .await?;
    match result.into_iter().next() {
        Some(Outcome::OptionalRow { row }) => Ok(row.map(|row| row.values).unwrap_or_default()),
        _ => Err(fail("plugin_data_response")),
    }
}

pub(super) async fn scan(
    host: &dyn PrivacyHost,
    workspace: &str,
    collection: &str,
    columns: &[&str],
    order: &[&str],
) -> Result<Vec<Row>> {
    let mut rows = Vec::new();
    loop {
        let result = host
            .plugin_data(vec![Op::Find {
                target: target(collection),
                fields: columns.iter().map(|&s| s.into()).collect(),
                filters: filters(workspace_identity(workspace)),
                order: order
                    .iter()
                    .map(|&field| PluginDataOrder {
                        field: field.into(),
                        direction: PluginDataOrderDirection::Ascending,
                    })
                    .collect(),
                page: PluginDataPage {
                    limit: PAGE_LIMIT,
                    offset: rows.len() as u64,
                },
            }])
            .await?;
        match result.into_iter().next() {
            Some(Outcome::Rows { rows: page }) => {
                let last = page.len() < PAGE_LIMIT as usize;
                rows.extend(page.into_iter().map(|row| row.values));
                if last {
                    return Ok(rows);
                }
            }
            _ => return Err(fail("plugin_data_response")),
        }
    }
}

// A single request is one Host transaction. Only callers opting into staging use multiple chunks.
pub(super) async fn write(host: &dyn PrivacyHost, ops: Vec<Op>) -> Result<()> {
    let expected: Vec<_> = ops
        .iter()
        .map(|op| match op {
            Op::Upsert { .. } => Some(true),
            Op::Delete { .. } => Some(false),
            _ => None,
        })
        .collect();
    let results = host.plugin_data(ops).await?;
    if results.len() != expected.len()
        || !expected
            .into_iter()
            .zip(results)
            .all(|(expected, result)| match (expected, result) {
                (Some(require_one), Outcome::Mutation { affected }) => {
                    !require_one || affected == 1
                }
                _ => false,
            })
    {
        return Err(fail("privacy_policy_store_conflict"));
    }
    Ok(())
}

pub(super) async fn stage(host: &dyn PrivacyHost, ops: Vec<Op>) -> Result<()> {
    let mut ops = ops.into_iter();
    while !ops.as_slice().is_empty() {
        write(host, ops.by_ref().take(BATCH_LIMIT).collect()).await?;
    }
    Ok(())
}
