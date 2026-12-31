//! Per-invocation bijection: only declared scoped identities can be restored.
use crate::{ProviderStreamEvent, ProviderToolCall, RuntimeInvocationEnvelope};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

type Identity = (String, String);
#[derive(Default)]
pub(crate) struct Scopes(HashMap<String, Identity>);
fn name(v: &Value) -> Result<&str> {
    v["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing scoped tool name")
}
fn allocate(used: &mut HashSet<String>, (scope, name): &Identity) -> String {
    // Chat function names admit at most 64 ASCII letters, digits, '_' or '-'.
    let base: String = format!("{scope}__{name}")
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut candidate = base.clone();
    for n in 1usize.. {
        if used.insert(candidate.to_ascii_lowercase()) {
            break;
        }
        let suffix = format!("_{n}");
        candidate = format!("{}{}", &base[..base.len().min(64 - suffix.len())], suffix);
    }
    candidate
}
impl Scopes {
    pub(crate) fn project<'a>(
        tools: &mut Vec<Value>,
        choice: Option<&mut Value>,
        history: impl IntoIterator<Item = &'a mut Value>,
    ) -> Result<Self> {
        let history: Vec<_> = history.into_iter().collect();
        let mut used = HashSet::new();
        // Retired functions can survive in the transcript without being callable.
        for call in history
            .iter()
            .flat_map(|calls| calls.as_array().into_iter().flatten())
        {
            let f = call.get("function").unwrap_or(call);
            if call.get("namespace").is_none() && f.get("namespace").is_none() {
                if let Ok(n) = name(f) {
                    used.insert(n.to_ascii_lowercase());
                }
            }
        }
        for t in tools
            .iter()
            .filter(|t| t["type"] != "namespace" && t.get("namespace").is_none())
        {
            if let Ok(n) = name(t.get("function").unwrap_or(t)) {
                used.insert(n.to_ascii_lowercase());
            }
        }
        let mut names = HashMap::new();
        let mut scopes = Self::default();
        let mut declare = |scope: &str, mut f: Value| -> Result<Value> {
            ensure!(!scope.is_empty(), "empty tool namespace");
            let key = (scope.to_owned(), name(&f)?.to_owned());
            let alias = allocate(&mut used, &key);
            ensure!(
                names.insert(key.clone(), alias.clone()).is_none(),
                "duplicate scoped function"
            );
            scopes.0.insert(alias.clone(), key);
            f["name"] = json!(alias);
            if let Some(obj) = f.as_object_mut() {
                obj.remove("type");
                obj.remove("namespace");
            }
            Ok(json!({"type":"function","function":f}))
        };
        if tools
            .iter()
            .any(|t| t["type"] == "namespace" || t.get("namespace").is_some())
        {
            for mut t in std::mem::take(tools) {
                if t["type"] == "namespace" {
                    let ns = name(&t)?.to_owned();
                    for f in t["tools"]
                        .as_array_mut()
                        .context("missing namespace functions")?
                    {
                        ensure!(f["type"] == "function", "unsupported namespace member");
                        tools.push(declare(
                            &ns,
                            f.get_mut("function")
                                .map(Value::take)
                                .unwrap_or_else(|| f.take()),
                        )?);
                    }
                } else if let Some(ns) = t.get("namespace").and_then(Value::as_str) {
                    tools.push(declare(ns, t.get("function").unwrap_or(&t).clone())?);
                } else {
                    tools.push(t);
                }
            }
        }
        if let Some(c) = choice {
            if let Some(ns) = c["namespace"].as_str() {
                ensure!(
                    c["type"] == "tool" && c.as_object().unwrap().len() == 3,
                    "invalid scoped choice"
                );
                let key = (ns.to_owned(), name(c)?.to_owned());
                let alias = names.get(&key).context("undeclared scoped choice")?;
                *c = json!({"type":"tool","name":alias});
            } else if c["type"] == "tool" && scopes.0.contains_key(name(c)?) {
                bail!("unqualified choice cannot select scoped tool")
            }
        }
        for calls in history {
            for call in calls.as_array_mut().into_iter().flatten() {
                let Some(ns) = call["namespace"]
                    .as_str()
                    .or_else(|| call["function"]["namespace"].as_str())
                else {
                    continue;
                };
                let key = (
                    ns.to_owned(),
                    name(call.get("function").unwrap_or(call))?.to_owned(),
                );
                let alias = names
                    .entry(key)
                    .or_insert_with_key(|key| allocate(&mut used, key));
                call.as_object_mut().unwrap().remove("namespace");
                let f = if call.get("function").is_some() {
                    &mut call["function"]
                } else {
                    call
                };
                f.as_object_mut().unwrap().remove("namespace");
                f["name"] = json!(alias);
            }
        }
        Ok(scopes)
    }
    fn restore_call(&self, call: &mut ProviderToolCall) {
        if let Some((ns, n)) = self.0.get(&call.name) {
            call.namespace = Some(ns.clone());
            call.name.clone_from(n);
        }
    }
    fn restore_event(&self, e: &mut ProviderStreamEvent) {
        match e {
            ProviderStreamEvent::ToolCallCommit { call } => self.restore_call(call),
            ProviderStreamEvent::ToolCallDelta { delta, .. } => {
                let f = if delta.get("function").is_some() {
                    &mut delta["function"]
                } else {
                    &mut *delta
                };
                if let Some((ns, n)) = f["name"].as_str().and_then(|n| self.0.get(n)) {
                    f["name"] = json!(n);
                    delta["namespace"] = json!(ns);
                }
            }
            _ => {}
        }
    }
    pub(crate) fn emit(
        &self,
        e: &ProviderStreamEvent,
        sink: &mut impl FnMut(&ProviderStreamEvent) -> Result<()>,
    ) -> Result<()> {
        if !self.0.is_empty()
            && matches!(
                e,
                ProviderStreamEvent::ToolCallCommit { .. }
                    | ProviderStreamEvent::ToolCallDelta { .. }
            )
        {
            let mut e = e.clone();
            self.restore_event(&mut e);
            sink(&e)
        } else {
            sink(e)
        }
    }
    pub(crate) fn restore(&self, out: &mut RuntimeInvocationEnvelope) {
        if self.0.is_empty() {
            return;
        }
        for e in &mut out.events {
            self.restore_event(e)
        }
        for c in &mut out.result.tool_calls {
            self.restore_call(c)
        }
    }
}
#[cfg(test)]
#[path = "_tests/scopes.rs"]
mod tests;
