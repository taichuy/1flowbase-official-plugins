use std::collections::BTreeMap;

use runtime_extension_sdk::{
    tokio, MultiplexEmitter, PluginDataFilter as Filter, PluginDataFilterOperator as Operator,
    PluginDataOperation as Op, PluginDataOperationResult as Output, PluginDataRequest,
    PluginDataTarget as Target, PluginDataValue as Cell,
};
use serde_json::{json, Value};

#[cfg(test)]
mod _tests;

fn main() {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        std::process::exit(1);
    };
    // Preserve the old worker's serialized read / bind / read-back sequence.
    let gate = tokio::sync::Mutex::new(());
    let gate = std::rc::Rc::new(gate);
    let result = runtime.block_on(runtime_extension_sdk::serve(move |request, emitter| {
        let gate = gate.clone();
        async move {
            let _guard = gate.lock().await;
            dispatch(request, emitter).await
        }
    }));
    if result.is_err() {
        std::process::exit(1);
    }
}

async fn dispatch(request: Value, emitter: MultiplexEmitter) -> Value {
    let result = select(&request, &emitter)
        .await
        .unwrap_or_else(|_| unavailable("plugin_data_unavailable"));
    json!({"ok":true,"result":result})
}

fn unavailable(reason: &str) -> Value {
    json!({"decision":"no_eligible_target","reason":reason})
}

fn affinity() -> Target {
    Target::OwnedCollection {
        collection_code: "affinity".into(),
    }
}

type Identity = BTreeMap<String, Cell>;

async fn select(request: &Value, emitter: &MultiplexEmitter) -> Result<Value, ()> {
    if request["method"] != "select_distribution" {
        return Ok(unavailable("unsupported_method"));
    }
    let input = &request["input"];
    let Some(conversation_id) = input["conversation_id"].as_str() else {
        return Ok(unavailable("conversation_required"));
    };
    let routing_policy_id = input["routing_policy_id"].as_str().unwrap_or_default();
    let rule_version = input["rule_version"].as_str().unwrap_or_default();
    let identity = Identity::from([
        (
            "routing_policy_id".into(),
            Cell::String(routing_policy_id.into()),
        ),
        (
            "conversation_id".into(),
            Cell::String(conversation_id.into()),
        ),
        ("rule_version".into(), Cell::String(rule_version.into())),
    ]);
    let candidates = input["candidates"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut ready = candidates
        .iter()
        .filter(|candidate| candidate["ready"] == true)
        .filter_map(|candidate| candidate["target_id"].as_str());
    let winner = match find_affinity(emitter, &identity).await? {
        Some(bound) => bound,
        None => {
            let Some(target_id) = ready.clone().next() else {
                return Ok(unavailable("no_eligible_target"));
            };
            let write = Op::Upsert {
                target: affinity(),
                identity: identity.clone(),
                values: BTreeMap::from([("target_id".into(), Cell::String(target_id.into()))]),
            };
            let key = format!("{routing_policy_id}:{conversation_id}:{rule_version}");
            if !matches!(
                one(emitter, write, Some(key)).await?,
                Output::Mutation { affected: 1 }
            ) {
                return Err(());
            }
            find_affinity(emitter, &identity)
                .await?
                .unwrap_or_else(|| target_id.to_owned())
        }
    };
    if ready.any(|candidate| candidate == winner) {
        Ok(json!({"decision":"select","target_id":winner}))
    } else {
        Ok(unavailable("affinity_target_unavailable"))
    }
}

async fn find_affinity(
    emitter: &MultiplexEmitter,
    identity: &Identity,
) -> Result<Option<String>, ()> {
    let filters = identity
        .iter()
        .map(|(field, value)| Filter {
            field: field.clone(),
            operator: Operator::Equal,
            value: Some(value.clone()),
        })
        .collect();
    let read = Op::FindOne {
        target: affinity(),
        fields: vec!["target_id".into()],
        filters,
    };
    match one(emitter, read, None).await? {
        Output::OptionalRow { row: None } => Ok(None),
        Output::OptionalRow { row: Some(mut row) } => match row.values.remove("target_id") {
            Some(Cell::String(id)) => Ok(Some(id)),
            _ => Err(()),
        },
        _ => Err(()),
    }
}

async fn one(
    emitter: &MultiplexEmitter,
    op: Op,
    idempotency_key: Option<String>,
) -> Result<Output, ()> {
    emitter
        .plugin_data(PluginDataRequest {
            operations: vec![op],
            idempotency_key,
        })
        .await
        .map_err(|_| ())?
        .results
        .pop()
        .ok_or(())
}
