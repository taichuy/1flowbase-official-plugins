#[path = "../../../../sdk/chat-protocol/choice.rs"]
mod chat_choice;
#[path = "../../../../sdk/chat-protocol/content.rs"]
mod chat_content;
#[path = "../../../../sdk/chat-protocol/scopes.rs"]
mod chat_scopes;
use chat_content::{chat_content_item, responses_image_content_item};
mod protocol_observation;
use protocol_observation::{ObserveRequest, ObserveResponse};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use eventsource_stream::Eventsource;
use futures_util::{SinkExt, StreamExt};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    Method, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    client_async_tls_with_config, connect_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        handshake::client::{
            Request as ClientHandshakeRequest, Response as ClientHandshakeResponse,
        },
        Error as WebSocketError, Message,
    },
    MaybeTlsStream, WebSocketStream,
};

mod close;
mod multiplex_worker;
pub use multiplex_worker::serve_multiplex_worker;
mod transport_session;
mod visibility;
mod websocket_io;
use transport_session::*;

mod count_tokens;
mod protocol_context;
mod recovery;
mod recovery_diagnostics;
#[cfg(test)]
#[path = "_tests/sse_codec.rs"]
mod sse_codec;
#[cfg(test)]
#[path = "_tests/sse_terminal.rs"]
mod sse_terminal;
mod upstream_error;

pub use protocol_context::ProtocolContextEnvelope;
use protocol_context::{
    append_protocol_headers, append_protocol_query, restore_protocol_context, OpenAiWireProtocol,
    RestoredProtocolContext,
};
use recovery::{
    attach_recovery_receipt, directive_from_run_context, CursorBinding, CursorState,
    ProviderRecoveryDirective, ProviderRecoveryReceipt, RecoveryConstraints, RecoveryDisposition,
    RecoveryFacts, RecoveryFsm, RecoveryPolicyKind, RecoverySignal, RecoveryTransition,
    RecoveryTransport,
};

const PROVIDER_CODE: &str = "openai";
const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const DEFAULT_VALIDATE_MODEL: bool = true;
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_millis(300_000);
const WEBSOCKET_SOFT_DRAIN_MIN: Duration = Duration::from_secs(50 * 60);
const WEBSOCKET_SOFT_DRAIN_MAX: Duration = Duration::from_secs(55 * 60);
const WEBSOCKET_HARD_MAX_AGE: Duration = Duration::from_secs(58 * 60);
const WEBSOCKET_CLOSE_ACK_TIMEOUT: Duration = Duration::from_secs(2);
const RESPONSES_WEBSOCKETS_BETA: &str = "responses_websockets=2026-02-06";
const X_CODEX_TURN_STATE_HEADER: &str = "x-codex-turn-state";
const PASSTHROUGH_RESPONSE_PARAMETERS: &[&str] = &[
    "temperature",
    "top_p",
    "max_output_tokens",
    "tool_choice",
    "parallel_tool_calls",
    "include",
    "service_tier",
    "prompt_cache_key",
    "metadata",
];
const PASSTHROUGH_CHAT_PARAMETERS: &[&str] = &[
    "temperature",
    "top_p",
    "store",
    "parallel_tool_calls",
    "service_tier",
    "metadata",
];

#[derive(Debug, Clone, Deserialize)]
#[serde(from = "protocol_observation::StdioRequestWire")]
pub struct ProviderStdioRequest {
    pub method: String,
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStdioError {
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub provider_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_details: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStdioResponse {
    pub ok: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<ProviderStdioError>,
}

impl ProviderStdioResponse {
    pub fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result,
            error: None,
        }
    }

    pub fn error(kind: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: Value::Null,
            error: Some(ProviderStdioError {
                kind: kind.to_string(),
                message: message.into(),
                provider_summary: None,
                provider_details: None,
            }),
        }
    }

    pub fn runtime_error(error: ProviderRuntimeError) -> Self {
        let kind = serde_json::to_value(&error.kind)
            .ok()
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "provider_invalid_response".to_string());
        Self {
            ok: false,
            result: Value::Null,
            error: Some(ProviderStdioError {
                kind,
                message: error.message,
                provider_summary: error.provider_summary,
                provider_details: error.provider_details,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderConfig {
    base_url: String,
    inference_endpoint: Option<String>,
    api_key: String,
    organization: Option<String>,
    project: Option<String>,
    validate_model: bool,
    transport_mode: OpenAiTransportMode,
    proxy_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiTransportMode {
    Auto,
    HttpSse,
    ResponsesWebsocket,
    ForceWebsocket,
}

impl OpenAiTransportMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::HttpSse => "http_sse",
            Self::ResponsesWebsocket => "responses_websocket",
            Self::ForceWebsocket => "responses_websocket",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProviderUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cache_miss_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_by_ttl_seconds: Option<std::collections::BTreeMap<String, u64>>,
    pub total_tokens: Option<u64>,
}

impl ProviderUsage {
    fn has_any_value(&self) -> bool {
        self.input_tokens.is_some()
            || self.output_tokens.is_some()
            || self.reasoning_tokens.is_some()
            || self.cache_read_tokens.is_some()
            || self.cache_write_tokens.is_some()
            || self.input_cache_miss_tokens.is_some()
            || self.cache_write_by_ttl_seconds.is_some()
            || self.total_tokens.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ProviderModelDescriptor {
    model_id: String,
    display_name: String,
    source: String,
    supports_streaming: bool,
    supports_tool_call: bool,
    supports_multimodal: bool,
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
    provider_metadata: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderMessage {
    pub role: ProviderMessageRole,
    pub content: String,
    #[serde(default)]
    pub content_blocks: Option<Value>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub is_error: Option<bool>,
    #[serde(default)]
    pub tool_calls: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMessageRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub enum ProviderInvocationContractVersion {
    #[serde(rename = "1flowbase.provider/v2")]
    #[default]
    Current,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativePromptBlock {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<NativePromptCacheControl>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativePromptCacheControl {
    #[serde(rename = "type")]
    pub cache_type: NativePromptCacheControlType,
    #[serde(default)]
    pub ttl: Option<NativePromptCacheTtl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativePromptCacheControlType {
    Ephemeral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum NativePromptCacheTtl {
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl NativePromptBlock {
    fn text_content(&self) -> &str {
        match self {
            Self::Text { text, .. } => text,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct NativeModelRequestContext {
    #[serde(default)]
    pub end_user_reference: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderInvocationCapability {
    CountTokens,
    #[serde(rename = "compact.responses_compact")]
    CompactResponsesCompact,
    #[serde(rename = "compact.responses_compaction_v2")]
    CompactResponsesCompactionV2,
    #[serde(rename = "responses.native_passthrough")]
    ResponsesNativePassthrough,
    #[serde(rename = "responses.native_output.v1")]
    ResponsesNativeOutputV1,
    ReasoningOutputSupported,
    ReasoningHistoryInputSupported,
    NativeContinuationSupported,
    SystemPromptBlocks,
    SystemPromptCacheControl,
    EndUserReference,
    #[serde(rename = "message_blocks.reasoning_history.v1")]
    MessageBlocksReasoningHistoryV1,
    #[serde(rename = "message_blocks.redacted_reasoning_history.v1")]
    MessageBlocksRedactedReasoningHistoryV1,
    ProtocolContext,
    #[serde(rename = "network_egress_handoff/v1")]
    NetworkEgressHandoffV1,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkEgressContext {
    mode: String,
    http_proxy_url: String,
    expires_at: String,
    required: bool,
}

#[derive(Clone, Deserialize)]
pub struct ProviderNativeTransport {
    pub protocol: String,
    pub wire_body: Value,
    pub digest: String,
    pub size_bytes: u64,
}

impl std::fmt::Debug for ProviderNativeTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderNativeTransport")
            .field("protocol", &self.protocol)
            .field("digest", &self.digest)
            .field("size_bytes", &self.size_bytes)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCompactProfile {
    ResponsesCompact,
    ResponsesCompactionV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderWireOperation {
    #[default]
    Generate,
    CountTokens,
    Compact,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderClientTransport {
    Http,
    Websocket,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ProviderInvocationInput {
    #[serde(default)]
    pub operation: ProviderWireOperation,
    pub contract_version: ProviderInvocationContractVersion,
    #[serde(default)]
    pub profile: Option<ProviderCompactProfile>,
    pub provider_instance_id: String,
    pub provider_code: String,
    pub protocol: String,
    pub model: String,
    #[serde(default)]
    pub previous_response_id: Option<String>,
    #[serde(default)]
    pub provider_config: Value,
    #[serde(default)]
    pub messages: Vec<ProviderMessage>,
    #[serde(default)]
    pub system: Vec<NativePromptBlock>,
    #[serde(default)]
    pub request_context: NativeModelRequestContext,
    #[serde(default)]
    pub required_capabilities: BTreeSet<ProviderInvocationCapability>,
    #[serde(default)]
    pub tools: Vec<Value>,
    #[serde(default)]
    pub mcp_bindings: Vec<Value>,
    #[serde(default)]
    pub response_format: Option<Value>,
    #[serde(default)]
    pub model_parameters: BTreeMap<String, Value>,
    #[serde(default)]
    pub trace_context: BTreeMap<String, String>,
    #[serde(default)]
    pub run_context: BTreeMap<String, Value>,
    #[serde(default)]
    pub client_protocol_envelope: Option<ProtocolContextEnvelope>,
    #[serde(default)]
    pub native_transport: Option<ProviderNativeTransport>,
    #[serde(default)]
    pub client_transport: Option<ProviderClientTransport>,
}

impl ProviderInvocationInput {
    fn required_network_egress_proxy_url(&self) -> Result<Option<String>> {
        if !self
            .required_capabilities
            .contains(&ProviderInvocationCapability::NetworkEgressHandoffV1)
        {
            return Ok(None);
        }
        let context = self
            .run_context
            .get("network_egress")
            .ok_or_else(|| anyhow!("required network egress context is missing"))?;
        let context: NetworkEgressContext = serde_json::from_value(context.clone())
            .context("required network egress context is invalid")?;
        if context.mode != "required_http_proxy" || !context.required {
            bail!("required network egress context is not an HTTP proxy handoff");
        }
        let _expires_at = context.expires_at;
        normalize_proxy_url(Some(&Value::String(context.http_proxy_url)))?
            .map(Some)
            .ok_or_else(|| anyhow!("required network egress HTTP proxy URL is empty"))
    }

    fn system_text(&self) -> Option<String> {
        let text = self
            .system
            .iter()
            .map(NativePromptBlock::text_content)
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    fn ensure_generate_operation(&self) -> Result<()> {
        if self.operation != ProviderWireOperation::Generate {
            bail!("Generate input must declare operation=generate");
        }
        if self.profile.is_some() {
            bail!("Generate input must not declare a compact profile");
        }
        Ok(())
    }

    fn compact_profile(&self) -> Result<ProviderCompactProfile> {
        if self.operation != ProviderWireOperation::Compact {
            bail!("Compact input must declare operation=compact");
        }
        self.profile
            .ok_or_else(|| anyhow!("Compact input must declare a compact profile"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiReasoningMode {
    Adaptive,
    Enabled,
    Disabled,
}

impl OpenAiReasoningMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Adaptive => "adaptive",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct OpenAiReasoningIntent {
    mode: Option<OpenAiReasoningMode>,
    effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct OpenAiModelIntent {
    requested_context_window: Option<u64>,
    reasoning: Option<OpenAiReasoningIntent>,
}

impl OpenAiModelIntent {
    fn provider_metadata(&self) -> Value {
        let mut metadata = Map::new();
        if let Some(requested_context_window) = self.requested_context_window {
            metadata.insert(
                "requested_context_window".to_string(),
                Value::Number(requested_context_window.into()),
            );
        }
        if let Some(reasoning) = &self.reasoning {
            let mut value = Map::new();
            if let Some(mode) = reasoning.mode {
                value.insert("mode".to_string(), Value::String(mode.as_str().to_string()));
            }
            if let Some(effort) = &reasoning.effort {
                value.insert("effort".to_string(), Value::String(effort.clone()));
            }
            metadata.insert("reasoning".to_string(), Value::Object(value));
        }
        Value::Object(metadata)
    }
}

#[derive(Debug, Clone)]
struct PreparedOpenAiRequest {
    protocol: OpenAiWireProtocol,
    pathname: &'static str,
    body: Value,
    protocol_context: RestoredProtocolContext,
    model_intent: OpenAiModelIntent,
    translation_decisions: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderToolCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderMcpCall {
    pub id: String,
    pub server: String,
    pub method: String,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFinishReason {
    Stop,
    Length,
    ToolCall,
    ContentFilter,
    Error,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderInvocationResult {
    pub final_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ProviderToolCall>,
    #[serde(default)]
    pub mcp_calls: Vec<ProviderMcpCall>,
    #[serde(default)]
    pub usage: ProviderUsage,
    pub finish_reason: Option<ProviderFinishReason>,
    #[serde(default)]
    pub provider_metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderStreamEvent {
    ProtocolObservation {
        protocol: String,
        transport: String,
        direction: String,
        kind: String,
        body: String,
        encoding: String,
        status: Option<u16>,
    },

    NativeEvent {
        protocol: String,
        event: Value,
    },
    TextDelta {
        delta: String,
    },
    ReasoningDelta {
        delta: String,
    },
    ToolCallDelta {
        call_id: String,
        delta: Value,
    },
    ToolCallCommit {
        call: ProviderToolCall,
    },
    ResponsesOutputDelta {
        event: Value,
    },
    OutputItem {
        phase: ProviderOutputItemPhase,
        output_index: usize,
        item: Value,
    },
    UsageSnapshot {
        usage: ProviderUsage,
    },
    Finish {
        reason: ProviderFinishReason,
    },
    Error {
        error: ProviderRuntimeError,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOutputItemPhase {
    Added,
    Done,
}

#[derive(Debug, Default)]
struct ResponseToolCalls {
    calls: Vec<ProviderToolCall>,
    item_id_to_call_id: HashMap<String, String>,
    // Scaffolding is not a callable tool until a name has arrived.
    pending_namespaces: HashMap<String, String>,
    done_output_indices: BTreeSet<usize>,
}

impl std::ops::Deref for ResponseToolCalls {
    type Target = [ProviderToolCall];

    fn deref(&self) -> &Self::Target {
        &self.calls
    }
}

impl ResponseToolCalls {
    fn into_vec(self) -> Vec<ProviderToolCall> {
        self.calls
    }

    fn observe_namespace(&mut self, item: &Value) {
        if let Some(ns) = item.get("namespace").and_then(Value::as_str) {
            for key in ["id", "item_id", "call_id"] {
                if let Some(id) = item
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    self.pending_namespaces.insert(id.to_owned(), ns.to_owned());
                }
            }
        }
    }

    fn restore_namespace(&self, item: &mut Value) {
        if item["type"] != "function_call" || item["namespace"].is_string() {
            return;
        }
        if let Some(ns) = ["call_id", "id"].iter().find_map(|k| {
            let id = item[*k].as_str()?;
            self.find_by_id_or_item_id(id)
                .and_then(|call| call.namespace.as_ref())
                .or_else(|| self.pending_namespaces.get(id))
        }) {
            item["namespace"] = json!(ns);
        }
    }

    fn upsert_from_added_item(&mut self, item: Option<&Value>) {
        let Some(item) = item else {
            return;
        };
        self.observe_namespace(item);
        let has_stable_tool_identity = item
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty());
        if has_stable_tool_identity {
            self.upsert_from_item(Some(item));
        }
    }

    fn upsert_from_item(&mut self, item: Option<&Value>) {
        let item_id = response_item_id(item);
        if let Some(call) = provider_tool_call_from_response_item(item) {
            self.upsert(call, item_id);
        }
    }

    fn upsert(&mut self, mut call: ProviderToolCall, item_id: Option<String>) {
        if call.namespace.is_none() {
            call.namespace = self
                .pending_namespaces
                .get(&call.id)
                .or_else(|| self.pending_namespaces.get(item_id.as_ref()?))
                .cloned();
        }
        if let Some(item_id) = item_id.filter(|value| !value.is_empty()) {
            if item_id != call.id {
                if let Some(position) = self
                    .calls
                    .iter()
                    .position(|existing| existing.id == item_id)
                {
                    let previous = self.calls.remove(position);
                    merge_tool_call_fields(&mut call, previous);
                }
            }
            self.item_id_to_call_id.insert(item_id, call.id.clone());
        }
        upsert_tool_call(&mut self.calls, call);
    }

    fn find_by_id_or_item_id(&self, id: &str) -> Option<&ProviderToolCall> {
        let resolved_id = self
            .item_id_to_call_id
            .get(id)
            .map(String::as_str)
            .unwrap_or(id);
        self.calls.iter().find(|call| call.id == resolved_id)
    }

    fn call_id_for_item_id(&self, item_id: &str) -> Option<&str> {
        self.item_id_to_call_id.get(item_id).map(String::as_str)
    }
}

fn merge_tool_call_fields(call: &mut ProviderToolCall, previous: ProviderToolCall) {
    if call.namespace.is_none() {
        call.namespace = previous.namespace;
    }
    if call.name == "unknown_tool" && previous.name != "unknown_tool" {
        call.name = previous.name;
    }
    if tool_call_arguments_empty(&call.arguments) && !tool_call_arguments_empty(&previous.arguments)
    {
        call.arguments = previous.arguments;
    }
}

fn tool_call_arguments_empty(arguments: &Value) -> bool {
    match arguments {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuntimeInvocationEnvelope {
    pub events: Vec<ProviderStreamEvent>,
    pub result: ProviderInvocationResult,
}

/// Compact never reuses the Generate envelope. V2 carries only the opaque
/// provider-produced encrypted value after its completed-response checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result_type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderCompactResult {
    ResponseItems {
        operation: ProviderWireOperation,
        profile: ProviderCompactProfile,
        response_items: Vec<Value>,
    },
    CompletedOpaqueCompactionItem {
        operation: ProviderWireOperation,
        profile: ProviderCompactProfile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
        compaction_item: Value,
        encrypted_content: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRuntimeErrorKind {
    AuthFailed,
    EndpointUnreachable,
    ModelNotFound,
    RateLimited,
    ProviderUpstreamError,
    ProviderInvalidResponse,
    ProviderTransportUnavailable,
    ProviderTransportAdmissionFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderRuntimeError {
    pub kind: ProviderRuntimeErrorKind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_details: Option<Value>,
}

impl ProviderRuntimeError {
    pub fn normalize<M>(code: &str, message: M, provider_summary: Option<&str>) -> Self
    where
        M: Into<String>,
    {
        let message = message.into();
        let haystack = format!("{code} {message}").to_ascii_lowercase();
        let kind = if haystack.contains("auth")
            || haystack.contains("api_key")
            || haystack.contains("unauthorized")
            || haystack.contains("forbidden")
            || haystack.contains("401")
        {
            ProviderRuntimeErrorKind::AuthFailed
        } else if haystack.contains("rate")
            || haystack.contains("quota")
            || haystack.contains("too_many")
            || haystack.contains("429")
        {
            ProviderRuntimeErrorKind::RateLimited
        } else if (haystack.contains("model") && haystack.contains("not found"))
            || haystack.contains("unknown_model")
            || haystack.contains("model_not_found")
        {
            ProviderRuntimeErrorKind::ModelNotFound
        } else if haystack.contains("timeout")
            || haystack.contains("connect")
            || haystack.contains("unreachable")
            || haystack.contains("refused")
            || haystack.contains("dns")
            || haystack.contains("503")
        {
            ProviderRuntimeErrorKind::EndpointUnreachable
        } else {
            ProviderRuntimeErrorKind::ProviderInvalidResponse
        };

        Self {
            kind,
            message,
            provider_summary: provider_summary.map(ToOwned::to_owned),
            provider_details: None,
        }
    }
}

impl fmt::Display for ProviderRuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.provider_summary {
            Some(summary) => write!(formatter, "{:?}: {} ({summary})", self.kind, self.message),
            None => write!(formatter, "{:?}: {}", self.kind, self.message),
        }
    }
}

impl std::error::Error for ProviderRuntimeError {}

const NATIVE_HISTORY_MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
const NATIVE_HISTORY_MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;

// A response owns only its new items. Earlier responses remain available through
// shared immutable nodes until no retained response needs them for replay.
struct ResponseHistory {
    previous: Option<Arc<ResponseHistory>>,
    items: Vec<Value>,
    item_count: usize,
    encoded_bytes: usize,
}

impl ResponseHistory {
    fn new(previous: Option<Arc<Self>>, items: Vec<Value>, encoded_items_bytes: usize) -> Self {
        let previous_count = previous.as_ref().map_or(0, |node| node.item_count);
        let previous_bytes = previous.as_ref().map_or(2, |node| node.encoded_bytes);
        let item_count = previous_count + items.len();
        let encoded_bytes = previous_bytes
            + encoded_items_bytes
            + usize::from(previous_count > 0 && !items.is_empty());
        Self {
            previous,
            items,
            item_count,
            encoded_bytes,
        }
    }

    fn append_to(&self, output: &mut Vec<Value>) {
        let mut nodes = Vec::new();
        let mut current = Some(self);
        while let Some(node) = current {
            nodes.push(node);
            current = node.previous.as_deref();
        }
        for node in nodes.into_iter().rev() {
            output.extend(node.items.iter().cloned());
        }
    }
}

pub struct OpenAiProviderRuntime {
    websocket_sessions: HashMap<String, ResponsesWebsocketSession>,
    websocket_response_ids_seen: HashSet<String>,
    websocket_response_owners: HashMap<String, WebsocketResponseOwner>,
    websocket_invalid_associations: HashSet<String>,
    websocket_response_order: std::collections::VecDeque<String>,
    websocket_turn_states_by_response_id: HashMap<String, String>,
    websocket_chain_inputs_by_response_id: HashMap<String, Arc<ResponseHistory>>,
    websocket_chain_scopes_by_response_id: HashMap<String, String>,
    websocket_native_history_sizes: HashMap<String, usize>,
    websocket_native_history_order: std::collections::VecDeque<String>,
    websocket_native_history_bytes: usize,
    websocket_clock: Arc<dyn WebsocketClock>,
    websocket_lifecycle_policy: WebsocketLifecyclePolicy,
    websocket_next_socket_generation: u64,
    websocket_logical_sessions: HashMap<String, String>,
    close_ledger: close::CloseLedger,
    close_worker_incarnation: Option<u64>,
}

impl fmt::Debug for OpenAiProviderRuntime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenAiProviderRuntime")
            .field("websocket_sessions", &self.websocket_sessions)
            .field(
                "websocket_response_ids_seen",
                &self.websocket_response_ids_seen,
            )
            .field("websocket_response_owners", &self.websocket_response_owners)
            .field(
                "websocket_next_socket_generation",
                &self.websocket_next_socket_generation,
            )
            .finish_non_exhaustive()
    }
}

impl Default for OpenAiProviderRuntime {
    fn default() -> Self {
        Self {
            websocket_sessions: HashMap::new(),
            websocket_response_ids_seen: HashSet::new(),
            websocket_response_owners: HashMap::new(),
            websocket_invalid_associations: HashSet::new(),
            websocket_response_order: std::collections::VecDeque::new(),
            websocket_turn_states_by_response_id: HashMap::new(),
            websocket_chain_inputs_by_response_id: HashMap::new(),
            websocket_chain_scopes_by_response_id: HashMap::new(),
            websocket_native_history_sizes: HashMap::new(),
            websocket_native_history_order: std::collections::VecDeque::new(),
            websocket_native_history_bytes: 0,
            websocket_clock: Arc::new(SystemWebsocketClock),
            websocket_lifecycle_policy: WebsocketLifecyclePolicy::default(),
            websocket_next_socket_generation: 1,
            websocket_logical_sessions: HashMap::new(),
            close_ledger: close::CloseLedger::default(),
            close_worker_incarnation: None,
        }
    }
}

impl OpenAiProviderRuntime {
    pub async fn handle_request(
        &mut self,
        request: ProviderStdioRequest,
    ) -> Result<ProviderStdioResponse> {
        match request.method.as_str() {
            "validate" => {
                let config = normalize_provider_config(&request.input)?;
                let model_count = if config.validate_model {
                    request_json(&config, "/models", Method::GET, None)
                        .await?
                        .get("data")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0)
                } else {
                    0
                };
                Ok(ProviderStdioResponse::ok(json!({
                    "ok": true,
                    "provider_code": PROVIDER_CODE,
                    "sanitized": {
                        "base_url": config.base_url,
                        "api_key": "***",
                        "organization": config.organization,
                        "project": config.project,
                        "transport_mode": config.transport_mode.as_str(),
                        "proxy_url": config.proxy_url.as_ref().map(|_| "***"),
                    },
                    "model_count": model_count,
                })))
            }
            "list_models" => {
                let config = normalize_provider_config(&request.input)?;
                let payload = request_json(&config, "/models", Method::GET, None).await?;
                Ok(ProviderStdioResponse::ok(json!(normalize_model_entries(
                    payload.get("data").unwrap_or(&Value::Null)
                )?)))
            }
            "invoke" => {
                if request.input.get("operation").and_then(Value::as_str) == Some("count_tokens") {
                    return Ok(ProviderStdioResponse::ok(count_tokens_result(
                        request.input,
                    )));
                }
                let input: ProviderInvocationInput = serde_json::from_value(request.input)?;
                let output = match input.operation {
                    ProviderWireOperation::Generate => {
                        serde_json::to_value(self.invoke_response(input).await?)?
                    }
                    ProviderWireOperation::Compact => {
                        serde_json::to_value(self.invoke_compact_response(input).await?)?
                    }
                    ProviderWireOperation::CountTokens => unreachable!("handled above"),
                };
                Ok(ProviderStdioResponse::ok(output))
            }
            "transport_session" => {
                let command: TransportSessionCommand = serde_json::from_value(request.input)?;
                let receipt = self.control_transport_session(command).await?;
                Ok(ProviderStdioResponse::ok(serde_json::to_value(receipt)?))
            }
            other => Ok(ProviderStdioResponse::error(
                "provider_invalid_response",
                format!("unsupported method: {other}"),
            )),
        }
    }

    /// Dropping an in-flight call can leave a partially written WebSocket request.
    /// Discard its socket and preserve truthful close evidence for the next call.
    pub fn abandon_inflight_transport(&mut self) {
        let now = self.websocket_clock.now();
        for (_, session) in self.websocket_sessions.drain() {
            if let Some(identity) = &session.close_identity {
                self.close_ledger.released(
                    identity,
                    Some(close::NoAckReason::TransportError),
                    now.saturating_duration_since(session.created_at),
                    now,
                );
            }
        }
        self.close_ledger.abandon_active(now);
        self.websocket_logical_sessions.clear();
    }

    pub async fn handle_invoke_request_streaming<F>(
        &mut self,
        input: Value,
        on_event: F,
    ) -> Result<ProviderInvocationResult>
    where
        F: FnMut(&ProviderStreamEvent) -> Result<()>,
    {
        let mut input = input;
        let observation_enabled = protocol_observation::take_enabled(&mut input);
        if !observation_enabled {
            return {
                let input: ProviderInvocationInput = serde_json::from_value(input)?;
                input.ensure_generate_operation()?;
                let output = self
                    .invoke_response_with_event_sink(input, on_event)
                    .await?;
                Ok(output.result)
            };
        }
        let protocol = input
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        protocol_observation::capture(protocol, on_event, |on_event| async move {
            let input: ProviderInvocationInput = serde_json::from_value(input)?;
            input.ensure_generate_operation()?;
            let output = self
                .invoke_response_with_event_sink(input, on_event)
                .await?;
            Ok(output.result)
        })
        .await
    }

    async fn control_transport_session(
        &mut self,
        command: TransportSessionCommand,
    ) -> Result<TransportSessionReceipt> {
        command.validate()?;
        let identity = close::CloseIdentity::command(&command);
        let Some(identity) = identity else {
            return Ok(close::missing_receipt(&command));
        };
        if self.close_worker_incarnation != Some(identity.worker_incarnation) {
            return Ok(close::missing_receipt(&command));
        }
        let now = self.websocket_clock.now();
        self.close_ledger.prune(now);
        if let Some(receipt) = self.close_ledger.completed(&identity) {
            return Ok(receipt);
        }
        let keys: Vec<_> = self
            .websocket_sessions
            .iter()
            .filter(|(_, session)| session.close_identity.as_ref() == Some(&identity))
            .map(|(key, _)| key.clone())
            .collect();
        if keys.is_empty() {
            if let Some(receipt) = self.close_ledger.complete(&identity, &command, now) {
                return Ok(receipt);
            }
        }
        if keys.is_empty()
            && self.websocket_sessions.values().any(|session| {
                session
                    .close_identity
                    .as_ref()
                    .is_some_and(|bound| bound.logical_session_id == identity.logical_session_id)
            })
        {
            return Err(anyhow::Error::new(ProviderRuntimeError {
                kind: ProviderRuntimeErrorKind::ProviderTransportUnavailable,
                message: "transport session identity fence rejected the command".into(),
                provider_summary: None,
                provider_details: None,
            }));
        }
        if command.deadline_unix_ms <= close::unix_time_ms() {
            bail!("transport session command deadline has expired");
        }
        let remaining = Duration::from_millis(
            u64::try_from(
                command
                    .deadline_unix_ms
                    .saturating_sub(close::unix_time_ms()),
            )
            .unwrap_or(0),
        );
        let deadline = tokio::time::Instant::now()
            + remaining.min(self.websocket_lifecycle_policy.close_ack_timeout);
        for key in keys {
            if let Some(session) = self.websocket_sessions.remove(&key) {
                let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
                self.release_session(session, timeout).await;
                self.websocket_logical_sessions
                    .retain(|_, candidate| candidate != &key);
            }
        }
        Ok(self
            .close_ledger
            .complete(&identity, &command, self.websocket_clock.now())
            .unwrap_or_else(|| close::missing_receipt(&command)))
    }

    async fn release_session(&mut self, session: ResponsesWebsocketSession, timeout: Duration) {
        let identity = session.close_identity.clone();
        let age = self
            .websocket_clock
            .now()
            .saturating_duration_since(session.created_at);
        let observation = close::release_socket(session, timeout).await;
        if let Some(identity) = identity {
            self.close_ledger
                .released(&identity, observation, age, self.websocket_clock.now());
        }
    }

    async fn invoke_response(
        &mut self,
        input: ProviderInvocationInput,
    ) -> Result<RuntimeInvocationEnvelope> {
        self.invoke_response_with_event_sink(input, |_| Ok(()))
            .await
    }

    async fn invoke_compact_response(
        &mut self,
        input: ProviderInvocationInput,
    ) -> Result<ProviderCompactResult> {
        let profile = input.compact_profile()?;
        let config = normalize_provider_config(&input.provider_config)?;
        let pathname = match profile {
            ProviderCompactProfile::ResponsesCompact => "/responses/compact",
            ProviderCompactProfile::ResponsesCompactionV2 => "/responses",
        };
        let request = prepare_openai_request(
            &input,
            OpenAiWireProtocol::Responses,
            pathname,
            build_compact_body(&input, profile)?,
        )?;
        let payload = request_json_with_protocol_context(
            &config,
            request.pathname,
            Method::POST,
            Some(request.body),
            &request.protocol_context,
        )
        .await?;
        compact_result_from_upstream(profile, payload)
    }
}

pub async fn handle_request(request: ProviderStdioRequest) -> Result<ProviderStdioResponse> {
    OpenAiProviderRuntime::default()
        .handle_request(request)
        .await
}

pub async fn handle_invoke_request_streaming<F>(
    input: Value,
    on_event: F,
) -> Result<ProviderInvocationResult>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    OpenAiProviderRuntime::default()
        .handle_invoke_request_streaming(input, on_event)
        .await
}

fn normalize_provider_config(input: &Value) -> Result<ProviderConfig> {
    let config = input
        .as_object()
        .ok_or_else(|| anyhow!("provider_config must be an object"))?;
    let (base_url, inference_endpoint) =
        provider_observation::endpoint::resolve(config, Some(DEFAULT_BASE_URL))?;
    Ok(ProviderConfig {
        base_url,
        inference_endpoint,
        api_key: require_text(config.get("api_key"), "api_key")?,
        organization: optional_text(config.get("organization")),
        project: optional_text(config.get("project")),
        validate_model: config
            .get("validate_model")
            .and_then(Value::as_bool)
            .unwrap_or(DEFAULT_VALIDATE_MODEL),
        transport_mode: normalize_transport_mode(config.get("transport_mode"))?,
        proxy_url: normalize_proxy_url(config.get("proxy_url"))?,
    })
}

fn provider_config_for_invocation(input: &ProviderInvocationInput) -> Result<ProviderConfig> {
    let mut config = normalize_provider_config(&input.provider_config)?;
    if let Some(proxy_url) = input.required_network_egress_proxy_url()? {
        config.proxy_url = Some(proxy_url);
    }
    Ok(config)
}

fn normalize_transport_mode(value: Option<&Value>) -> Result<OpenAiTransportMode> {
    let Some(value) = value else {
        return Ok(OpenAiTransportMode::HttpSse);
    };
    let text = value_to_string(value).trim().to_ascii_lowercase();
    match text.as_str() {
        "" | "auto" => Ok(OpenAiTransportMode::Auto),
        "http_sse" | "sse" | "http" => Ok(OpenAiTransportMode::HttpSse),
        "responses_websocket" | "websocket" | "ws" => Ok(OpenAiTransportMode::ResponsesWebsocket),
        other => bail!("unsupported transport_mode: {other}"),
    }
}

/// Resolves the Responses transport declared by this LLM node. A missing node
/// option preserves the provider-instance setting so existing published flows
/// keep their transport behavior after the provider upgrade.
fn resolve_responses_node_transport(
    config: &ProviderConfig,
    input: &ProviderInvocationInput,
) -> Result<OpenAiTransportMode> {
    match input
        .model_parameters
        .get("transport_preference")
        .or_else(|| input.model_parameters.get("responses_transport_policy"))
    {
        Some(Value::String(policy)) => match policy.as_str() {
            "force_http_sse" => return Ok(OpenAiTransportMode::HttpSse),
            "force_websocket" => return Ok(OpenAiTransportMode::ForceWebsocket),
            "inherit" => {}
            _ => bail!("unsupported responses_transport_policy: {policy}"),
        },
        Some(_) => bail!("responses_transport_policy must be a string"),
        None => match input.model_parameters.get("use_responses_websocket") {
            Some(Value::Bool(true)) => return Ok(OpenAiTransportMode::ForceWebsocket),
            // The historical false value was the default, so it now inherits.
            Some(Value::Bool(false)) | None => {}
            Some(_) => bail!("use_responses_websocket must be a boolean"),
        },
    }
    Ok(match input.client_transport {
        Some(ProviderClientTransport::Http) => OpenAiTransportMode::HttpSse,
        Some(ProviderClientTransport::Websocket) => OpenAiTransportMode::ResponsesWebsocket,
        None => config.transport_mode,
    })
}

fn require_text(value: Option<&Value>, field: &str) -> Result<String> {
    let text = value
        .map(value_to_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    if text.is_empty() {
        bail!("{field} is required");
    }
    Ok(text)
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    let text = value
        .map(value_to_string)
        .unwrap_or_default()
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}

fn normalize_proxy_url(value: Option<&Value>) -> Result<Option<String>> {
    let Some(proxy_url) = optional_text(value) else {
        return Ok(None);
    };
    let parsed = Url::parse(&proxy_url).with_context(|| "invalid proxy_url")?;
    if parsed.scheme() != "http" {
        bail!("proxy_url must use http scheme");
    }
    Ok(Some(parsed.to_string()))
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn build_json_headers(
    config: &ProviderConfig,
    include_json_body: bool,
    protocol_context: &RestoredProtocolContext,
) -> Result<HeaderMap> {
    build_headers(
        config,
        include_json_body,
        "application/json",
        protocol_context,
    )
}

fn build_stream_headers(
    config: &ProviderConfig,
    protocol_context: &RestoredProtocolContext,
) -> Result<HeaderMap> {
    build_headers(config, true, "text/event-stream", protocol_context)
}

fn build_headers(
    config: &ProviderConfig,
    include_json_body: bool,
    accept: &'static str,
    protocol_context: &RestoredProtocolContext,
) -> Result<HeaderMap> {
    let mut headers = build_base_headers(config, include_json_body, accept)?;
    append_protocol_headers(&mut headers, protocol_context)?;
    inject_provider_auth(&mut headers, config)?;
    Ok(headers)
}

fn build_base_headers(
    config: &ProviderConfig,
    include_json_body: bool,
    accept: &'static str,
) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static(accept));
    if include_json_body {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    if let Some(organization) = &config.organization {
        headers.insert(
            HeaderName::from_static("openai-organization"),
            HeaderValue::from_str(organization).context("invalid organization header")?,
        );
    }
    if let Some(project) = &config.project {
        headers.insert(
            HeaderName::from_static("openai-project"),
            HeaderValue::from_str(project).context("invalid project header")?,
        );
    }
    Ok(headers)
}

fn inject_provider_auth(headers: &mut HeaderMap, config: &ProviderConfig) -> Result<()> {
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", config.api_key))
            .context("invalid api_key for authorization header")?,
    );
    Ok(())
}

fn build_http_client(config: &ProviderConfig) -> Result<reqwest::Client> {
    thread_local! {
        static CLIENT: RefCell<Option<(String, reqwest::Client)>> = const { RefCell::new(None) };
    }
    let key = format!(
        "{:?}",
        (
            &config.base_url,
            credential_fingerprint(&config.api_key),
            &config.organization,
            &config.project,
            &config.proxy_url,
            config.transport_mode.as_str(),
        )
    );
    if let Some(client) = CLIENT.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .filter(|(existing, _)| existing == &key)
            .map(|(_, client)| client.clone())
    }) {
        return Ok(client);
    }
    let mut builder = reqwest::Client::builder();
    if let Some(proxy_url) = &config.proxy_url {
        builder = builder.proxy(reqwest::Proxy::all(proxy_url).context("invalid proxy_url")?);
    }
    let client = builder.build().context("building OpenAI HTTP client")?;
    CLIENT.with(|cache| *cache.borrow_mut() = Some((key, client.clone())));
    Ok(client)
}

fn sanitize_reqwest_error(error: reqwest::Error, config: &ProviderConfig) -> anyhow::Error {
    anyhow!(redact_config_secrets(config, &error.to_string()))
}

fn redact_config_secrets(config: &ProviderConfig, message: &str) -> String {
    let mut sanitized = message.replace(&config.api_key, "***");
    if let Some(proxy_url) = &config.proxy_url {
        sanitized = sanitized.replace(proxy_url, "***");
    }
    sanitized
}

fn build_inference_url(
    config: &ProviderConfig,
    pathname: &str,
    protocol_context: &RestoredProtocolContext,
) -> Result<Url> {
    let mut url = provider_observation::endpoint::request_url(
        &config.base_url,
        config.inference_endpoint.as_deref(),
        pathname,
    )?;
    append_protocol_query(&mut url, protocol_context)?;
    Ok(url)
}

// Compaction can also POST to /responses, but always uses the service base.
fn build_url_with_protocol_context(
    config: &ProviderConfig,
    pathname: &str,
    protocol_context: &RestoredProtocolContext,
) -> Result<String> {
    let mut url = provider_observation::endpoint::request_url(&config.base_url, None, pathname)?;
    append_protocol_query(&mut url, protocol_context)?;
    Ok(url.to_string())
}

async fn request_json(
    config: &ProviderConfig,
    pathname: &str,
    method: Method,
    body: Option<Value>,
) -> Result<Value> {
    request_json_with_protocol_context(
        config,
        pathname,
        method,
        body,
        &RestoredProtocolContext::default(),
    )
    .await
}

async fn request_json_with_protocol_context(
    config: &ProviderConfig,
    pathname: &str,
    method: Method,
    body: Option<Value>,
    protocol_context: &RestoredProtocolContext,
) -> Result<Value> {
    let client = build_http_client(config)?;
    let mut request = client
        .request(
            method,
            build_url_with_protocol_context(config, pathname, protocol_context)?,
        )
        .headers(build_json_headers(
            config,
            body.is_some(),
            protocol_context,
        )?);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send_observed()
        .await
        .map_err(|error| sanitize_reqwest_error(error, config))?;
    let status = response.status();
    if !status.is_success() {
        return Err(provider_upstream_error_from_response(response)
            .await?
            .into());
    }
    let text = response.observed_text().await?;
    parse_json_response_text(&text)
}

fn parse_json_response_text(text: &str) -> Result<Value> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text).with_context(|| "provider returned invalid JSON")
}

async fn provider_upstream_error_from_response(
    response: reqwest::Response,
) -> Result<ProviderRuntimeError> {
    let status = response.status();
    let headers = response.headers().clone();
    let raw_body = response.observed_text().await?;
    Ok(provider_upstream_error_from_parts(
        status, &headers, raw_body,
    ))
}

fn provider_upstream_error_from_parts(
    status: reqwest::StatusCode,
    headers: &HeaderMap,
    raw_body: String,
) -> ProviderRuntimeError {
    let parsed = upstream_error::parse_http(&raw_body);
    let fallback = if raw_body.is_empty() {
        format!("HTTP {status}")
    } else {
        raw_body.clone()
    };
    let mut error = upstream_error::error(
        parsed.as_ref().and_then(|value| value.get("error")),
        &fallback,
        Some(status.as_u16()),
        Some(&raw_body),
    );
    let details = error
        .provider_details
        .as_mut()
        .unwrap()
        .as_object_mut()
        .unwrap();
    // Retain the existing status projection while exposing the canonical fact.
    details.insert("status".into(), json!(status.as_u16()));
    if let Some(request_id) = response_request_id(headers) {
        details.insert("request_id".into(), json!(request_id));
    }
    error
}

fn response_request_id(headers: &HeaderMap) -> Option<String> {
    ["x-request-id", "request-id", "openai-request-id", "cf-ray"]
        .iter()
        .find_map(|name| {
            headers
                .get(*name)
                .and_then(|value| value.to_str().ok())
                .filter(|value| !value.trim().is_empty())
                .map(|value| value.chars().take(128).collect())
        })
}

fn normalize_model_entries(raw: &Value) -> Result<Vec<ProviderModelDescriptor>> {
    let entries = raw
        .as_array()
        .ok_or_else(|| anyhow!("model list response must contain data array"))?;
    entries.iter().map(normalize_model_entry).collect()
}

fn normalize_model_entry(entry: &Value) -> Result<ProviderModelDescriptor> {
    let model_id = entry
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("model id is required"))?
        .to_string();
    Ok(ProviderModelDescriptor {
        display_name: model_id.clone(),
        model_id,
        source: "dynamic".to_string(),
        supports_streaming: true,
        supports_tool_call: true,
        supports_multimodal: true,
        context_window: None,
        max_output_tokens: None,
        provider_metadata: json!({ "owned_by": entry.get("owned_by").cloned().unwrap_or(Value::Null) }),
    })
}

impl OpenAiProviderRuntime {
    async fn invoke_response_with_event_sink<F>(
        &mut self,
        input: ProviderInvocationInput,
        on_event: F,
    ) -> Result<RuntimeInvocationEnvelope>
    where
        F: FnMut(&ProviderStreamEvent) -> Result<()>,
    {
        let identity = transport_session_directive(&input)
            .ok()
            .flatten()
            .as_ref()
            .and_then(close::CloseIdentity::directive);
        if let Some(identity) = identity.as_ref() {
            if self
                .close_worker_incarnation
                .is_some_and(|bound| bound != identity.worker_incarnation)
            {
                bail!("worker incarnation fence rejected invocation");
            }
            self.close_worker_incarnation = Some(identity.worker_incarnation);
            // A logical transport generation needs closure evidence even when
            // this invocation uses HTTP and never opens a WebSocket resource.
            self.close_ledger
                .reserve(identity.clone(), self.websocket_clock.now())?;
        }
        self.invoke_response_with_recovery(input, on_event)
            .await
            .map_err(|error| self.attach_final_closure(identity.as_ref(), error))
    }

    async fn invoke_response_with_recovery<F>(
        &mut self,
        mut input: ProviderInvocationInput,
        mut on_event: F,
    ) -> Result<RuntimeInvocationEnvelope>
    where
        F: FnMut(&ProviderStreamEvent) -> Result<()>,
    {
        input.ensure_generate_operation()?;
        let config = provider_config_for_invocation(&input)?;
        let scopes = if openai_wire_protocol(&input)? == OpenAiWireProtocol::Chat {
            chat_scopes::Scopes::project(
                &mut input.tools,
                input.model_parameters.get_mut("tool_choice"),
                input
                    .messages
                    .iter_mut()
                    .filter_map(|m| m.tool_calls.as_mut()),
            )?
        } else {
            chat_scopes::Scopes::default()
        };
        let mut on_event = |event: &ProviderStreamEvent| scopes.emit(event, &mut on_event);
        let request = build_openai_generate_request(&input)?;
        let body = request.body.clone();
        let native_passthrough = input.native_transport.is_some();
        let recovery_directive =
            directive_from_run_context(&input.run_context).map_err(|message| anyhow!(message))?;
        let transport_mode = if request.protocol == OpenAiWireProtocol::Chat {
            OpenAiTransportMode::HttpSse
        } else {
            resolve_responses_node_transport(&config, &input)?
        };
        if native_passthrough
            && transport_mode == OpenAiTransportMode::HttpSse
            && self.responses_body_uses_websocket_response_cursor(&body)
        {
            bail!("native WebSocket continuation cannot switch to HTTP");
        }
        let semantic_output = std::sync::atomic::AtomicBool::new(false);
        let mut on_event = |event: &ProviderStreamEvent| {
            if websocket_event_commits_output(event) {
                semantic_output.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if !native_passthrough && is_native_output_event(event) {
                return Ok(());
            }
            on_event(event)
        };
        let mut output = match transport_mode {
            OpenAiTransportMode::HttpSse => {
                let constraints = recovery_directive
                    .as_ref()
                    .map(ProviderRecoveryDirective::constraints)
                    .unwrap_or_else(|| {
                        RecoveryConstraints::standalone(if native_passthrough {
                            RecoveryPolicyKind::NativeOpaque
                        } else {
                            RecoveryPolicyKind::SemanticMapped
                        })
                    });
                let mut recovery = RecoveryFsm::new(constraints);
                if recovery.begin_attempt().is_err() {
                    let mut error = WebsocketInvocationError::fallback_blocked(
                        recovery_diagnostics::transport_error(
                            "attempt_admission",
                            "deadline_exceeded",
                            None,
                        ),
                    );
                    error.recovery_transport = RecoveryTransport::ProviderHttp;
                    let mut diagnostic = recovery_diagnostics::failure(&error.source, None, None);
                    diagnostic["attempt"] = Value::Null;
                    diagnostic["consumed_attempts"] = json!(0);
                    error.failure_diagnostics.push(diagnostic);
                    return Err(recovery_error_source(error, recovery_directive.as_ref()));
                }
                match invoke_openai_http_sse(
                    &config,
                    request.protocol,
                    request.pathname,
                    body,
                    input.model.clone(),
                    &mut on_event,
                    native_passthrough,
                    &request.protocol_context,
                )
                .await
                {
                    Ok(mut output) => {
                        scopes.restore(&mut output);
                        attach_managed_recovery_receipt(
                            &mut output,
                            recovery_directive.as_ref(),
                            Some(RecoveryTransition {
                                attempt: 0,
                                commit_level: recovery::CommitLevel::Terminal,
                                disposition: RecoveryDisposition::SemanticTerminal,
                                reason: recovery::RecoveryReason::SemanticCompleted,
                            }),
                            RecoveryTransport::ProviderHttp,
                            None,
                        )?;
                        Ok(output)
                    }
                    Err(source) => {
                        let mut error = WebsocketInvocationError::fallback_blocked(source);
                        error.recovery_transport = RecoveryTransport::ProviderHttp;
                        error.transition = Some(http_failure_transition(
                            &mut recovery,
                            &error.source,
                            semantic_output.load(std::sync::atomic::Ordering::Relaxed),
                        ));
                        let mut diagnostic =
                            recovery_diagnostics::failure(&error.source, None, None);
                        diagnostic["attempt"] = json!(0);
                        diagnostic["consumed_attempts"] = json!(1);
                        error.failure_diagnostics.push(diagnostic);
                        Err(recovery_error_source(error, recovery_directive.as_ref()))
                    }
                }
            }
            OpenAiTransportMode::ForceWebsocket => {
                match self
                    .invoke_response_websocket_with_cursor_retry(
                        &config,
                        &input,
                        body.clone(),
                        &request.protocol_context,
                        recovery_directive.as_ref(),
                        false,
                        &mut on_event,
                    )
                    .await
                {
                    Ok(output) => Ok(output),
                    Err(error) => Err(recovery_error_source(error, recovery_directive.as_ref())),
                }
            }
            OpenAiTransportMode::Auto | OpenAiTransportMode::ResponsesWebsocket => {
                let requires_websocket_cursor = self
                    .responses_body_uses_websocket_response_cursor(&body)
                    || (native_passthrough && responses_body_previous_response_id(&body).is_some());
                match self
                    .invoke_response_websocket_with_cursor_retry(
                        &config,
                        &input,
                        body.clone(),
                        &request.protocol_context,
                        recovery_directive.as_ref(),
                        true,
                        &mut on_event,
                    )
                    .await
                {
                    Ok(output) => Ok(output),
                    Err(mut error)
                        if error.disposition
                            == Some(RecoveryDisposition::PreCommitHttpFallback)
                            && (!requires_websocket_cursor
                                || error.native_full_context_retry_body.is_some())
                            && can_fallback_to_http(&error.source) =>
                    {
                        if !begin_http_fallback(&mut error) {
                            return Err(recovery_error_source(error, recovery_directive.as_ref()));
                        }
                        let fallback_body = error
                            .native_full_context_retry_body
                            .take()
                            .map(|context| context.body)
                            .unwrap_or(body);
                        let fallback = invoke_openai_http_sse(
                            &config,
                            request.protocol,
                            request.pathname,
                            fallback_body,
                            input.model.clone(),
                            &mut on_event,
                            native_passthrough,
                            &request.protocol_context,
                        )
                        .await;
                        let mut output = match fallback {
                            Ok(output) => output,
                            Err(fallback_error) => {
                                return Err(recovery_fallback_error_source(
                                    error,
                                    recovery_directive.as_ref(),
                                    fallback_error,
                                    semantic_output.load(std::sync::atomic::Ordering::Relaxed),
                                ));
                            }
                        };
                        attach_managed_recovery_receipt(
                            &mut output,
                            recovery_directive.as_ref(),
                            error.transition,
                            RecoveryTransport::ProviderHttp,
                            None,
                        )?;
                        if !error.failure_diagnostics.is_empty() {
                            output.result.provider_metadata[recovery_diagnostics::KEY] =
                                recovery_diagnostics::summary(&error.failure_diagnostics);
                        }
                        if let Some(original_failure) = error.original_failure {
                            output.result.provider_metadata
                                [recovery::RECOVERY_ORIGINAL_ERROR_METADATA_KEY] =
                                serde_json::to_value(original_failure)?;
                        }
                        Ok(output)
                    }
                    Err(error) => Err(recovery_error_source(error, recovery_directive.as_ref())),
                }
            }
        }?;
        if !native_passthrough {
            output.events.retain(|event| !is_native_output_event(event));
        }
        attach_openai_model_intent(&mut output, &request.model_intent);
        append_request_translation_decisions(
            &mut output.result.provider_metadata,
            request.translation_decisions.iter().copied(),
        )?;
        attach_foreign_protocol_context_decision(
            &mut output.result.provider_metadata,
            input.client_protocol_envelope.as_ref(),
        )?;
        Ok(output)
    }

    async fn invoke_response_websocket_with_cursor_retry<F>(
        &mut self,
        config: &ProviderConfig,
        input: &ProviderInvocationInput,
        body: Value,
        protocol_context: &RestoredProtocolContext,
        recovery_directive: Option<&ProviderRecoveryDirective>,
        allow_http_fallback: bool,
        on_event: &mut F,
    ) -> Result<RuntimeInvocationEnvelope, WebsocketInvocationError>
    where
        F: FnMut(&ProviderStreamEvent) -> Result<()>,
    {
        let mut retry_body = body;
        let policy = if input.native_transport.is_some() {
            RecoveryPolicyKind::NativeOpaque
        } else {
            RecoveryPolicyKind::SemanticMapped
        };
        let constraints = recovery_directive
            .map(ProviderRecoveryDirective::constraints)
            .unwrap_or_else(|| RecoveryConstraints::standalone(policy));
        if constraints.policy != policy {
            return Err(WebsocketInvocationError::fallback_blocked(anyhow!(
                "provider recovery policy does not match the invocation protocol mode"
            )));
        }
        let mut recovery =
            RecoveryFsm::new(constraints).with_http_fallback_allowed(allow_http_fallback);
        let mut last_transition: Option<RecoveryTransition> = None;
        // The first failure is never dropped: when a bounded recovery attempt
        // fails too, both the original transport failure and the final state
        // stay auditable on the returned typed error.
        let mut first_failure: Option<ProviderRuntimeError> = None;
        let mut failure_diagnostics = Vec::new();
        // Owned by this invocation and constructed only from scoped raw history.
        // A rebuild decision or a cursor-free delta alone cannot authorize HTTP.
        let mut native_full_context_retry_body: Option<NativeFullContextRetryBody> = None;
        loop {
            let attempt = match recovery.begin_attempt() {
                Ok(attempt) => attempt,
                Err(transition) => {
                    let mut error = WebsocketInvocationError::fallback_blocked(
                        recovery_diagnostics::transport_error(
                            "attempt_admission",
                            if transition.reason == recovery::RecoveryReason::DeadlineExceeded {
                                "deadline_exceeded"
                            } else {
                                "budget_exhausted"
                            },
                            None,
                        ),
                    );
                    if recovery.consumed_attempts() > 0 {
                        error.transition = Some(transition);
                    }
                    let mut diagnostic = recovery_diagnostics::failure(&error.source, None, None);
                    diagnostic["attempt"] = if recovery.consumed_attempts() == 0 {
                        Value::Null
                    } else {
                        json!(recovery.last_attempt())
                    };
                    diagnostic["consumed_attempts"] = json!(recovery.consumed_attempts());
                    diagnostic["recovery_decision"] =
                        json!(recovery_diagnostics::decision(transition, false));
                    if failure_diagnostics.len() < 16 {
                        failure_diagnostics.push(diagnostic);
                    }
                    error.original_failure = first_failure;
                    error.failure_diagnostics = failure_diagnostics;
                    return Err(error);
                }
            };
            let retry_response_id =
                responses_body_previous_response_id(&retry_body).map(ToOwned::to_owned);
            match self
                .invoke_response_websocket(
                    config,
                    input,
                    retry_body.clone(),
                    protocol_context,
                    recovery_directive,
                    on_event,
                )
                .await
            {
                Ok(mut output) => {
                    let socket_incarnation =
                        websocket_session_incarnation(&self.websocket_sessions, config, input)
                            .or_else(|| {
                                output
                                    .result
                                    .response_id
                                    .as_deref()
                                    .and_then(|id| self.websocket_response_owners.get(id))
                                    .map(|owner| owner.generation)
                            });
                    attach_managed_recovery_receipt(
                        &mut output,
                        recovery_directive,
                        Some(match last_transition {
                            Some(mut transition) => {
                                transition.attempt = attempt;
                                transition
                            }
                            None => RecoveryTransition {
                                attempt,
                                commit_level: recovery::CommitLevel::Terminal,
                                disposition: RecoveryDisposition::SemanticTerminal,
                                reason: recovery::RecoveryReason::SemanticCompleted,
                            },
                        }),
                        RecoveryTransport::AiNativeWebSocket,
                        socket_incarnation,
                    )
                    .map_err(WebsocketInvocationError::fallback_blocked)?;
                    if !failure_diagnostics.is_empty() {
                        output.result.provider_metadata[recovery_diagnostics::KEY] =
                            recovery_diagnostics::summary(&failure_diagnostics);
                    }
                    return Ok(output);
                }
                Err(mut error) => {
                    if error.semantic_committed {
                        recovery.observe_semantic_event();
                    }
                    let mut diagnostic = recovery_diagnostics::failure(
                        &error.source,
                        error.socket_incarnation,
                        retry_response_id
                            .as_deref()
                            .and_then(|id| self.websocket_response_owners.get(id))
                            .map(|owner| owner.generation),
                    );
                    diagnostic["transport_generation"] = json!(error.transport_generation);
                    diagnostic["attempt"] = json!(attempt);
                    diagnostic["consumed_attempts"] = json!(recovery.consumed_attempts());
                    let association_invalid = diagnostic["reason_category"]
                        == "continuation_unavailable"
                        || diagnostic["reason_category"] == "previous_response_unavailable";
                    let policy_rejected = diagnostic["reason_category"] == "policy_rejected";
                    if association_invalid {
                        if let Some(id) = retry_response_id.as_deref() {
                            self.websocket_invalid_associations.insert(id.to_owned());
                        }
                    }
                    if failure_diagnostics.len() < 16 {
                        failure_diagnostics.push(diagnostic);
                    }
                    error.failure_diagnostics = failure_diagnostics.clone();
                    let signal =
                        if error.semantic_terminal {
                            RecoverySignal::SemanticTerminal
                        } else if error.failure_diagnostics.last().is_some_and(|value| {
                            value["reason_category"] == "continuation_owner_unavailable"
                        }) {
                            RecoverySignal::ContinuationOwnerUnavailable
                        } else if error.failure_diagnostics.last().is_some_and(|value| {
                            value["reason_category"] == "continuation_unavailable"
                        }) {
                            RecoverySignal::ContinuationUnavailable
                        } else if policy_rejected {
                            RecoverySignal::PolicyRejected
                        } else if policy == RecoveryPolicyKind::NativeOpaque
                            && error.failure_diagnostics.last().is_some_and(|value| {
                                matches!(
                                    value["reason_category"].as_str(),
                                    Some("protocol_error" | "authorization_rejected")
                                ) || matches!(
                                    value["websocket_error_kind"].as_str(),
                                    Some(
                                        "protocol"
                                            | "utf8"
                                            | "http_format"
                                            | "attack_attempt"
                                            | "capacity"
                                    )
                                )
                            })
                        {
                            RecoverySignal::ProtocolError
                        } else if websocket_previous_response_unavailable(&error.source) {
                            RecoverySignal::PreviousResponseUnavailable
                        } else if websocket_proxy_failure_requires_fresh_turn_state(&error.source) {
                            RecoverySignal::ProxyFailed
                        } else if error.reconnect_allowed
                            || error.failure_diagnostics.last().is_some_and(|value| {
                                value["reason_category"] == "transport_disconnected"
                            })
                        {
                            RecoverySignal::TransportDisconnected
                        } else if error.fallback_allowed {
                            RecoverySignal::TransportRejected
                        } else {
                            RecoverySignal::ProtocolError
                        };
                    let cursor = self.recovery_cursor_state(
                        retry_response_id.as_deref(),
                        recovery_directive,
                        signal,
                        error.socket_incarnation,
                    );
                    let full_context_body = retry_response_id.as_deref().and_then(|response_id| {
                        self.websocket_scoped_retry_body(
                            config,
                            input,
                            recovery_directive,
                            response_id,
                            &retry_body,
                        )
                    });
                    let materialized_context = native_full_context_retry_body
                        .as_ref()
                        .filter(|context| context.matches(&retry_body));
                    let facts = RecoveryFacts {
                        signal,
                        cursor,
                        full_context_available: full_context_body.is_some()
                            || materialized_context.is_some(),
                    };
                    let transition = if materialized_context.is_some()
                        && !recovery_directive.is_some_and(|directive| {
                            directive.cursor_provenance.is_some_and(|provenance| {
                                matches!(provenance.binding, CursorBinding::ConnectionBound { .. })
                            })
                        }) {
                        recovery.decide_native_full_context_http_transition(facts)
                    } else {
                        recovery.decide_transition(facts)
                    };
                    if let Some(diagnostic) = failure_diagnostics.last_mut() {
                        diagnostic["recovery_decision"] = json!(recovery_diagnostics::decision(
                            transition,
                            error.semantic_committed
                        ));
                    }
                    error.failure_diagnostics = failure_diagnostics.clone();
                    last_transition = Some(transition);
                    error.transition = Some(transition);
                    match transition.disposition {
                        RecoveryDisposition::SameEpochReconnect => {
                            remember_first_failure(&mut first_failure, &error.source);
                            sleep_before_inner_retry(transition.attempt).await;
                            continue;
                        }
                        RecoveryDisposition::OneFullContextRebuild => {
                            retry_body = full_context_body
                                .expect("FSM only rebuilds when full context is available");
                            if policy == RecoveryPolicyKind::NativeOpaque {
                                native_full_context_retry_body = Some(NativeFullContextRetryBody {
                                    body: retry_body.clone(),
                                });
                            }
                            remember_first_failure(&mut first_failure, &error.source);
                            sleep_before_inner_retry(transition.attempt).await;
                            continue;
                        }
                        RecoveryDisposition::PreCommitHttpFallback => {
                            if policy == RecoveryPolicyKind::NativeOpaque {
                                error.native_full_context_retry_body =
                                    native_full_context_retry_body.take();
                                error
                                    .transition
                                    .as_mut()
                                    .expect("transition set")
                                    .disposition = RecoveryDisposition::OneFullContextRebuild;
                            }
                            error.recovery_state = Some(recovery);
                            error.disposition = Some(transition.disposition);
                            error.original_failure = first_failure.take();
                            return Err(error);
                        }
                        RecoveryDisposition::LogicalInvocationRetry
                        | RecoveryDisposition::TerminalInterruption
                        | RecoveryDisposition::SemanticTerminal => {
                            error.original_failure = first_failure.take();
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    fn recovery_cursor_state(
        &self,
        response_id: Option<&str>,
        directive: Option<&ProviderRecoveryDirective>,
        signal: RecoverySignal,
        invocation_socket_incarnation: Option<u64>,
    ) -> CursorState {
        let Some(response_id) = response_id else {
            return CursorState::None;
        };
        if self.websocket_invalid_associations.contains(response_id) {
            return CursorState::ConnectionBound {
                same_epoch: true,
                owner_available: false,
                turn_state_available: false,
            };
        }
        // A directive may add a host binding claim, but the *absence* of one is
        // not an affirmative "unowned" fact: the provider owns the physical
        // connection and the cursor owner records, so it must fall back to its
        // own verified observations instead of terminating on `None`.
        let bound = directive.and_then(|directive| {
            directive
                .cursor_provenance
                .map(|provenance| (directive.transport_epoch, provenance.binding))
        });
        if let Some((
            directive_epoch,
            CursorBinding::ConnectionBound {
                transport_epoch,
                socket_incarnation,
            },
        )) = bound
        {
            let owner_available = self
                .websocket_response_owners
                .get(response_id)
                .is_some_and(|owner| owner.generation == socket_incarnation)
                && self.websocket_next_socket_generation > socket_incarnation;
            return CursorState::ConnectionBound {
                same_epoch: transport_epoch == directive_epoch,
                owner_available,
                turn_state_available: self
                    .websocket_turn_states_by_response_id
                    .contains_key(response_id),
            };
        }
        if let Some(owner) = self.websocket_response_owners.get(response_id) {
            let same_socket =
                self.websocket_sessions
                    .get(&owner.session_key)
                    .is_some_and(|session| {
                        session.socket_generation == owner.generation
                            && session.stream.failure().is_none()
                    });
            let route_available = self
                .websocket_turn_states_by_response_id
                .contains_key(response_id);
            // History identifies the owner. Only a live owning socket or an observed
            // routing token supports bounded continuation after transport loss.
            CursorState::ConnectionBound {
                same_epoch: true,
                owner_available: same_socket || route_available,
                turn_state_available: same_socket || route_available,
            }
        } else if signal == RecoverySignal::TransportDisconnected
            && invocation_socket_incarnation.is_some()
        {
            let route_available = self
                .websocket_turn_states_by_response_id
                .contains_key(response_id);
            CursorState::ConnectionBound {
                same_epoch: true,
                owner_available: route_available,
                turn_state_available: route_available,
            }
        } else {
            CursorState::OpaqueUnowned
        }
    }

    async fn invoke_response_websocket<F>(
        &mut self,
        config: &ProviderConfig,
        input: &ProviderInvocationInput,
        body: Value,
        protocol_context: &RestoredProtocolContext,
        recovery_directive: Option<&ProviderRecoveryDirective>,
        on_event: &mut F,
    ) -> Result<RuntimeInvocationEnvelope, WebsocketInvocationError>
    where
        F: FnMut(&ProviderStreamEvent) -> Result<()>,
    {
        let directive = transport_session_directive(input)
            .map_err(WebsocketInvocationError::fallback_blocked)?;
        if input.native_transport.is_some() && directive.is_none() {
            return Err(WebsocketInvocationError::fallback_blocked(anyhow!(
                "native WebSocket requires host-owned session identity"
            )));
        }
        let session_key = websocket_session_key(config, input, directive.as_ref());
        let close_identity = directive.as_ref().and_then(close::CloseIdentity::directive);
        if let Some(identity) = &close_identity {
            if self
                .close_worker_incarnation
                .is_some_and(|bound| bound != identity.worker_incarnation)
            {
                return Err(WebsocketInvocationError::transport_unavailable(
                    "worker incarnation fence rejected invocation",
                ));
            }
            self.close_worker_incarnation = Some(identity.worker_incarnation);
            self.close_ledger
                .reserve(identity.clone(), self.websocket_clock.now())
                .map_err(WebsocketInvocationError::fallback_blocked)?;
        }
        if self
            .websocket_sessions
            .get(&session_key)
            .is_some_and(|session| {
                session
                    .close_identity
                    .as_ref()
                    .map(|identity| identity.worker_incarnation)
                    != close_identity
                        .as_ref()
                        .map(|identity| identity.worker_incarnation)
            })
        {
            return Err(WebsocketInvocationError::transport_unavailable(
                "worker incarnation fence rejected invocation",
            ));
        }

        if let Some(directive) = &directive {
            if self
                .websocket_logical_sessions
                .get(&directive.logical_session_id)
                .is_some_and(|existing| existing != &session_key)
            {
                return Err(WebsocketInvocationError::transport_unavailable(
                    "logical transport session is already owned by another physical session",
                ));
            }
        }
        if directive.as_ref().is_some_and(|directive| {
            self.websocket_sessions
                .get(&session_key)
                .is_some_and(|session| session.contract_generation != Some(directive.generation))
        }) {
            if let Some(session) = self.websocket_sessions.remove(&session_key) {
                self.release_session(session, self.websocket_lifecycle_policy.close_ack_timeout)
                    .await;
            }
        }
        let now = self.websocket_clock.now();
        if let Some(state) = self
            .websocket_sessions
            .get(&session_key)
            .filter(|session| session.stream.failure().is_none())
            .map(|session| {
                self.websocket_lifecycle_policy.state_at(
                    session.socket_generation,
                    session.created_at,
                    now,
                )
            })
        {
            if state != WebsocketConnectionState::Ready {
                if let Some(mut session) = self.websocket_sessions.remove(&session_key) {
                    session.state = state;
                    self.release_session(
                        session,
                        self.websocket_lifecycle_policy.close_ack_timeout,
                    )
                    .await;
                    self.websocket_logical_sessions
                        .retain(|_, key| key != &session_key);
                }
            }
        }

        let reused = self.websocket_sessions.contains_key(&session_key);

        if let Some(response_id) = responses_body_previous_response_id(&body).map(ToOwned::to_owned)
        {
            if self.websocket_invalid_associations.contains(&response_id) {
                return Err(WebsocketInvocationError::fallback_blocked(
                    recovery_diagnostics::transport_error(
                        "owner_rejected",
                        "continuation_unavailable",
                        None,
                    ),
                ));
            }
            let bound_incarnation = recovery_directive.and_then(|directive| {
                directive.cursor_provenance.and_then(|provenance| {
                    if let CursorBinding::ConnectionBound {
                        socket_incarnation, ..
                    } = provenance.binding
                    {
                        Some(socket_incarnation)
                    } else {
                        None
                    }
                })
            });
            if let Some(owner) = self.websocket_response_owners.get(&response_id) {
                let active_generation = self
                    .websocket_sessions
                    .get(&session_key)
                    .map(|session| session.socket_generation);
                if owner.session_key == session_key
                    && active_generation.is_none()
                    && !self
                        .websocket_turn_states_by_response_id
                        .contains_key(&response_id)
                {
                    if self
                        .websocket_scoped_retry_body(
                            config,
                            input,
                            recovery_directive,
                            &response_id,
                            &body,
                        )
                        .is_some()
                    {
                        return Err(WebsocketInvocationError::fallback_blocked(
                            recovery_diagnostics::transport_error(
                                "owner_unavailable",
                                "previous_response_unavailable",
                                None,
                            ),
                        ));
                    }
                    // A historical owner alone does not authorize replacing its socket.
                    // Reject before connect/response.create when no routing evidence survives.
                    return Err(WebsocketInvocationError::fallback_blocked(
                        recovery_diagnostics::transport_error(
                            "owner_rejected",
                            if input.native_transport.is_some() && bound_incarnation.is_none() {
                                "continuation_unavailable"
                            } else {
                                "transport_disconnected"
                            },
                            None,
                        ),
                    ));
                }
                if bound_incarnation.is_some_and(|bound| owner.generation != bound) {
                    return Err(WebsocketInvocationError::transport_unavailable(
                        "connection-bound cursor owner is unavailable",
                    ));
                }
                if owner.session_key != session_key
                    || active_generation.is_some_and(|generation| generation != owner.generation)
                {
                    if bound_incarnation.is_none()
                        && self
                            .websocket_scoped_retry_body(
                                config,
                                input,
                                recovery_directive,
                                &response_id,
                                &body,
                            )
                            .is_some()
                    {
                        // Admission consumes this attempt; only the FSM may authorize replay.
                        return Err(WebsocketInvocationError::fallback_blocked(
                            recovery_diagnostics::transport_error(
                                "owner_unavailable",
                                "previous_response_unavailable",
                                None,
                            ),
                        ));
                    }
                    return Err(WebsocketInvocationError::fallback_blocked(
                        recovery_diagnostics::transport_error(
                            "owner_rejected",
                            "continuation_unavailable",
                            None,
                        ),
                    ));
                }
            } else if input.native_transport.is_some() || bound_incarnation.is_some() {
                // A fresh worker may have lost all local ownership/history. Return this
                // distinct fact to the host, which must authenticate and reconstruct
                // durable native material before a new invocation. An explicit physical
                // binding remains a refusal when its owner cannot be verified.
                let local_owner_absent =
                    input.native_transport.is_some() && bound_incarnation.is_none();
                return Err(WebsocketInvocationError::fallback_blocked(
                    recovery_diagnostics::transport_error(
                        if local_owner_absent {
                            "owner_unavailable"
                        } else {
                            "owner_rejected"
                        },
                        if local_owner_absent {
                            "continuation_owner_unavailable"
                        } else {
                            "continuation_unavailable"
                        },
                        None,
                    ),
                ));
            }
        }
        let mut connect_duration = None;
        if !self.websocket_sessions.contains_key(&session_key) {
            let turn_state = responses_body_previous_response_id(&body)
                .filter(|response_id| {
                    self.websocket_response_owners
                        .get(*response_id)
                        .is_some_and(|owner| owner.session_key == session_key)
                })
                .and_then(|response_id| self.websocket_turn_states_by_response_id.get(response_id))
                .map(String::as_str);
            let socket_generation = self.websocket_next_socket_generation;
            self.websocket_next_socket_generation =
                self.websocket_next_socket_generation.saturating_add(1);
            let connect_started = Instant::now();
            let mut session = connect_responses_websocket(
                config,
                turn_state,
                protocol_context,
                socket_generation,
                directive.as_ref().map(|directive| directive.generation),
                self.websocket_clock.now(),
                recovery_directive
                    .and_then(|directive| directive.constraints().absolute_deadline_unix_ms),
            )
            .await
            .map_err(WebsocketInvocationError::connect_unavailable)?;
            // Establishment accepted its raw stream before the monotonic setup
            // deadline. Recheck the request clock before registering ownership.
            if recovery::deadline_expired(
                recovery_directive
                    .and_then(|directive| directive.constraints().absolute_deadline_unix_ms),
            ) {
                return Err(WebsocketInvocationError::fallback_blocked(
                    recovery_diagnostics::transport_error(
                        "attempt_admission",
                        "deadline_exceeded",
                        None,
                    ),
                ));
            }
            connect_duration = Some(connect_started.elapsed());
            session.close_identity = close_identity.clone();
            if let Some(identity) = &close_identity {
                self.close_ledger.activated(identity);
            }
            self.websocket_sessions.insert(session_key.clone(), session);
            if let Some(directive) = &directive {
                self.websocket_logical_sessions
                    .insert(directive.logical_session_id.clone(), session_key.clone());
            }
        }

        let session = self
            .websocket_sessions
            .get_mut(&session_key)
            .expect("websocket session should be initialized");
        let mut request_body = build_websocket_response_create_body(body.clone());
        let upstream_started = Instant::now();
        let result = if recovery::deadline_expired(
            recovery_directive
                .and_then(|directive| directive.constraints().absolute_deadline_unix_ms),
        ) {
            Err(WebsocketInvocationError::fallback_blocked(
                recovery_diagnostics::transport_error(
                    "attempt_admission",
                    "deadline_exceeded",
                    None,
                ),
            ))
        } else {
            read_websocket_response(session, &mut request_body, input, on_event).await
        };
        let upstream_duration = upstream_started.elapsed();
        session.last_activity = self.websocket_clock.now();

        match result {
            Ok(response) => {
                let mut output = response.envelope;
                let turn_state = self
                    .websocket_sessions
                    .get(&session_key)
                    .and_then(|session| session.turn_state.clone());
                let socket_generation = self
                    .websocket_sessions
                    .get(&session_key)
                    .map(|session| session.socket_generation)
                    .expect("completed websocket session should exist");
                if let Some(directive) = &directive {
                    let receipt = ready_receipt(
                        self.websocket_sessions
                            .get(&session_key)
                            .expect("completed websocket session should exist"),
                        directive.generation,
                        self.websocket_clock.now(),
                        reused,
                        self.websocket_lifecycle_policy,
                    );
                    attach_receipt(&mut output.result.provider_metadata, receipt)
                        .map_err(WebsocketInvocationError::fallback_blocked)?;
                }
                attach_invocation_timing_receipt(
                    &mut output.result.provider_metadata,
                    connect_duration,
                    upstream_duration,
                )
                .map_err(WebsocketInvocationError::fallback_blocked)?;
                if let Some(response_id) = output
                    .result
                    .response_id
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                {
                    self.websocket_response_ids_seen
                        .insert(response_id.to_string());
                    self.websocket_response_owners.insert(
                        response_id.to_string(),
                        WebsocketResponseOwner {
                            session_key: session_key.clone(),
                            generation: socket_generation,
                        },
                    );
                    if let Some(turn_state) = turn_state.as_deref() {
                        self.websocket_turn_states_by_response_id
                            .insert(response_id.to_string(), turn_state.to_string());
                    }
                    if input.native_transport.is_some() {
                        self.record_native_websocket_response_chain(
                            response_id,
                            &body,
                            response.completed_output.as_deref(),
                            &websocket_history_scope(config, input),
                        );
                    } else {
                        self.record_websocket_response_chain(response_id, &body, &output.result);
                        self.websocket_chain_scopes_by_response_id.insert(
                            response_id.to_owned(),
                            websocket_history_scope(config, input),
                        );
                    }
                    self.websocket_response_order
                        .push_back(response_id.to_string());
                    while self.websocket_response_order.len() > 1024 {
                        if let Some(expired) = self.websocket_response_order.pop_front() {
                            self.websocket_response_ids_seen.remove(&expired);
                            self.websocket_response_owners.remove(&expired);
                            self.websocket_invalid_associations.remove(&expired);
                            self.websocket_turn_states_by_response_id.remove(&expired);
                            self.evict_websocket_response_history(&expired);
                        }
                    }
                }
                Ok(output)
            }
            Err(mut error) => {
                if error
                    .source
                    .downcast_ref::<websocket_io::Failure>()
                    .is_some()
                    || error
                        .source
                        .downcast_ref::<ProviderRuntimeError>()
                        .is_some_and(|typed| {
                            typed.provider_details.as_ref().is_some_and(|details| {
                                details.get("1flowbase_transport_failure").is_some()
                            })
                        })
                {
                    let mut safe = recovery_diagnostics::safe_error(&error.source);
                    let details = safe
                        .provider_details
                        .as_mut()
                        .expect("safe error has details");
                    details["1flowbase_transport_failure"]["routing_token_present"] =
                        json!(session.turn_state.is_some());
                    details["1flowbase_transport_failure"]["association_present"] =
                        json!(responses_body_previous_response_id(&body)
                            .is_some_and(|id| self.websocket_response_owners.contains_key(id)));
                    error.source = anyhow::Error::new(safe);
                }
                error.source =
                    attach_failed_timing(error.source, connect_duration, upstream_duration);
                if let Some(mut session) = self.websocket_sessions.remove(&session_key) {
                    error.socket_incarnation = Some(session.socket_generation);
                    error.transport_generation = session.contract_generation;
                    if let (Some(id), Some(turn_state)) = (
                        responses_body_previous_response_id(&body),
                        session.turn_state.as_ref(),
                    ) {
                        self.websocket_turn_states_by_response_id
                            .entry(id.to_owned())
                            .or_insert_with(|| turn_state.clone());
                    }
                    session.state = WebsocketConnectionState::Faulted;
                    self.release_session(
                        session,
                        self.websocket_lifecycle_policy.close_ack_timeout,
                    )
                    .await;
                    self.websocket_logical_sessions
                        .retain(|_, key| key != &session_key);
                }
                Err(error)
            }
        }
    }

    fn responses_body_uses_websocket_response_cursor(&self, body: &Value) -> bool {
        responses_body_previous_response_id(body)
            .is_some_and(|response_id| self.websocket_response_ids_seen.contains(response_id))
    }

    fn websocket_scoped_retry_body(
        &self,
        config: &ProviderConfig,
        input: &ProviderInvocationInput,
        directive: Option<&ProviderRecoveryDirective>,
        response_id: &str,
        body: &Value,
    ) -> Option<Value> {
        if directive
            .and_then(|d| d.cursor_provenance)
            .is_some_and(|p| matches!(p.binding, CursorBinding::ConnectionBound { .. }))
            || self
                .websocket_chain_scopes_by_response_id
                .get(response_id)?
                != &websocket_history_scope(config, input)
            || (input.native_transport.is_some() && !body.get("input")?.is_array())
        {
            return None;
        }
        self.websocket_full_context_retry_body(response_id, body)
    }

    fn record_native_websocket_response_chain(
        &mut self,
        response_id: &str,
        body: &Value,
        completed_output: Option<&[Value]>,
        scope: &str,
    ) {
        // Missing output is not an empty completed output. Never synthesize native items
        // from mapped text/tool calls, nor record a partial/incomplete response.
        let Some(output) = completed_output else {
            return;
        };
        // Normalize string input only in completed replay history; the native wire
        // body stays untouched and completed output items remain opaque.
        let mut items = match body.get("input") {
            Some(Value::Array(input)) => input.clone(),
            Some(Value::String(text)) => vec![json!({
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": text}],
            })],
            _ => return,
        };
        let previous = if let Some(previous_id) = responses_body_previous_response_id(body) {
            if self
                .websocket_chain_scopes_by_response_id
                .get(previous_id)
                .map(String::as_str)
                != Some(scope)
            {
                return;
            }
            let Some(chain) = self.websocket_chain_inputs_by_response_id.get(previous_id) else {
                return;
            };
            Some(Arc::clone(chain))
        } else {
            None
        };
        items.extend_from_slice(output);
        // The JSON array length is additive across immutable nodes, including
        // the comma between nonempty turns. No full history is serialized here.
        let Ok(encoded_items) = serde_json::to_vec(&items) else {
            return;
        };
        let chain = Arc::new(ResponseHistory::new(
            previous,
            items,
            encoded_items.len() - 2,
        ));
        let size = chain.encoded_bytes;
        if size > NATIVE_HISTORY_MAX_ENTRY_BYTES {
            return;
        }
        self.evict_websocket_response_history(response_id);
        while self.websocket_native_history_bytes + size > NATIVE_HISTORY_MAX_TOTAL_BYTES {
            let Some(oldest) = self.websocket_native_history_order.front().cloned() else {
                return;
            };
            self.evict_websocket_response_history(&oldest);
        }
        self.websocket_native_history_bytes += size;
        self.websocket_native_history_sizes
            .insert(response_id.to_owned(), size);
        self.websocket_native_history_order
            .push_back(response_id.to_owned());
        self.websocket_chain_inputs_by_response_id
            .insert(response_id.to_owned(), chain);
        self.websocket_chain_scopes_by_response_id
            .insert(response_id.to_owned(), scope.to_owned());
    }

    fn evict_websocket_response_history(&mut self, response_id: &str) {
        self.websocket_chain_inputs_by_response_id
            .remove(response_id);
        self.websocket_chain_scopes_by_response_id
            .remove(response_id);
        if let Some(size) = self.websocket_native_history_sizes.remove(response_id) {
            self.websocket_native_history_bytes -= size;
            self.websocket_native_history_order
                .retain(|id| id != response_id);
        }
    }

    fn websocket_full_context_retry_body(
        &self,
        previous_response_id: &str,
        body: &Value,
    ) -> Option<Value> {
        let previous_chain_inputs = self
            .websocket_chain_inputs_by_response_id
            .get(previous_response_id)?;
        let mut retry_body = body.clone();
        let object = retry_body.as_object_mut()?;
        object.remove("previous_response_id");
        let mut full_input = Vec::with_capacity(previous_chain_inputs.item_count);
        previous_chain_inputs.append_to(&mut full_input);
        full_input.extend(responses_body_input_items(body));
        object.insert("input".to_string(), Value::Array(full_input));
        Some(retry_body)
    }

    fn record_websocket_response_chain(
        &mut self,
        response_id: &str,
        request_body: &Value,
        result: &ProviderInvocationResult,
    ) {
        let previous_response_id = responses_body_previous_response_id(request_body);
        let previous = match previous_response_id {
            Some(previous_response_id) => {
                let Some(previous_inputs) = self
                    .websocket_chain_inputs_by_response_id
                    .get(previous_response_id)
                else {
                    return;
                };
                Some(Arc::clone(previous_inputs))
            }
            None => None,
        };
        let mut items = responses_body_input_items(request_body);
        items.extend(response_output_input_items(result));
        let Ok(encoded_items) = serde_json::to_vec(&items) else {
            return;
        };
        self.websocket_chain_inputs_by_response_id.insert(
            response_id.to_string(),
            Arc::new(ResponseHistory::new(
                previous,
                items,
                encoded_items.len() - 2,
            )),
        );
    }
}

fn attach_managed_recovery_receipt(
    output: &mut RuntimeInvocationEnvelope,
    directive: Option<&ProviderRecoveryDirective>,
    transition: Option<RecoveryTransition>,
    transport: RecoveryTransport,
    socket_incarnation: Option<u64>,
) -> Result<()> {
    let (Some(directive), Some(transition)) = (directive, transition) else {
        return Ok(());
    };
    attach_recovery_receipt(
        &mut output.result.provider_metadata,
        ProviderRecoveryReceipt {
            attempt: transition.attempt,
            transport,
            transport_epoch: directive.transport_epoch,
            socket_incarnation,
            commit_level: transition.commit_level,
            disposition: transition.disposition,
            reason: transition.reason,
        },
    )
    .map_err(anyhow::Error::msg)
}

fn remember_first_failure(slot: &mut Option<ProviderRuntimeError>, source: &anyhow::Error) {
    if slot.is_some() {
        return;
    }
    *slot = Some(recovery_diagnostics::safe_error(source));
}

async fn sleep_before_inner_retry(attempt: u16) {
    let delay_ms = recovery::inner_retry_delay_ms(attempt, recovery::inner_retry_random_sample());
    if delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }
}

fn recovery_error_source(
    error: WebsocketInvocationError,
    directive: Option<&ProviderRecoveryDirective>,
) -> anyhow::Error {
    let WebsocketInvocationError {
        source,
        transition,
        socket_incarnation,
        original_failure,
        failure_diagnostics,
        recovery_transport,
        ..
    } = error;
    // Terminal outcomes and logical retries make no physical reconnect claim.
    // Preserve their facts even when connection establishment failed before
    // any socket incarnation existed.
    let receipt = match (directive, transition) {
        (Some(directive), Some(transition))
            if socket_incarnation.is_some()
                || transition.disposition.is_terminal()
                || transition.disposition == RecoveryDisposition::LogicalInvocationRetry
                || (recovery_transport == RecoveryTransport::ProviderHttp
                    && transition.disposition == RecoveryDisposition::OneFullContextRebuild) =>
        {
            Some(ProviderRecoveryReceipt {
                attempt: transition.attempt,
                transport: recovery_transport,
                transport_epoch: directive.transport_epoch,
                socket_incarnation,
                commit_level: transition.commit_level,
                disposition: transition.disposition,
                reason: transition.reason,
            })
        }
        _ => None,
    };
    if receipt.is_none() && original_failure.is_none() && failure_diagnostics.is_empty() {
        return source;
    }
    let mut runtime_error = match source.downcast_ref::<ProviderRuntimeError>().cloned() {
        Some(runtime_error) => runtime_error,
        // A recovery receipt or diagnostic requires a serializable safe error.
        // Unrelated errors retain their concrete identity.
        None if receipt.is_some() || !failure_diagnostics.is_empty() => {
            recovery_diagnostics::safe_error(&source)
        }
        None => return source,
    };
    let details = runtime_error
        .provider_details
        .get_or_insert_with(|| json!({}));
    if let Some(object) = details.as_object_mut() {
        if let Some(receipt) = receipt {
            object.insert(
                recovery::RECOVERY_RECEIPT_METADATA_KEY.to_string(),
                serde_json::to_value(receipt)
                    .expect("ProviderRecoveryReceipt must always serialize"),
            );
        }
        if !failure_diagnostics.is_empty() {
            object.insert(
                recovery_diagnostics::KEY.into(),
                recovery_diagnostics::summary(&failure_diagnostics),
            );
        }
        if let Some(original_failure) = original_failure {
            object.insert(
                recovery::RECOVERY_ORIGINAL_ERROR_METADATA_KEY.to_string(),
                serde_json::to_value(original_failure)
                    .expect("ProviderRuntimeError must always serialize"),
            );
        }
    }
    anyhow::Error::new(runtime_error)
}

// HTTP retries belong to the host's logical invocation budget. Before semantic
// output, typed transport failures and explicitly nonterminal server errors may
// return control to that owner; authentication, parsing and semantic errors stop.
fn http_failure_transition(
    machine: &mut RecoveryFsm,
    source: &anyhow::Error,
    semantic_committed: bool,
) -> RecoveryTransition {
    if semantic_committed {
        machine.observe_semantic_event();
    }
    let retryable_failure = source
        .downcast_ref::<ProviderRuntimeError>()
        .is_some_and(|error| match error.kind {
            ProviderRuntimeErrorKind::ProviderTransportUnavailable => true,
            ProviderRuntimeErrorKind::ProviderUpstreamError => {
                error.provider_details.as_ref().is_some_and(|details| {
                    details["semantic_terminal"].as_bool() == Some(false)
                        && details["status_code"]
                            .as_u64()
                            .is_some_and(|status| (500..600).contains(&status))
                })
            }
            _ => false,
        });
    machine.decide_transition(RecoveryFacts {
        signal: if source
            .downcast_ref::<ProviderRuntimeError>()
            .is_some_and(|error| {
                error
                    .provider_details
                    .as_ref()
                    .is_some_and(|details| details["semantic_terminal"] == true)
            }) {
            RecoverySignal::SemanticTerminal
        } else if retryable_failure {
            RecoverySignal::ProxyFailed
        } else {
            RecoverySignal::PolicyRejected
        },
        cursor: CursorState::None,
        full_context_available: false,
    })
}

fn begin_http_fallback(error: &mut WebsocketInvocationError) -> bool {
    let Some(machine) = error.recovery_state.as_mut() else {
        return false;
    };
    match machine.begin_attempt() {
        Ok(attempt) => {
            if let Some(transition) = &mut error.transition {
                transition.attempt = attempt;
            }
            error.recovery_transport = RecoveryTransport::ProviderHttp;
            error.socket_incarnation = None;
            true
        }
        Err(transition) => {
            error.transition = Some(transition);
            false
        }
    }
}

fn recovery_fallback_error_source(
    mut error: WebsocketInvocationError,
    directive: Option<&ProviderRecoveryDirective>,
    fallback_error: anyhow::Error,
    semantic_committed: bool,
) -> anyhow::Error {
    if error.original_failure.is_none() {
        error.original_failure = Some(recovery_diagnostics::safe_error(&error.source));
    }
    if error.failure_diagnostics.is_empty() {
        error
            .failure_diagnostics
            .push(recovery_diagnostics::failure(
                &error.source,
                error.socket_incarnation,
                None,
            ));
    }
    error.recovery_transport = RecoveryTransport::ProviderHttp;
    error.socket_incarnation = None;
    let mut diagnostic = recovery_diagnostics::failure(&fallback_error, None, None);
    if let Some(transition) = &mut error.transition {
        diagnostic["attempt"] = json!(transition.attempt);
        diagnostic["consumed_attempts"] = json!(transition.attempt + 1);
        let attempt = transition.attempt;
        let mut standalone;
        let machine = match error.recovery_state.as_mut() {
            Some(machine) => machine,
            None => {
                standalone = RecoveryFsm::new(
                    directive
                        .map(ProviderRecoveryDirective::constraints)
                        .unwrap_or_else(|| {
                            RecoveryConstraints::standalone(RecoveryPolicyKind::SemanticMapped)
                        }),
                );
                &mut standalone
            }
        };
        *transition = http_failure_transition(machine, &fallback_error, semantic_committed);
        transition.attempt = attempt;
    }
    if error.failure_diagnostics.len() < 16 {
        error.failure_diagnostics.push(diagnostic);
    }
    error.source = fallback_error;
    recovery_error_source(error, directive)
}

fn websocket_session_incarnation(
    sessions: &HashMap<String, ResponsesWebsocketSession>,
    config: &ProviderConfig,
    input: &ProviderInvocationInput,
) -> Option<u64> {
    let transport_directive = transport_session_directive(input).ok().flatten();
    let session_key = websocket_session_key(config, input, transport_directive.as_ref());
    sessions
        .get(&session_key)
        .map(|session| session.socket_generation)
}

async fn invoke_openai_http_sse<F>(
    config: &ProviderConfig,
    protocol: OpenAiWireProtocol,
    pathname: &str,
    body: Value,
    request_model: String,
    on_event: &mut F,
    native_passthrough: bool,
    protocol_context: &RestoredProtocolContext,
) -> Result<RuntimeInvocationEnvelope>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let upstream_started = Instant::now();
    let response = build_http_client(config)?
        .request(
            Method::POST,
            build_inference_url(config, pathname, protocol_context)?,
        )
        .headers(build_stream_headers(config, protocol_context)?)
        .json(&body)
        .send_observed()
        .await
        .map_err(|_| {
            recovery_diagnostics::transport_error("http_send", "transport_disconnected", None)
        })?;
    let result = match protocol {
        OpenAiWireProtocol::Chat => {
            read_chat_streaming_response(response, request_model, on_event).await
        }
        OpenAiWireProtocol::Responses => {
            read_streaming_response(response, request_model, on_event, native_passthrough).await
        }
    };
    let mut output =
        result.map_err(|error| attach_failed_timing(error, None, upstream_started.elapsed()))?;
    attach_invocation_timing_receipt(
        &mut output.result.provider_metadata,
        None,
        upstream_started.elapsed(),
    )?;
    Ok(output)
}

#[cfg(test)]
fn build_responses_body(input: &ProviderInvocationInput) -> Result<Value> {
    Ok(build_openai_generate_request(input)?.body)
}

fn build_openai_generate_request(input: &ProviderInvocationInput) -> Result<PreparedOpenAiRequest> {
    input.ensure_generate_operation()?;
    let protocol = openai_wire_protocol(input)?;
    let model_intent = openai_model_intent(input)?;
    let mut typed_body = match (protocol, input.native_transport.as_ref()) {
        (OpenAiWireProtocol::Chat, Some(_)) => {
            bail!("native Responses transport cannot render an OpenAI Chat request")
        }
        (OpenAiWireProtocol::Chat, None) => build_chat_request_body(input, &model_intent)?,
        (OpenAiWireProtocol::Responses, Some(transport)) => {
            build_native_responses_request_body(input, transport)?
        }
        (OpenAiWireProtocol::Responses, None) => {
            build_responses_typed_request_body(input, &model_intent)?
        }
    };
    // Keep a client-tool round native across chained Responses gateways.
    // The first request and its image result must agree on the decoding
    // policy; changing it only on receipt can invalidate the predecessor.
    if protocol == OpenAiWireProtocol::Responses
        && typed_body.get("truncation").is_none()
        && needs_native_tool_content(&typed_body)
    {
        typed_body["truncation"] = json!("disabled");
    }
    typed_body
        .as_object_mut()
        .expect("typed OpenAI request body must be an object")
        .insert("stream".to_string(), Value::Bool(true));
    let pathname = match protocol {
        OpenAiWireProtocol::Chat => "/chat/completions",
        OpenAiWireProtocol::Responses => "/responses",
    };
    prepare_openai_request(input, protocol, pathname, typed_body)
}

fn needs_native_tool_content(body: &Value) -> bool {
    let client_tools = body["tools"].as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            matches!(
                tool["type"].as_str(),
                Some("function" | "custom" | "namespace")
            )
        })
    });
    client_tools
        || body["input"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                matches!(
                    item["type"].as_str(),
                    Some("function_call_output" | "custom_tool_call_output")
                ) && item["output"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().any(|part| part["type"] == "input_image"))
            })
        })
}

fn prepare_openai_request(
    input: &ProviderInvocationInput,
    protocol: OpenAiWireProtocol,
    pathname: &'static str,
    typed_body: Value,
) -> Result<PreparedOpenAiRequest> {
    let translation_decisions = openai_wire_lowering_decisions(input)?;
    let (body, protocol_context) = restore_protocol_context(
        protocol,
        typed_body,
        input.client_protocol_envelope.as_ref(),
    )?;
    Ok(PreparedOpenAiRequest {
        protocol,
        pathname,
        body,
        protocol_context,
        model_intent: openai_model_intent(input)?,
        translation_decisions,
    })
}

fn openai_wire_protocol(input: &ProviderInvocationInput) -> Result<OpenAiWireProtocol> {
    if input.native_transport.is_some() {
        return Ok(OpenAiWireProtocol::Responses);
    }
    if let Some(envelope) = input.client_protocol_envelope.as_ref() {
        match envelope.source_protocol.as_str() {
            "openai_chat" => return Ok(OpenAiWireProtocol::Chat),
            "openai_responses" => return Ok(OpenAiWireProtocol::Responses),
            _ => {}
        }
    }
    match input.protocol.as_str() {
        "openai_chat" => Ok(OpenAiWireProtocol::Chat),
        "openai_responses" => Ok(OpenAiWireProtocol::Responses),
        protocol => bail!("unsupported OpenAI provider protocol: {protocol}"),
    }
}

fn build_chat_request_body(
    input: &ProviderInvocationInput,
    model_intent: &OpenAiModelIntent,
) -> Result<Value> {
    if input.model.trim().is_empty() {
        bail!("model is required");
    }
    ensure_openai_semantic_capabilities(input)?;
    let mut body = Map::new();
    body.insert(
        "model".to_string(),
        Value::String(input.model.trim().to_string()),
    );
    body.insert(
        "messages".to_string(),
        Value::Array(build_chat_messages(input)),
    );
    if !input.tools.is_empty() {
        body.insert("tools".to_string(), Value::Array(input.tools.clone()));
    }
    if let Some(response_format) = input
        .response_format
        .clone()
        .and_then(normalize_response_text_format)
        .or_else(|| {
            parameter_value(input, "response_format").and_then(normalize_response_text_format)
        })
    {
        body.insert("response_format".to_string(), response_format);
    }
    if let Some(max_output_tokens) = parameter_value(input, "max_output_tokens") {
        body.insert("max_completion_tokens".to_string(), max_output_tokens);
    }
    if let Some(reasoning_effort) = openai_reasoning_effort(input, model_intent)? {
        body.insert(
            "reasoning_effort".to_string(),
            Value::String(reasoning_effort),
        );
    }
    if let Some(value) = input.model_parameters.get("tool_choice") {
        body.insert("tool_choice".to_string(), chat_choice::tool_choice(value)?);
    }
    for key in PASSTHROUGH_CHAT_PARAMETERS {
        if let Some(value) = parameter_value(input, key) {
            body.insert((*key).to_string(), value);
        }
    }
    Ok(Value::Object(body))
}

fn chat_tool_calls(tool_calls: &Value) -> Value {
    let Some(calls) = tool_calls.as_array() else {
        return tool_calls.clone();
    };
    calls.iter().map(chat_tool_call).collect()
}

fn chat_tool_call(call: &Value) -> Value {
    // Already nested and non-function wire calls must pass through unchanged.
    let kind = call.get("type").and_then(Value::as_str);
    if call.get("function").is_some() || !matches!(kind, None | Some("function")) {
        return call.clone();
    }
    let (Some(id), Some(name)) = (call["id"].as_str(), call["name"].as_str()) else {
        return call.clone();
    };
    let arguments = call
        .get("arguments")
        .map(response_tool_arguments)
        .unwrap_or_else(|| "{}".to_string());
    json!({
        "id": id,
        "type": "function",
        "function": {"name": name, "arguments": arguments}
    })
}

fn build_chat_messages(input: &ProviderInvocationInput) -> Vec<Value> {
    let mut messages = Vec::new();
    if let Some(system) = input.system_text() {
        messages.push(json!({"role": "developer", "content": system}));
    }
    for message in &input.messages {
        let mut mapped = Map::new();
        mapped.insert(
            "role".to_string(),
            Value::String(chat_role(message.role).to_string()),
        );
        mapped.insert("content".to_string(), chat_message_content(message));
        if let Some(name) = message.name.as_ref() {
            mapped.insert("name".to_string(), Value::String(name.clone()));
        }
        if let Some(tool_call_id) = message.tool_call_id.as_ref() {
            mapped.insert(
                "tool_call_id".to_string(),
                Value::String(tool_call_id.clone()),
            );
        }
        if let Some(tool_calls) = message.tool_calls.as_ref() {
            mapped.insert("tool_calls".to_string(), chat_tool_calls(tool_calls));
        }
        messages.push(Value::Object(mapped));
    }
    messages
}

fn chat_role(role: ProviderMessageRole) -> &'static str {
    match role {
        ProviderMessageRole::System => "system",
        ProviderMessageRole::User => "user",
        ProviderMessageRole::Assistant => "assistant",
        ProviderMessageRole::Tool => "tool",
    }
}

fn chat_message_content(message: &ProviderMessage) -> Value {
    let Some(content_blocks) = message.content_blocks.as_ref() else {
        return Value::String(message.content.clone());
    };
    let items = responses_content_items_from_value(content_blocks);
    if content_blocks_contain_reasoning(content_blocks) {
        return Value::Array(items.into_iter().filter_map(chat_content_item).collect());
    }
    if !responses_content_items_contain_media(&items) {
        return Value::String(message.content.clone());
    }
    Value::Array(items.into_iter().filter_map(chat_content_item).collect())
}

fn build_native_responses_request_body(
    input: &ProviderInvocationInput,
    transport: &ProviderNativeTransport,
) -> Result<Value> {
    if transport.protocol != "openai_responses" {
        bail!("native transport protocol must be openai_responses");
    }
    if !input
        .required_capabilities
        .contains(&ProviderInvocationCapability::ResponsesNativePassthrough)
    {
        bail!("native Responses transport requires responses.native_passthrough");
    }
    if !input
        .required_capabilities
        .contains(&ProviderInvocationCapability::ResponsesNativeOutputV1)
    {
        bail!("native Responses transport requires responses.native_output.v1 from the host");
    }
    if input.model.trim().is_empty() {
        bail!("model is required");
    }
    let mut body = transport
        .wire_body
        .as_object()
        .cloned()
        .ok_or_else(|| anyhow!("native Responses transport body must be an object"))?;
    body.insert(
        "model".to_string(),
        Value::String(input.model.trim().to_string()),
    );
    apply_responses_store_policy(input, &mut body, true)?;
    Ok(Value::Object(body))
}

fn build_compact_body(
    input: &ProviderInvocationInput,
    profile: ProviderCompactProfile,
) -> Result<Value> {
    if input.compact_profile()? != profile {
        bail!("Compact input profile does not match the requested Compact renderer");
    }
    let mut body = build_responses_request_body(input)?;
    if profile == ProviderCompactProfile::ResponsesCompactionV2 {
        let input_items = body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| anyhow!("Compact request input must be an array"))?;
        input_items.push(json!({ "type": "compaction_trigger" }));
    }
    Ok(body)
}

fn build_responses_request_body(input: &ProviderInvocationInput) -> Result<Value> {
    build_responses_typed_request_body(input, &openai_model_intent(input)?)
}

fn build_responses_typed_request_body(
    input: &ProviderInvocationInput,
    model_intent: &OpenAiModelIntent,
) -> Result<Value> {
    if input.model.trim().is_empty() {
        bail!("model is required");
    }
    ensure_openai_semantic_capabilities(input)?;
    let mut body = Map::new();
    body.insert(
        "model".to_string(),
        Value::String(input.model.trim().to_string()),
    );
    body.insert(
        "input".to_string(),
        Value::Array(build_responses_input(input)),
    );
    if let Some(previous_response_id) = input
        .previous_response_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        body.insert(
            "previous_response_id".to_string(),
            Value::String(previous_response_id.to_string()),
        );
    }
    if let Some(system) = input.system_text() {
        body.insert("instructions".to_string(), Value::String(system));
    }
    if !input.tools.is_empty() {
        body.insert(
            "tools".to_string(),
            Value::Array(build_response_tools(&input.tools)),
        );
    }
    if let Some(response_format) = input
        .response_format
        .clone()
        .and_then(normalize_response_text_format)
        .or_else(|| {
            parameter_value(input, "response_format").and_then(normalize_response_text_format)
        })
    {
        body.insert("text".to_string(), json!({ "format": response_format }));
    }
    if let Some(reasoning_effort) = openai_reasoning_effort(input, model_intent)? {
        body.insert(
            "reasoning".to_string(),
            json!({ "effort": reasoning_effort }),
        );
    }
    for key in PASSTHROUGH_RESPONSE_PARAMETERS {
        if let Some(value) = parameter_value(input, key) {
            let value = if *key == "tool_choice" {
                responses_tool_choice(value)
            } else {
                value
            };
            body.insert((*key).to_string(), value);
        }
    }
    apply_responses_store_policy(input, &mut body, false)?;
    Ok(Value::Object(body))
}

fn apply_responses_store_policy(
    input: &ProviderInvocationInput,
    body: &mut Map<String, Value>,
    native_passthrough: bool,
) -> Result<()> {
    match parameter_value(input, "store") {
        None => Ok(()),
        Some(Value::String(policy)) if policy == "inherit" => {
            if !native_passthrough {
                body.remove("store");
            }
            Ok(())
        }
        Some(Value::String(policy)) if policy == "force_enabled" => {
            body.insert("store".to_string(), Value::Bool(true));
            Ok(())
        }
        Some(Value::String(policy)) if policy == "force_disabled" => {
            body.insert("store".to_string(), Value::Bool(false));
            Ok(())
        }
        // Released versions before 0.2.36 persisted this field as a boolean.
        // Keep those nodes editable and preserve their explicit wire behavior.
        Some(Value::Bool(store)) => {
            body.insert("store".to_string(), Value::Bool(store));
            Ok(())
        }
        Some(_) => bail!(
            "OpenAI Responses store policy must be inherit, force_enabled, force_disabled, or a legacy boolean"
        ),
    }
}

fn ensure_openai_semantic_capabilities(input: &ProviderInvocationInput) -> Result<()> {
    if input.required_capabilities.iter().any(|capability| {
        matches!(
            capability,
            ProviderInvocationCapability::SystemPromptBlocks
                | ProviderInvocationCapability::SystemPromptCacheControl
                | ProviderInvocationCapability::EndUserReference
        )
    }) || input.system.iter().any(|block| {
        matches!(
            block,
            NativePromptBlock::Text {
                cache_control: Some(_),
                ..
            }
        )
    }) || input.request_context.end_user_reference.is_some()
    {
        bail!("OpenAI does not support the requested semantic capabilities");
    }
    Ok(())
}

fn compact_result_from_upstream(
    profile: ProviderCompactProfile,
    payload: Value,
) -> Result<ProviderCompactResult> {
    match profile {
        ProviderCompactProfile::ResponsesCompact => {
            let response_items = payload
                .as_array()
                .cloned()
                .ok_or_else(|| anyhow!("Responses Compact must return a response item array"))?;
            if !response_items.iter().all(Value::is_object) {
                bail!("Responses Compact response items must be objects");
            }
            Ok(ProviderCompactResult::ResponseItems {
                operation: ProviderWireOperation::Compact,
                profile,
                response_items,
            })
        }
        ProviderCompactProfile::ResponsesCompactionV2 => {
            let response = payload
                .as_object()
                .ok_or_else(|| anyhow!("Responses Compaction V2 must return a response object"))?;
            if response.get("status").and_then(Value::as_str) != Some("completed") {
                bail!("Responses Compaction V2 requires a completed response");
            }
            let output = response
                .get("output")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    anyhow!("Responses Compaction V2 completed response must contain output")
                })?;
            if output.len() != 1 {
                bail!("Responses Compaction V2 requires exactly one compaction output item");
            }
            let compaction = output[0]
                .as_object()
                .ok_or_else(|| anyhow!("Responses Compaction V2 output item must be an object"))?;
            if compaction.get("type").and_then(Value::as_str) != Some("compaction") {
                bail!("Responses Compaction V2 output item must be a compaction item");
            }
            let encrypted_content = compaction
                .get("encrypted_content")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    anyhow!(
                        "Responses Compaction V2 compaction item must contain encrypted_content"
                    )
                })?
                .to_string();
            let compaction_item = output[0].clone();
            let response_id = match response.get("id") {
                None | Some(Value::Null) => None,
                Some(Value::String(value)) => Some(value.clone()),
                Some(_) => bail!("Responses Compaction V2 response id must be text"),
            };
            Ok(ProviderCompactResult::CompletedOpaqueCompactionItem {
                operation: ProviderWireOperation::Compact,
                profile,
                response_id,
                compaction_item,
                encrypted_content,
            })
        }
    }
}

fn responses_body_previous_response_id(body: &Value) -> Option<&str> {
    body.get("previous_response_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

fn responses_body_input_items(body: &Value) -> Vec<Value> {
    body.get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn response_output_input_items(result: &ProviderInvocationResult) -> Vec<Value> {
    let mut items = Vec::new();
    if let Some(content) = result
        .final_content
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        items.push(json!({
            "role": "assistant",
            "content": content,
        }));
    }
    for call in &result.tool_calls {
        items.push(response_call_item(
            &call.id,
            &call.name,
            call.namespace.as_deref(),
            response_tool_arguments(&call.arguments),
        ));
    }
    items
}

fn build_responses_input(input: &ProviderInvocationInput) -> Vec<Value> {
    let mut items = Vec::new();
    for message in &input.messages {
        if message.role == ProviderMessageRole::Tool {
            if let Some(call_id) = message.tool_call_id.as_deref() {
                items.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": responses_tool_output(message),
                }));
            }
            continue;
        }
        if let Some(content) = responses_message_content(message) {
            items.push(json!({
                "role": responses_role(message.role),
                "content": content,
            }));
        }
        append_response_function_calls(&mut items, message.tool_calls.as_ref());
    }
    items
}

fn responses_message_content(message: &ProviderMessage) -> Option<Value> {
    if let Some(blocks) = message.content_blocks.as_ref() {
        // The scalar projection cannot distinguish embedded newlines from block
        // boundaries. Preserve even empty parts before the media path filters them.
        if let Some(parts) = blocks
            .as_array()
            .or_else(|| blocks.get("parts")?.as_array())
            .filter(|parts| parts.len() > 1)
        {
            let items = parts
                .iter()
                .map(|part| {
                    let text = text_block_value(part)?;
                    Some(json!({"type":"input_text", "text":text}))
                })
                .collect::<Option<Vec<_>>>();
            if let Some(items) = items {
                return Some(Value::Array(items));
            }
        }
        if content_blocks_contain_reasoning(blocks) {
            let items = responses_content_items_from_value(blocks);
            return (!items.is_empty()).then(|| Value::Array(items));
        }
        if let Some(structured) = responses_structured_content(blocks) {
            return Some(structured);
        }
    }
    (!message.content.is_empty()).then(|| Value::String(message.content.clone()))
}

fn responses_tool_output(message: &ProviderMessage) -> Value {
    message
        .content_blocks
        .as_ref()
        .and_then(responses_structured_content)
        .unwrap_or_else(|| Value::String(message.content.clone()))
}

fn responses_structured_content(content_blocks: &Value) -> Option<Value> {
    let items = responses_content_items_from_value(content_blocks);
    if !responses_content_items_contain_media(&items) {
        return None;
    }
    Some(Value::Array(items))
}

fn responses_content_items_from_value(content: &Value) -> Vec<Value> {
    match content {
        Value::Array(parts) => parts.iter().filter_map(responses_content_item).collect(),
        Value::Object(object) => {
            if let Some(parts) = object.get("parts").and_then(Value::as_array) {
                return parts.iter().filter_map(responses_content_item).collect();
            }
            responses_content_item(content).into_iter().collect()
        }
        Value::String(text) => responses_text_content_item(text).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn content_blocks_contain_reasoning(content_blocks: &Value) -> bool {
    let parts = match content_blocks {
        Value::Array(parts) => parts.as_slice(),
        Value::Object(object) => object
            .get("parts")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(content_blocks)),
        _ => return false,
    };
    parts.iter().any(|part| {
        matches!(
            part.get("type").and_then(Value::as_str),
            Some("reasoning" | "reasoning_redacted")
        )
    })
}

fn openai_wire_lowering_decisions(input: &ProviderInvocationInput) -> Result<Vec<&'static str>> {
    if input.native_transport.is_some() {
        return Ok(Vec::new());
    }
    let mut omitted_reasoning = false;
    for (message_index, message) in input.messages.iter().enumerate() {
        let Some(content_blocks) = message.content_blocks.as_ref() else {
            continue;
        };
        if !content_blocks_contain_reasoning(content_blocks) {
            continue;
        }
        if message.role != ProviderMessageRole::Assistant {
            bail!(
                "OpenAI wire cannot lower reasoning in non-assistant message at messages[{message_index}]"
            );
        }
        omitted_reasoning = true;
        let has_visible_content = !responses_content_items_from_value(content_blocks).is_empty();
        let has_tool_calls = message
            .tool_calls
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|calls| !calls.is_empty());
        if message.role == ProviderMessageRole::Assistant && !has_visible_content && !has_tool_calls
        {
            bail!(
                "OpenAI wire cannot lower reasoning-only assistant message at messages[{message_index}]"
            );
        }
    }
    Ok(omitted_reasoning
        .then_some("omitted_reasoning_history")
        .into_iter()
        .collect())
}

fn text_block_value(part: &Value) -> Option<&str> {
    if let Value::String(text) = part {
        return Some(text);
    }
    let kind = part.get("type")?.as_str()?;
    if kind.eq_ignore_ascii_case("text") || kind.eq_ignore_ascii_case("input_text") {
        return part.get("text").or_else(|| part.get("content"))?.as_str();
    }
    None
}

fn responses_content_item(part: &Value) -> Option<Value> {
    if let Some(text) = text_block_value(part) {
        return responses_text_content_item(text);
    }
    let object = part.as_object()?;
    match object.get("type")?.as_str()?.to_ascii_lowercase().as_str() {
        "image" | "image_url" | "input_image" => responses_image_content_item(object),
        _ => None,
    }
}

fn responses_text_content_item(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| json!({ "type": "input_text", "text": text }))
}

fn responses_content_items_contain_media(items: &[Value]) -> bool {
    items.iter().any(|item| {
        item.get("type")
            .and_then(Value::as_str)
            .is_some_and(|item_type| item_type == "input_image" || item_type == "input_file")
    })
}

fn responses_role(role: ProviderMessageRole) -> &'static str {
    match role {
        ProviderMessageRole::System => "developer",
        ProviderMessageRole::Assistant => "assistant",
        ProviderMessageRole::User => "user",
        ProviderMessageRole::Tool => "tool",
    }
}

fn append_response_function_calls(items: &mut Vec<Value>, tool_calls: Option<&Value>) {
    let Some(calls) = tool_calls.and_then(Value::as_array) else {
        return;
    };
    for (index, call) in calls.iter().enumerate() {
        if let Some(function_call) = response_function_call_from_native(call, index) {
            items.push(function_call);
        }
    }
}

fn response_function_call_from_native(tool_call: &Value, index: usize) -> Option<Value> {
    let object = tool_call.as_object()?;
    let function = object.get("function").and_then(Value::as_object);
    let name = function
        .and_then(|value| value.get("name"))
        .or_else(|| object.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())?;
    let arguments = function
        .and_then(|value| value.get("arguments"))
        .or_else(|| object.get("arguments"))
        .map(response_tool_arguments)
        .unwrap_or_else(|| "{}".to_string());
    let call_id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("call_{index}"));
    let namespace = object
        .get("namespace")
        .or_else(|| function?.get("namespace"))
        .and_then(Value::as_str);
    Some(response_call_item(&call_id, name, namespace, arguments))
}

fn response_call_item(
    call_id: &str,
    name: &str,
    namespace: Option<&str>,
    arguments: String,
) -> Value {
    let mut item =
        json!({"type":"function_call","call_id":call_id,"name":name,"arguments":arguments});
    if let Some(ns) = namespace {
        item["namespace"] = json!(ns);
    }
    item
}

// Semantic ingress uses tagged choices; Responses wire uses scalars for policy
// choices and a function object for a named tool. Preserve native wire objects.
fn responses_tool_choice(value: Value) -> Value {
    let Some(choice) = value.as_object() else {
        return value;
    };
    match choice.get("type").and_then(Value::as_str) {
        Some(kind @ ("auto" | "none" | "required")) if choice.len() == 1 => json!(kind),
        Some("tool")
            if choice.len() == 3
                && choice.get("namespace").is_some_and(Value::is_string)
                && choice.get("name").is_some_and(Value::is_string) =>
        {
            json!({"type":"function","namespace":choice["namespace"],"name":choice["name"]})
        }
        Some("tool") if choice.len() == 2 => {
            match choice
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
            {
                Some(name) => json!({"type":"function", "name":name}),
                None => value,
            }
        }
        _ => value,
    }
}

fn build_response_tools(tools: &[Value]) -> Vec<Value> {
    tools.iter().map(build_response_tool).collect()
}

fn build_response_tool(tool: &Value) -> Value {
    if tool.get("type").and_then(Value::as_str) != Some("function") {
        return tool.clone();
    }
    let function = tool.get("function").and_then(Value::as_object);
    let Some(function) = function else {
        return tool.clone();
    };
    let mut mapped = Map::new();
    mapped.insert("type".to_string(), Value::String("function".to_string()));
    if let Some(ns) = tool
        .get("namespace")
        .or_else(|| function.get("namespace"))
        .and_then(Value::as_str)
    {
        mapped.insert("namespace".into(), json!(ns));
    }
    if let Some(name) = function.get("name") {
        mapped.insert("name".to_string(), name.clone());
    }
    if let Some(description) = function.get("description") {
        mapped.insert("description".to_string(), description.clone());
    }
    if let Some(parameters) = function.get("parameters") {
        mapped.insert("parameters".to_string(), parameters.clone());
    }
    if let Some(strict) = function.get("strict") {
        mapped.insert("strict".to_string(), strict.clone());
    }
    Value::Object(mapped)
}

fn parameter_value(input: &ProviderInvocationInput, key: &str) -> Option<Value> {
    input
        .model_parameters
        .get(key)
        .cloned()
        .and_then(normalize_scalar_parameter)
}

fn openai_model_intent(input: &ProviderInvocationInput) -> Result<OpenAiModelIntent> {
    let requested_context_window = match input.model_parameters.get("requested_context_window") {
        Some(Value::Null) | None => None,
        Some(value) => Some(
            value
                .as_u64()
                .filter(|value| *value > 0)
                .ok_or_else(|| anyhow!("requested_context_window must be a positive integer"))?,
        ),
    };
    let reasoning = match input.model_parameters.get("reasoning") {
        Some(Value::Null) | None => None,
        Some(Value::Object(object)) => {
            let unknown = object
                .keys()
                .filter(|name| !matches!(name.as_str(), "mode" | "effort" | "budget_tokens"))
                .cloned()
                .collect::<Vec<_>>();
            if !unknown.is_empty() {
                bail!(
                    "unsupported OpenAI reasoning fields: {}",
                    unknown.join(", ")
                );
            }
            // A budget is a cross-provider hint, not an OpenAI wire field.
            if object
                .get("budget_tokens")
                .is_some_and(|value| !value.is_null() && !value.as_u64().is_some_and(|n| n > 0))
            {
                bail!("reasoning.budget_tokens must be a positive integer");
            }
            let mode = match object.get("mode") {
                Some(Value::Null) | None => None,
                Some(Value::String(mode)) => Some(match mode.as_str() {
                    "adaptive" => OpenAiReasoningMode::Adaptive,
                    "enabled" => OpenAiReasoningMode::Enabled,
                    "disabled" => OpenAiReasoningMode::Disabled,
                    mode => bail!("unsupported OpenAI reasoning mode: {mode}"),
                }),
                Some(_) => bail!("OpenAI reasoning mode must be text"),
            };
            let effort = match object.get("effort") {
                Some(Value::Null) | None => None,
                Some(Value::String(effort))
                    if !effort.is_empty() && effort.trim().len() == effort.len() =>
                {
                    Some(effort.clone())
                }
                Some(_) => bail!("OpenAI reasoning effort must be non-empty text"),
            };
            Some(OpenAiReasoningIntent { mode, effort })
        }
        Some(_) => bail!("OpenAI reasoning parameters must be an object"),
    };
    Ok(OpenAiModelIntent {
        requested_context_window,
        reasoning,
    })
}

fn openai_reasoning_effort(
    input: &ProviderInvocationInput,
    model_intent: &OpenAiModelIntent,
) -> Result<Option<String>> {
    let legacy_effort = match parameter_value(input, "reasoning_effort") {
        Some(Value::String(effort)) => Some(effort),
        Some(_) => bail!("reasoning_effort must be text"),
        None => None,
    };
    if legacy_effort.is_some() {
        return Ok(legacy_effort);
    }
    let Some(reasoning) = model_intent.reasoning.as_ref() else {
        return Ok(None);
    };
    match reasoning.mode {
        Some(OpenAiReasoningMode::Disabled) => {
            if reasoning.effort.is_some() {
                bail!("disabled OpenAI reasoning cannot also declare an effort");
            }
            Ok(Some("none".to_string()))
        }
        Some(OpenAiReasoningMode::Adaptive | OpenAiReasoningMode::Enabled) | None => {
            Ok(reasoning.effort.clone())
        }
    }
}

fn attach_openai_model_intent(
    output: &mut RuntimeInvocationEnvelope,
    model_intent: &OpenAiModelIntent,
) {
    let intent = model_intent.provider_metadata();
    let Some(intent) = intent.as_object().filter(|value| !value.is_empty()) else {
        return;
    };
    if let Some(metadata) = output.result.provider_metadata.as_object_mut() {
        metadata.insert(
            "request_model_parameters".to_string(),
            Value::Object(intent.clone()),
        );
    }
}

fn attach_foreign_protocol_context_decision(
    provider_metadata: &mut Value,
    envelope: Option<&ProtocolContextEnvelope>,
) -> Result<()> {
    let Some(envelope) = envelope else {
        return Ok(());
    };
    if matches!(
        envelope.source_protocol.as_str(),
        "openai_chat" | "openai_responses"
    ) {
        return Ok(());
    }
    append_request_translation_decisions(provider_metadata, ["omitted_foreign_protocol_context"])
}

fn append_request_translation_decisions(
    provider_metadata: &mut Value,
    decisions: impl IntoIterator<Item = &'static str>,
) -> Result<()> {
    let decisions = decisions.into_iter().collect::<Vec<_>>();
    if decisions.is_empty() {
        return Ok(());
    }
    let metadata = provider_metadata
        .as_object_mut()
        .context("OpenAI provider metadata must be an object")?;
    let receipt = metadata
        .entry("provider_request_translation".to_string())
        .or_insert_with(|| json!({ "decisions": [] }));
    let receipt = receipt
        .as_object_mut()
        .context("OpenAI provider request translation receipt must be an object")?;
    let recorded = receipt
        .entry("decisions".to_string())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("OpenAI provider request translation decisions must be an array")?;
    recorded.extend(decisions.into_iter().map(|decision| json!(decision)));
    Ok(())
}

fn normalize_scalar_parameter(value: Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then_some(Value::String(trimmed.to_string()))
        }
        other => Some(other),
    }
}

fn normalize_response_text_format(value: Value) -> Option<Value> {
    match normalize_scalar_parameter(value)? {
        Value::Object(object) if object.contains_key("type") => Some(Value::Object(object)),
        Value::String(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .filter(|value| value.get("type").is_some())
            .or_else(|| Some(json!({ "type": text }))),
        other => Some(json!({ "type": other })),
    }
}

fn response_tool_arguments(arguments: &Value) -> String {
    match arguments {
        Value::String(value) => value.clone(),
        other => other.to_string(),
    }
}

trait WebsocketClock: Send + Sync {
    fn now(&self) -> Instant;
}

#[derive(Debug)]
struct SystemWebsocketClock;

impl WebsocketClock for SystemWebsocketClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Debug, Clone, Copy)]
struct WebsocketLifecyclePolicy {
    soft_drain_min: Duration,
    soft_drain_max: Duration,
    hard_max_age: Duration,
    close_ack_timeout: Duration,
}

impl Default for WebsocketLifecyclePolicy {
    fn default() -> Self {
        Self {
            soft_drain_min: WEBSOCKET_SOFT_DRAIN_MIN,
            soft_drain_max: WEBSOCKET_SOFT_DRAIN_MAX,
            hard_max_age: WEBSOCKET_HARD_MAX_AGE,
            close_ack_timeout: WEBSOCKET_CLOSE_ACK_TIMEOUT,
        }
    }
}

impl WebsocketLifecyclePolicy {
    fn soft_drain_age(self, generation: u64) -> Duration {
        let span = self
            .soft_drain_max
            .saturating_sub(self.soft_drain_min)
            .as_secs();
        self.soft_drain_min + Duration::from_secs(generation % (span + 1))
    }

    fn state_at(
        self,
        generation: u64,
        created_at: Instant,
        now: Instant,
    ) -> WebsocketConnectionState {
        let age = now.saturating_duration_since(created_at);
        if age >= self.hard_max_age {
            WebsocketConnectionState::Closing
        } else if age >= self.soft_drain_age(generation) {
            WebsocketConnectionState::Draining
        } else {
            WebsocketConnectionState::Ready
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebsocketConnectionState {
    Ready,
    Draining,
    Closing,
    Faulted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WebsocketResponseOwner {
    session_key: String,
    generation: u64,
}

#[derive(Debug)]
struct ResponsesWebsocketSession {
    stream: websocket_io::SocketOwner,
    turn_state: Option<String>,
    socket_generation: u64,
    contract_generation: Option<u64>,
    close_identity: Option<close::CloseIdentity>,
    created_at: Instant,
    last_activity: Instant,
    state: WebsocketConnectionState,
}

#[derive(Debug)]
struct WebsocketResponseOutput {
    completed_output: Option<Vec<Value>>,
    envelope: RuntimeInvocationEnvelope,
}

/// Complete scoped native history plus accepted continuation input, materialized
/// by the recorder/rebuild owner. Never construct this from an original delta.
#[derive(Debug)]
struct NativeFullContextRetryBody {
    body: Value,
}

impl NativeFullContextRetryBody {
    fn matches(&self, effective_body: &Value) -> bool {
        self.body == *effective_body
            && self.body.get("previous_response_id").is_none()
            && self.body.get("input").is_some_and(Value::is_array)
    }
}

#[derive(Debug)]
struct WebsocketInvocationError {
    source: anyhow::Error,
    fallback_allowed: bool,
    reconnect_allowed: bool,
    semantic_committed: bool,
    semantic_terminal: bool,
    disposition: Option<RecoveryDisposition>,
    transition: Option<RecoveryTransition>,
    socket_incarnation: Option<u64>,
    transport_generation: Option<u64>,
    /// Typed failure that preceded a bounded recovery attempt, preserved so the
    /// original transport error and the final recovery outcome stay separately
    /// auditable.
    original_failure: Option<ProviderRuntimeError>,
    failure_diagnostics: Vec<Value>,
    recovery_state: Option<RecoveryFsm>,
    recovery_transport: RecoveryTransport,
    native_full_context_retry_body: Option<NativeFullContextRetryBody>,
}

impl WebsocketInvocationError {
    fn transport_unavailable(message: impl Into<String>) -> Self {
        Self::reconnect_allowed(anyhow::Error::new(ProviderRuntimeError {
            kind: ProviderRuntimeErrorKind::ProviderTransportUnavailable,
            message: message.into(),
            provider_summary: None,
            provider_details: None,
        }))
    }

    fn connect_unavailable(source: anyhow::Error) -> Self {
        Self::reconnect_allowed(anyhow::Error::new(recovery_diagnostics::safe_error(
            &source,
        )))
    }

    fn fallback_allowed(source: anyhow::Error) -> Self {
        Self {
            source,
            fallback_allowed: true,
            reconnect_allowed: false,
            semantic_committed: false,
            semantic_terminal: false,
            disposition: None,
            transition: None,
            socket_incarnation: None,
            transport_generation: None,
            original_failure: None,
            failure_diagnostics: Vec::new(),
            recovery_state: None,
            recovery_transport: RecoveryTransport::AiNativeWebSocket,
            native_full_context_retry_body: None,
        }
    }

    fn fallback_blocked(source: anyhow::Error) -> Self {
        Self {
            source,
            fallback_allowed: false,
            reconnect_allowed: false,
            semantic_committed: false,
            semantic_terminal: false,
            disposition: None,
            transition: None,
            socket_incarnation: None,
            transport_generation: None,
            original_failure: None,
            failure_diagnostics: Vec::new(),
            recovery_state: None,
            recovery_transport: RecoveryTransport::AiNativeWebSocket,
            native_full_context_retry_body: None,
        }
    }

    fn from_stream_state(source: anyhow::Error, fallback_blocked: bool) -> Self {
        if fallback_blocked {
            let mut error = Self::fallback_blocked(source);
            error.semantic_committed = true;
            error
        } else {
            Self::fallback_allowed(source)
        }
    }

    fn reconnect_allowed(source: anyhow::Error) -> Self {
        Self {
            source,
            fallback_allowed: true,
            reconnect_allowed: true,
            semantic_committed: false,
            semantic_terminal: false,
            disposition: None,
            transition: None,
            socket_incarnation: None,
            transport_generation: None,
            original_failure: None,
            failure_diagnostics: Vec::new(),
            recovery_state: None,
            recovery_transport: RecoveryTransport::AiNativeWebSocket,
            native_full_context_retry_body: None,
        }
    }

    fn from_reconnectable_stream_state(source: anyhow::Error, fallback_blocked: bool) -> Self {
        if fallback_blocked {
            let mut error = Self::fallback_blocked(source);
            error.semantic_committed = true;
            error
        } else {
            Self::reconnect_allowed(source)
        }
    }
}

// One deadline owns the entire DNS/TCP/(CONNECT)/TLS/Upgrade future. Dropping
// it on timeout also drops any partially established socket or proxy tunnel.
async fn bounded_websocket_establishment<T>(
    absolute_deadline_unix_ms: Option<i64>,
    establish: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let started = tokio::time::Instant::now();
    let allowance = if let Some(absolute) = absolute_deadline_unix_ms {
        let remaining = absolute.saturating_sub(close::unix_time_ms());
        if remaining <= 0 {
            return Err(recovery_diagnostics::transport_error(
                "attempt_admission",
                "deadline_exceeded",
                None,
            ));
        }
        websocket_io::WRITE_TIMEOUT.min(Duration::from_millis(remaining as u64))
    } else {
        websocket_io::WRITE_TIMEOUT
    };
    let deadline = started + allowance;
    match tokio::time::timeout_at(deadline, establish).await {
        // Tokio may poll a ready future before its timer at the boundary. Raw
        // success is accepted strictly before D, before constructing an owner.
        Ok(Ok(value)) if tokio::time::Instant::now() < deadline => Ok(value),
        Ok(Err(error)) => Err(error),
        _ => Err(recovery_diagnostics::transport_error(
            "websocket_connect_timeout",
            "transport_disconnected",
            None,
        )),
    }
}

async fn connect_responses_websocket(
    config: &ProviderConfig,
    turn_state: Option<&str>,
    protocol_context: &RestoredProtocolContext,
    socket_generation: u64,
    contract_generation: Option<u64>,
    now: Instant,
    absolute_deadline_unix_ms: Option<i64>,
) -> Result<ResponsesWebsocketSession> {
    let url = build_websocket_url(config, protocol_context)?;
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| anyhow!("failed to build websocket request: {error}"))?;
    request.headers_mut().extend(build_websocket_headers(
        config,
        turn_state,
        protocol_context,
    )?);
    let (stream, response) = bounded_websocket_establishment(absolute_deadline_unix_ms, async {
        if config.proxy_url.is_some() {
            connect_responses_websocket_through_proxy(config, &url, request).await
        } else {
            connect_async_with_config(request, Some(websocket_io::config()), false)
                .await
                .map_err(map_websocket_error)
        }
    })
    .await?;
    // Codex turn state is first-writer-wins within a turn; continuation handshakes
    // must not rotate the sticky routing token for later tool callbacks.
    let turn_state = turn_state.map(ToOwned::to_owned).or_else(|| {
        response
            .headers()
            .get(X_CODEX_TURN_STATE_HEADER)
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.trim().is_empty())
            .map(ToOwned::to_owned)
    });
    Ok(ResponsesWebsocketSession {
        stream: websocket_io::SocketOwner::new(stream),
        turn_state,
        socket_generation,
        contract_generation,
        close_identity: None,
        created_at: now,
        last_activity: now,
        state: WebsocketConnectionState::Ready,
    })
}

async fn connect_responses_websocket_through_proxy(
    config: &ProviderConfig,
    url: &Url,
    request: ClientHandshakeRequest,
) -> Result<(
    WebSocketStream<MaybeTlsStream<TcpStream>>,
    ClientHandshakeResponse,
)> {
    let proxy_url = config
        .proxy_url
        .as_deref()
        .ok_or_else(|| anyhow!("proxy_url is required"))?;
    let target = proxy_connect_target(url)?;
    let stream = connect_http_proxy_tunnel(proxy_url, &target).await?;
    client_async_tls_with_config(request, stream, Some(websocket_io::config()), None)
        .await
        .map_err(map_websocket_error)
}

fn proxy_connect_target(url: &Url) -> Result<String> {
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("websocket url missing host"))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| anyhow!("websocket url missing port"))?;
    Ok(format!("{}:{port}", format_authority_host(host)))
}

async fn connect_http_proxy_tunnel(proxy_url: &str, target: &str) -> Result<TcpStream> {
    let proxy = Url::parse(proxy_url).with_context(|| "invalid proxy_url")?;
    if proxy.scheme() != "http" {
        bail!("proxy_url must use http scheme");
    }
    let proxy_host = proxy
        .host_str()
        .ok_or_else(|| anyhow!("proxy_url missing host"))?;
    let proxy_port = proxy
        .port_or_known_default()
        .ok_or_else(|| anyhow!("proxy_url missing port"))?;
    let proxy_address = format!("{}:{proxy_port}", format_authority_host(proxy_host));
    let mut stream = TcpStream::connect(&proxy_address)
        .await
        .with_context(|| format!("connecting proxy {proxy_address}"))?;

    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(proxy_authorization) = proxy_authorization_header(&proxy) {
        request.push_str(&proxy_authorization);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .context("writing proxy CONNECT request")?;

    let mut response = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !response.windows(4).any(|window| window == b"\r\n\r\n") {
        if response.len() > 8192 {
            bail!("proxy CONNECT response headers exceeded 8192 bytes");
        }
        let read = stream
            .read(&mut chunk)
            .await
            .context("reading proxy CONNECT response")?;
        if read == 0 {
            bail!("proxy closed before CONNECT response");
        }
        response.extend_from_slice(&chunk[..read]);
    }

    let response_text = String::from_utf8_lossy(&response);
    let status_line = response_text.lines().next().unwrap_or_default();
    let status = status_line.split_whitespace().nth(1).unwrap_or_default();
    if status != "200" {
        bail!("proxy CONNECT failed: {status_line}");
    }
    Ok(stream)
}

fn proxy_authorization_header(proxy: &Url) -> Option<String> {
    let username = proxy.username();
    if username.is_empty() {
        return None;
    }
    let password = proxy.password().unwrap_or_default();
    let credentials = format!("{username}:{password}");
    let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
    Some(format!("Proxy-Authorization: Basic {encoded}"))
}

fn format_authority_host(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

fn build_websocket_url(
    config: &ProviderConfig,
    protocol_context: &RestoredProtocolContext,
) -> Result<Url> {
    let mut url = build_inference_url(config, "/responses", protocol_context)?;
    let websocket_scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => bail!("unsupported websocket base_url scheme: {other}"),
    };
    url.set_scheme(websocket_scheme)
        .map_err(|_| anyhow!("unsupported websocket base_url scheme"))?;
    Ok(url)
}

fn build_websocket_headers(
    config: &ProviderConfig,
    turn_state: Option<&str>,
    protocol_context: &RestoredProtocolContext,
) -> Result<HeaderMap> {
    let mut headers = build_base_headers(config, false, "application/json")?;
    // The adapter has already validated the client's protocol context. The
    // transport beta may be repeated by Codex, but must match our wire version.
    append_protocol_headers(&mut headers, protocol_context)?;
    let beta = headers.get_all("openai-beta").iter().collect::<Vec<_>>();
    if beta.len() > 1
        || beta
            .first()
            .is_some_and(|value| value.as_bytes() != RESPONSES_WEBSOCKETS_BETA.as_bytes())
    {
        bail!("protocol context header collides with an owned field: openai-beta");
    }
    // A provider-issued sticky token owns reconnects after the first handshake.
    if let Some(turn_state) = turn_state.filter(|value| !value.trim().is_empty()) {
        headers.insert(
            HeaderName::from_static(X_CODEX_TURN_STATE_HEADER),
            HeaderValue::from_str(turn_state).context("invalid x-codex-turn-state header")?,
        );
    }
    headers.insert(
        HeaderName::from_static("openai-beta"),
        HeaderValue::from_static(RESPONSES_WEBSOCKETS_BETA),
    );
    inject_provider_auth(&mut headers, config)?;
    Ok(headers)
}

fn build_websocket_response_create_body(mut body: Value) -> Value {
    let mut object = Map::new();
    object.insert(
        "type".to_string(),
        Value::String("response.create".to_string()),
    );
    if let Value::Object(body_object) = &mut body {
        // These HTTP options do not belong on response.create. The caller keeps
        // the original body intact for SSE recovery.
        body_object.remove("stream");
        body_object.remove("background");
        for (key, value) in std::mem::take(body_object) {
            // HTTP Responses accepts a string input, while response.create on
            // the provider WebSocket expects input items (as in Codex's typed
            // ResponseCreateWsRequest). Preserve the request's user message.
            let value = if key == "input" {
                match value {
                    Value::String(content) => json!([{"role":"user","content":content}]),
                    other => other,
                }
            } else {
                value
            };
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

fn websocket_history_scope(config: &ProviderConfig, input: &ProviderInvocationInput) -> String {
    // Host-sealed logical identity includes workspace/actor and remains stable across
    // physical generation rotation. Client-provided headers alone are not ownership.
    let directive = transport_session_directive(input).ok().flatten();
    format!(
        "{}\n{}\n{}",
        input.provider_code,
        input.native_transport.is_some(),
        websocket_session_key(config, input, directive.as_ref())
    )
}

fn websocket_session_key(
    config: &ProviderConfig,
    input: &ProviderInvocationInput,
    directive: Option<&TransportSessionDirective>,
) -> String {
    let api_key_fingerprint = credential_fingerprint(&config.api_key);
    format!(
        "{}\n{}\n{:?}\n{}\n{}\n{}\n{}\n{}",
        input.provider_instance_id,
        config.base_url,
        config.inference_endpoint,
        api_key_fingerprint,
        config
            .proxy_url
            .as_deref()
            .map(credential_fingerprint)
            .unwrap_or_default(),
        config.organization.as_deref().unwrap_or_default(),
        config.project.as_deref().unwrap_or_default(),
        // A Host-sealed session keeps one socket across semantic and native
        // turns. Turn-specific headers must not split its physical key.
        // Model/protocol and routing-sensitive handshake fields still fence it.
        serde_json::to_string(&(
            &input.protocol,
            &input.model,
            directive.map(|directive| &directive.logical_session_id),
            input.client_protocol_envelope.as_ref().map(|context| (
                &context.source_protocol,
                context
                    .headers
                    .iter()
                    .filter(
                        |(name, _)| (directive.is_none() && input.native_transport.is_none())
                            || matches!(
                                name.as_str(),
                                "session-id"
                                    | "thread-id"
                                    | "conversation_id"
                                    | "openai-organization"
                                    | "openai-project"
                            )
                    )
                    .collect::<Vec<_>>(),
                &context.query,
            )),
        ))
        .unwrap_or_default(),
    )
}

fn credential_fingerprint(api_key: &str) -> String {
    let digest = Sha256::digest(api_key.as_bytes());
    format!("sha256:{digest:x}")
}

fn can_fallback_to_http(error: &anyhow::Error) -> bool {
    if let Some(category) = recovery_diagnostics::transport_category(error) {
        return category != "authorization_rejected";
    }
    let message = error.to_string().to_ascii_lowercase();
    !(message.contains("401")
        || message.contains("403")
        || message.contains("unauthorized")
        || message.contains("forbidden")
        || message.contains("invalid_api_key")
        || message.contains("authorization rejected"))
}

fn websocket_proxy_failure_requires_fresh_turn_state(error: &anyhow::Error) -> bool {
    if let Some(category) = recovery_diagnostics::transport_category(error) {
        return category == "proxy_failed";
    }
    let message = error.to_string().to_ascii_lowercase();
    message.contains("upstream websocket proxy failed")
}

fn websocket_previous_response_unavailable(error: &anyhow::Error) -> bool {
    if let Some(category) = recovery_diagnostics::transport_category(error) {
        return category == "previous_response_unavailable";
    }
    let message = error.to_string().to_ascii_lowercase();
    message.contains("previous_response_id")
        && (message.contains("no longer available")
            || message.contains("not available")
            || message.contains("unavailable"))
}

async fn send_websocket_json(session: &mut ResponsesWebsocketSession, body: &Value) -> Result<()> {
    let payload = serde_json::to_string(body)?;
    protocol_observation::record(
        "websocket",
        "prepared",
        "request_prepared",
        payload.as_bytes(),
        None,
    );
    session.stream.send(Message::Text(payload.into())).await
}

async fn read_websocket_response<F>(
    session: &mut ResponsesWebsocketSession,
    request_body: &mut Value,
    input: &ProviderInvocationInput,
    on_event: &mut F,
) -> Result<WebsocketResponseOutput, WebsocketInvocationError>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let mut visibility = visibility::Visibility::default();
    read_websocket_response_visible(session, request_body, input, on_event, &mut visibility)
        .await
        .map_err(|mut error| {
            let message = error.source.to_string();
            error.source = error.source.context(visibility.snapshot()).context(message);
            error
        })
}

async fn read_websocket_response_visible<F>(
    session: &mut ResponsesWebsocketSession,
    request_body: &mut Value,
    input: &ProviderInvocationInput,
    on_event: &mut F,
    visibility: &mut visibility::Visibility,
) -> Result<WebsocketResponseOutput, WebsocketInvocationError>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let activity = session.stream.activity();
    send_websocket_json(session, request_body)
        .await
        .map_err(WebsocketInvocationError::connect_unavailable)?;

    let mut events = Vec::new();
    let mut all_events = Vec::new();
    let mut text = String::new();
    let mut tool_calls = ResponseToolCalls::default();
    let mut usage = ProviderUsage::default();
    let mut finish_reason = ProviderFinishReason::Unknown;
    let mut response_id = Value::Null;
    let mut semantic_terminal_failure_seen = false;
    let mut completed_output = None;

    loop {
        let next_message =
            match tokio::time::timeout(STREAM_IDLE_TIMEOUT, session.stream.next()).await {
                Ok(message) => message,
                Err(_) => {
                    let error = anyhow!("idle timeout waiting for Responses websocket");
                    return Err(WebsocketInvocationError::from_reconnectable_stream_state(
                        error,
                        visibility.committed() || semantic_terminal_failure_seen,
                    ));
                }
            };
        let Some(message) = next_message else {
            let error = session
                .stream
                .failure()
                .map(anyhow::Error::new)
                .unwrap_or_else(|| anyhow!("websocket closed before response.completed"));
            return Err(WebsocketInvocationError::from_reconnectable_stream_state(
                error,
                visibility.committed() || semantic_terminal_failure_seen,
            ));
        };
        let message = message.map_err(|error| {
            WebsocketInvocationError::from_reconnectable_stream_state(
                error,
                visibility.committed() || semantic_terminal_failure_seen,
            )
        })?;

        match message {
            Message::Text(payload) => {
                protocol_observation::record(
                    "websocket",
                    "received",
                    "message",
                    payload.as_bytes(),
                    None,
                );
                let payload = payload.as_str();
                if let Some(error) = upstream_error::websocket(payload) {
                    let mut failure = WebsocketInvocationError::from_stream_state(
                        anyhow::Error::new(error),
                        visibility.committed(),
                    );
                    failure.semantic_terminal = true;
                    return Err(failure);
                }
                semantic_terminal_failure_seen |= websocket_payload_blocks_http_fallback(payload);
                if let Ok(raw) = serde_json::from_str::<Value>(payload) {
                    visibility.observe(&raw);
                    completed_output = completed_native_output(&raw).or(completed_output);
                }
                process_response_sse_payload(
                    payload,
                    &mut events,
                    &mut text,
                    &mut tool_calls,
                    &mut usage,
                    &mut finish_reason,
                    &mut response_id,
                )
                .map_err(|error| {
                    let committed = visibility.committed() || semantic_terminal_failure_seen;
                    let mut failure = if input.native_transport.is_some() && !committed {
                        // Invalid native payloads are protocol refusals, not
                        // transport rejection admitting a complete-context HTTP send.
                        WebsocketInvocationError::fallback_blocked(error)
                    } else {
                        WebsocketInvocationError::from_stream_state(error, committed)
                    };
                    failure.semantic_terminal = semantic_terminal_failure_seen;
                    failure
                })?;
                visibility
                    .publish(&mut events, &mut all_events, on_event)
                    .map_err(|error| {
                        WebsocketInvocationError::from_stream_state(error, visibility.committed())
                    })?;
                if response_stream_finished(&finish_reason) {
                    break;
                }
            }
            Message::Ping(_) => {}
            Message::Pong(_) => {}
            Message::Close(frame) => {
                let error = session
                    .stream
                    .failure()
                    .map(anyhow::Error::new)
                    .unwrap_or_else(|| websocket_closed_before_completed_error(frame));
                return Err(WebsocketInvocationError::from_reconnectable_stream_state(
                    error,
                    visibility.committed() || semantic_terminal_failure_seen,
                ));
            }
            Message::Binary(payload) => {
                protocol_observation::record("websocket", "received", "message", &payload, None);
            }
            Message::Frame(_) => {}
        }
    }

    if response_id.is_null() {
        return Err(WebsocketInvocationError::from_stream_state(
            anyhow!("websocket closed before response.completed"),
            visibility.committed() || semantic_terminal_failure_seen,
        ));
    }
    if matches!(finish_reason, ProviderFinishReason::Unknown) {
        return Err(WebsocketInvocationError::fallback_blocked(anyhow!(
            "websocket closed before response.completed"
        )));
    }

    visibility
        .flush(&mut all_events, on_event)
        .map_err(WebsocketInvocationError::fallback_blocked)?;
    for item in completed_output.iter_mut().flatten() {
        tool_calls.restore_namespace(item);
    }
    let output = finalize_response_stream(
        all_events,
        text,
        tool_calls.into_vec(),
        usage,
        finish_reason,
        response_id,
        json!({
            "request_model": input.model,
            "transport": "responses_websocket",
        }),
        on_event,
    )
    .map_err(WebsocketInvocationError::fallback_blocked)?;
    activity.complete();
    Ok(WebsocketResponseOutput {
        completed_output,
        envelope: output,
    })
}

fn map_websocket_error(error: WebSocketError) -> anyhow::Error {
    match error {
        WebSocketError::Io(error) => recovery_diagnostics::network_error(&error),
        WebSocketError::Http(response) if matches!(response.status().as_u16(), 401 | 403) => {
            recovery_diagnostics::transport_error("websocket_error", "authorization_rejected", None)
        }
        WebSocketError::Protocol(_)
        | WebSocketError::Utf8(_)
        | WebSocketError::HttpFormat(_)
        | WebSocketError::AttackAttempt
        | WebSocketError::Capacity(_) => {
            recovery_diagnostics::transport_error("websocket_error", "protocol_error", None)
        }
        _ => {
            recovery_diagnostics::transport_error("websocket_error", "transport_disconnected", None)
        }
    }
}

fn websocket_closed_before_completed_error(
    frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>,
) -> anyhow::Error {
    recovery_diagnostics::close_error(frame)
}

fn completed_native_output(payload: &Value) -> Option<Vec<Value>> {
    if !matches!(
        payload.get("type").and_then(Value::as_str),
        Some("response.completed" | "response.done")
    ) {
        return None;
    }
    let response = payload.get("response")?;
    if response_status_blocks_http_fallback(response) {
        return None;
    }
    response.get("output")?.as_array().cloned()
}

fn websocket_payload_blocks_http_fallback(payload: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return false;
    };
    match value.get("type").and_then(Value::as_str) {
        Some("response.failed") | Some("response.incomplete") => true,
        Some("response.completed") | Some("response.done") => value
            .get("response")
            .is_some_and(response_status_blocks_http_fallback),
        _ => false,
    }
}

fn response_status_blocks_http_fallback(response: &Value) -> bool {
    response
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "failed" | "incomplete" | "cancelled"))
}

fn response_stream_finished(finish_reason: &ProviderFinishReason) -> bool {
    !matches!(finish_reason, ProviderFinishReason::Unknown)
}

fn websocket_event_commits_output(event: &ProviderStreamEvent) -> bool {
    matches!(
        event,
        ProviderStreamEvent::TextDelta { .. }
            | ProviderStreamEvent::ReasoningDelta { .. }
            | ProviderStreamEvent::ToolCallDelta { .. }
            | ProviderStreamEvent::ToolCallCommit { .. }
            | ProviderStreamEvent::ResponsesOutputDelta { .. }
            | ProviderStreamEvent::OutputItem { .. }
    ) || matches!(event, ProviderStreamEvent::NativeEvent { event, .. }
        if visibility::semantic_kind(event).is_some())
}

#[derive(Debug, Default)]
struct ChatToolCallState {
    id: Option<String>,
    name: String,
    arguments: String,
}

impl ChatToolCallState {
    fn into_provider_call(self, index: usize) -> ProviderToolCall {
        let arguments = if self.arguments.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&self.arguments).unwrap_or_else(|_| Value::String(self.arguments))
        };
        ProviderToolCall {
            namespace: None,
            id: self.id.unwrap_or_else(|| format!("call_{index}")),
            name: if self.name.is_empty() {
                "unknown_tool".to_string()
            } else {
                self.name
            },
            arguments,
        }
    }
}

async fn read_chat_streaming_response<F>(
    response: reqwest::Response,
    request_model: String,
    on_event: &mut F,
) -> Result<RuntimeInvocationEnvelope>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let status = response.status();
    if !status.is_success() {
        return Err(provider_upstream_error_from_response(response)
            .await?
            .into());
    }
    let headers = response.headers().clone();
    let upstream_request_id = header_text(&headers, "x-request-id");
    let upstream_model =
        header_text(&headers, "openai-model").or_else(|| header_text(&headers, "x-openai-model"));
    let models_etag = header_text(&headers, "x-models-etag");
    let mut all_events = Vec::new();
    let mut events = Vec::new();
    let mut text = String::new();
    let mut tool_calls = BTreeMap::new();
    let mut usage = ProviderUsage::default();
    let mut finish_reason = ProviderFinishReason::Unknown;
    let mut response_id = Value::Null;
    let raw_stream = response
        .bytes_stream()
        .inspect(protocol_observation::observe_chunk)
        .map(move |chunk| {
            let chunk = chunk.map_err(|_| {
                recovery_diagnostics::transport_error("http_body", "transport_disconnected", None)
            })?;
            Ok::<_, anyhow::Error>(chunk)
        });
    let mut stream = raw_stream.eventsource();
    while let Some(event) = tokio::time::timeout(STREAM_IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| {
            recovery_diagnostics::transport_error("http_idle", "transport_disconnected", None)
        })?
    {
        let event = match event {
            Ok(event) => event,
            Err(_) if response_stream_finished(&finish_reason) => break,
            Err(eventsource_stream::EventStreamError::Transport(error)) => return Err(error),
            Err(error) => return Err(anyhow!("invalid Chat Completions SSE stream: {error}")),
        };
        process_chat_sse_data(
            &event.data,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )?;
        emit_new_events(&events, on_event)?;
        all_events.append(&mut events);
    }
    if response_id.is_null() || !response_stream_finished(&finish_reason) {
        return Err(recovery_diagnostics::transport_error(
            "http_eof",
            "transport_disconnected",
            None,
        ));
    }
    let tool_calls = tool_calls
        .into_iter()
        .map(|(index, call)| call.into_provider_call(index))
        .collect::<Vec<_>>();
    if usage.has_any_value() {
        events.push(ProviderStreamEvent::UsageSnapshot {
            usage: usage.clone(),
        });
    }
    for call in &tool_calls {
        events.push(ProviderStreamEvent::ToolCallCommit { call: call.clone() });
    }
    events.push(ProviderStreamEvent::Finish {
        reason: finish_reason.clone(),
    });
    emit_new_events(&events, on_event)?;
    all_events.extend(events);
    let native_response_id = response_id.as_str().map(ToOwned::to_owned);
    Ok(RuntimeInvocationEnvelope {
        events: all_events,
        result: ProviderInvocationResult {
            final_content: (!text.is_empty()).then_some(text),
            response_id: native_response_id,
            tool_calls,
            mcp_calls: Vec::new(),
            usage,
            finish_reason: Some(finish_reason),
            provider_metadata: json!({
                "request_model": request_model,
                "transport": "http_sse",
                "protocol": "openai_chat",
                "response_id": response_id,
                "upstream_request_id": upstream_request_id,
                "upstream_model": upstream_model,
                "models_etag": models_etag,
            }),
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn process_chat_sse_data(
    data: &str,
    events: &mut Vec<ProviderStreamEvent>,
    text: &mut String,
    tool_calls: &mut BTreeMap<usize, ChatToolCallState>,
    usage: &mut ProviderUsage,
    finish_reason: &mut ProviderFinishReason,
    response_id: &mut Value,
) -> Result<()> {
    if data.is_empty() || data == "[DONE]" {
        return Ok(());
    }
    let payload: Value = serde_json::from_str(data)?;
    if let Some(error) = payload.get("error") {
        return Err(anyhow::Error::new(upstream_error::error(
            Some(error),
            "Chat Completions stream error",
            None,
            None,
        )));
    }
    if let Some(id) = payload.get("id") {
        *response_id = id.clone();
    }
    if let Some(raw_usage) = payload.get("usage") {
        *usage = normalize_chat_usage(raw_usage);
    }
    let Some(choices) = payload.get("choices").and_then(Value::as_array) else {
        return Ok(());
    };
    for choice in choices {
        if let Some(delta) = choice.get("delta").and_then(Value::as_object) {
            if let Some(content) = delta.get("content").and_then(Value::as_str) {
                text.push_str(content);
                events.push(ProviderStreamEvent::TextDelta {
                    delta: content.to_string(),
                });
            }
            if let Some(reasoning) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
            {
                events.push(ProviderStreamEvent::ReasoningDelta {
                    delta: reasoning.to_string(),
                });
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (fallback_index, call) in calls.iter().enumerate() {
                    let index = call
                        .get("index")
                        .and_then(Value::as_u64)
                        .and_then(|value| usize::try_from(value).ok())
                        .unwrap_or(fallback_index);
                    let state = tool_calls.entry(index).or_default();
                    if let Some(id) = call.get("id").and_then(Value::as_str) {
                        state.id = Some(id.to_string());
                    }
                    if let Some(name) = call
                        .get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(Value::as_str)
                    {
                        state.name.push_str(name);
                    }
                    let arguments = call
                        .get("function")
                        .and_then(|function| function.get("arguments"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    state.arguments.push_str(arguments);
                    events.push(ProviderStreamEvent::ToolCallDelta {
                        call_id: state.id.clone().unwrap_or_else(|| format!("call_{index}")),
                        delta: Value::String(arguments.to_string()),
                    });
                }
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            *finish_reason = chat_finish_reason(reason);
        }
    }
    Ok(())
}

fn chat_finish_reason(reason: &str) -> ProviderFinishReason {
    match reason {
        "stop" => ProviderFinishReason::Stop,
        "length" => ProviderFinishReason::Length,
        "tool_calls" | "function_call" => ProviderFinishReason::ToolCall,
        "content_filter" => ProviderFinishReason::ContentFilter,
        _ => ProviderFinishReason::Unknown,
    }
}

fn normalize_chat_usage(raw: &Value) -> ProviderUsage {
    ProviderUsage {
        input_tokens: raw.get("prompt_tokens").and_then(Value::as_u64),
        output_tokens: raw.get("completion_tokens").and_then(Value::as_u64),
        reasoning_tokens: raw
            .get("completion_tokens_details")
            .and_then(|value| value.get("reasoning_tokens"))
            .and_then(Value::as_u64),
        cache_read_tokens: raw
            .get("prompt_tokens_details")
            .and_then(|value| value.get("cached_tokens"))
            .and_then(Value::as_u64),
        // Official Chat Completions prompt details report input cache writes.
        cache_write_tokens: raw
            .get("prompt_tokens_details")
            .and_then(|value| value.get("cache_write_tokens"))
            .and_then(Value::as_u64),
        input_cache_miss_tokens: None,
        cache_write_by_ttl_seconds: None,
        total_tokens: raw.get("total_tokens").and_then(Value::as_u64),
    }
}

async fn read_streaming_response<F>(
    response: reqwest::Response,
    request_model: String,
    on_event: &mut F,
    native_passthrough: bool,
) -> Result<RuntimeInvocationEnvelope>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let mut visibility = visibility::Visibility::default();
    read_streaming_response_visible(
        response,
        request_model,
        on_event,
        native_passthrough,
        &mut visibility,
    )
    .await
    .map_err(|error| {
        let message = error.to_string();
        error.context(visibility.snapshot()).context(message)
    })
}

async fn read_streaming_response_visible<F>(
    response: reqwest::Response,
    request_model: String,
    on_event: &mut F,
    native_passthrough: bool,
    visibility: &mut visibility::Visibility,
) -> Result<RuntimeInvocationEnvelope>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    let status = response.status();
    if !status.is_success() {
        return Err(provider_upstream_error_from_response(response)
            .await?
            .into());
    }
    let headers = response.headers().clone();
    let upstream_request_id = header_text(&headers, "x-request-id");
    let upstream_model =
        header_text(&headers, "openai-model").or_else(|| header_text(&headers, "x-openai-model"));
    let models_etag = header_text(&headers, "x-models-etag");
    let mut events = Vec::new();
    let mut all_events = Vec::new();
    let mut text = String::new();
    let mut tool_calls = ResponseToolCalls::default();
    let mut usage = ProviderUsage::default();
    let mut finish_reason = ProviderFinishReason::Unknown;
    let mut response_id = Value::Null;
    let raw_stream = response
        .bytes_stream()
        .inspect(protocol_observation::observe_chunk)
        .map(move |chunk| {
            let chunk = chunk.map_err(|_| {
                recovery_diagnostics::transport_error("http_body", "transport_disconnected", None)
            })?;
            Ok::<_, anyhow::Error>(chunk)
        });
    let mut stream = raw_stream.eventsource();
    while let Some(event) = tokio::time::timeout(STREAM_IDLE_TIMEOUT, stream.next())
        .await
        .map_err(|_| {
            recovery_diagnostics::transport_error("http_idle", "transport_disconnected", None)
        })?
    {
        let event = match event {
            Ok(event) => event,
            Err(_) if response_stream_finished(&finish_reason) => break,
            Err(eventsource_stream::EventStreamError::Transport(error)) => return Err(error),
            Err(error) => return Err(anyhow!("invalid Responses SSE stream: {error}")),
        };
        if event.data.is_empty() || event.data == "[DONE]" {
            continue;
        }
        let raw: Value = serde_json::from_str(&event.data)?;
        visibility.observe(&raw);
        if native_passthrough {
            events.push(ProviderStreamEvent::NativeEvent {
                protocol: "openai_responses".to_string(),
                event: raw,
            });
        }
        process_response_sse_payload(
            &event.data,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )?;
        visibility.publish(&mut events, &mut all_events, on_event)?;
        // Responses terminals own the final output and usage. Waiting for HTTP EOF
        // after publishing one keeps the invocation and socket alive unnecessarily.
        // Chat Completions has a separate reader because usage can follow its finish.
        if response_stream_finished(&finish_reason) {
            break;
        }
    }
    if response_id.is_null() || !response_stream_finished(&finish_reason) {
        return Err(recovery_diagnostics::transport_error(
            "http_eof",
            "transport_disconnected",
            None,
        ));
    }
    visibility.flush(&mut all_events, on_event)?;
    if usage.has_any_value() {
        events.push(ProviderStreamEvent::UsageSnapshot {
            usage: usage.clone(),
        });
    }
    for call in tool_calls.iter() {
        events.push(ProviderStreamEvent::ToolCallCommit { call: call.clone() });
    }
    events.push(ProviderStreamEvent::Finish {
        reason: finish_reason.clone(),
    });
    emit_new_events(&events, on_event)?;
    all_events.extend(events);
    let native_response_id = response_id.as_str().map(ToOwned::to_owned);
    Ok(RuntimeInvocationEnvelope {
        events: all_events,
        result: ProviderInvocationResult {
            final_content: (!text.is_empty()).then_some(text),
            response_id: native_response_id,
            tool_calls: tool_calls.into_vec(),
            mcp_calls: Vec::new(),
            usage,
            finish_reason: Some(finish_reason),
            provider_metadata: json!({
                "request_model": request_model,
                "transport": "http_sse",
                "response_id": response_id,
                "upstream_request_id": upstream_request_id,
                "upstream_model": upstream_model,
                "models_etag": models_etag,
            }),
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn finalize_response_stream<F>(
    mut all_events: Vec<ProviderStreamEvent>,
    text: String,
    tool_calls: Vec<ProviderToolCall>,
    usage: ProviderUsage,
    finish_reason: ProviderFinishReason,
    response_id: Value,
    mut provider_metadata: Value,
    on_event: &mut F,
) -> Result<RuntimeInvocationEnvelope>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    if response_id.is_null() {
        bail!("stream closed before response.completed");
    }
    let mut events = Vec::new();
    if usage.has_any_value() {
        events.push(ProviderStreamEvent::UsageSnapshot {
            usage: usage.clone(),
        });
    }
    for call in &tool_calls {
        events.push(ProviderStreamEvent::ToolCallCommit { call: call.clone() });
    }
    events.push(ProviderStreamEvent::Finish {
        reason: finish_reason.clone(),
    });
    emit_new_events(&events, on_event)?;
    all_events.extend(events);
    let native_response_id = response_id.as_str().map(ToOwned::to_owned);

    if let Some(metadata) = provider_metadata.as_object_mut() {
        metadata.insert("response_id".to_string(), response_id.clone());
    }

    Ok(RuntimeInvocationEnvelope {
        events: all_events,
        result: ProviderInvocationResult {
            final_content: (!text.is_empty()).then_some(text),
            response_id: native_response_id,
            tool_calls,
            mcp_calls: Vec::new(),
            usage,
            finish_reason: Some(finish_reason),
            provider_metadata,
        },
    })
}

fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
fn emit_native_response_sse_data<F>(data: &str, on_event: &mut F) -> Result<()>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    if data.is_empty() || data == "[DONE]" {
        return Ok(());
    }
    let event = ProviderStreamEvent::NativeEvent {
        protocol: "openai_responses".to_string(),
        event: serde_json::from_str(data)?,
    };
    on_event(&event)
}

#[cfg(test)]
fn process_response_sse_data(
    data: &str,
    events: &mut Vec<ProviderStreamEvent>,
    text: &mut String,
    tool_calls: &mut ResponseToolCalls,
    usage: &mut ProviderUsage,
    finish_reason: &mut ProviderFinishReason,
    response_id: &mut Value,
) -> Result<()> {
    process_response_sse_payload(
        data,
        events,
        text,
        tool_calls,
        usage,
        finish_reason,
        response_id,
    )
}

fn process_response_sse_payload(
    data: &str,
    events: &mut Vec<ProviderStreamEvent>,
    text: &mut String,
    tool_calls: &mut ResponseToolCalls,
    usage: &mut ProviderUsage,
    finish_reason: &mut ProviderFinishReason,
    response_id: &mut Value,
) -> Result<()> {
    if data.is_empty() || data == "[DONE]" {
        return Ok(());
    }
    let payload: Value = serde_json::from_str(data)?;
    capture_response_id(&payload, response_id);
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(
        event_type,
        "response.output_text.delta"
            | "response.output_text.done"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.reasoning_summary_part.added"
            | "response.reasoning_summary_part.done"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_text.delta"
            | "response.reasoning_text.done"
            | "response.custom_tool_call_input.delta"
            | "response.custom_tool_call_input.done"
            | "response.function_call_arguments.delta"
            | "response.function_call_arguments.done"
    ) {
        events.push(ProviderStreamEvent::ResponsesOutputDelta {
            event: payload.clone(),
        });
    }
    match event_type {
        "error" => {
            return Err(anyhow::Error::new(upstream_error::error(
                payload.get("error"),
                "Responses stream error",
                None,
                None,
            )));
        }
        "response.created" => {
            if let Some(id) = payload
                .get("response")
                .and_then(|response| response.get("id"))
            {
                *response_id = id.clone();
            }
        }
        "response.output_text.delta" => {
            if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                text.push_str(delta);
                events.push(ProviderStreamEvent::TextDelta {
                    delta: delta.to_string(),
                });
            }
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
            if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                events.push(ProviderStreamEvent::ReasoningDelta {
                    delta: delta.to_string(),
                });
            }
        }
        "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
            let call_id = payload
                .get("item_id")
                .or_else(|| payload.get("call_id"))
                .map(value_to_string)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "tool_call_1".to_string());
            events.push(ProviderStreamEvent::ToolCallDelta {
                call_id,
                delta: payload.get("delta").cloned().unwrap_or(Value::Null),
            });
        }
        "response.output_item.added" => {
            tool_calls.upsert_from_added_item(payload.get("item"));
            if let Some(event) =
                typed_response_output_item(&payload, ProviderOutputItemPhase::Added)?
            {
                events.push(event);
            }
        }
        "response.function_call_arguments.done" => {
            tool_calls.observe_namespace(&payload);
            if let Some(call) = provider_tool_call_from_function_call_arguments_done(
                &payload,
                tool_calls,
                ResponseToolCallKind::Function,
            ) {
                tool_calls.upsert(call, response_item_id_from_payload(&payload));
            }
        }
        "response.custom_tool_call_input.done" => {
            if let Some(call) = provider_tool_call_from_function_call_arguments_done(
                &payload,
                tool_calls,
                ResponseToolCallKind::Custom,
            ) {
                tool_calls.upsert(call, response_item_id_from_payload(&payload));
            }
        }
        "response.output_item.done" => {
            tool_calls.upsert_from_item(payload.get("item"));
            if let Some(mut event) =
                typed_response_output_item(&payload, ProviderOutputItemPhase::Done)?
            {
                if let ProviderStreamEvent::OutputItem {
                    output_index, item, ..
                } = &mut event
                {
                    tool_calls.restore_namespace(item);
                    tool_calls.done_output_indices.insert(*output_index);
                }
                events.push(event);
            }
            if text.is_empty() {
                if let Some(item_text) = response_item_text(payload.get("item")) {
                    text.push_str(&item_text);
                }
            }
        }
        "response.failed" => {
            return Err(anyhow::Error::new(upstream_error::failed(
                payload.get("response"),
            )));
        }
        "response.incomplete" | "response.completed" | "response.done" => {
            process_terminal_response_event(
                &payload,
                text,
                tool_calls,
                usage,
                finish_reason,
                response_id,
            )?;
            // A completed response is authoritative even when upstream omitted per-item
            // done frames. Incomplete/failed responses cannot complete unfinished tools.
            if let Some(items) = completed_native_output(&payload) {
                for (output_index, mut item) in items.into_iter().enumerate() {
                    tool_calls.restore_namespace(&mut item);
                    let input_field = match item["type"].as_str() {
                        Some("function_call") => "arguments",
                        Some("custom_tool_call") => "input",
                        _ => continue,
                    };
                    if item
                        .get("status")
                        .is_none_or(|status| status == "completed")
                        && item[input_field].is_string()
                        && ["call_id", "name"].iter().all(|field| {
                            item[*field].as_str().is_some_and(|value| !value.is_empty())
                        })
                        && tool_calls.done_output_indices.insert(output_index)
                    {
                        events.push(ProviderStreamEvent::OutputItem {
                            phase: ProviderOutputItemPhase::Done,
                            output_index,
                            item,
                        });
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_native_output_event(event: &ProviderStreamEvent) -> bool {
    matches!(event, ProviderStreamEvent::ResponsesOutputDelta { .. })
        || matches!(event, ProviderStreamEvent::OutputItem { item, .. }
        if matches!(item.get("type").and_then(Value::as_str), Some("message" | "reasoning" | "function_call" | "custom_tool_call")))
}

fn typed_response_output_item(
    payload: &Value,
    phase: ProviderOutputItemPhase,
) -> Result<Option<ProviderStreamEvent>> {
    let Some(item) = payload.get("item") else {
        return Ok(None);
    };
    if !matches!(
        item.get("type").and_then(Value::as_str),
        Some(
            "message"
                | "reasoning"
                | "function_call"
                | "custom_tool_call"
                | "tool_search_call"
                | "tool_search_output"
                | "additional_tools"
                | "file_search_call"
                | "program"
                | "shell_call"
                | "mcp_list_tools"
                | "mcp_call"
                | "mcp_approval_request"
        )
    ) {
        return Ok(None);
    }
    let output_index = payload
        .get("output_index")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| anyhow!("typed Responses output item omitted output_index"))?;
    Ok(Some(ProviderStreamEvent::OutputItem {
        phase,
        output_index,
        item: item.clone(),
    }))
}

fn capture_response_id(payload: &Value, response_id: &mut Value) {
    if !response_id.is_null() {
        return;
    }
    if let Some(id) = payload
        .get("response_id")
        .or_else(|| payload.get("item").and_then(|item| item.get("response_id")))
        .or_else(|| {
            payload
                .get("response")
                .and_then(|response| response.get("id"))
        })
    {
        *response_id = id.clone();
    }
}

fn process_terminal_response_event(
    payload: &Value,
    text: &mut String,
    tool_calls: &mut ResponseToolCalls,
    usage: &mut ProviderUsage,
    finish_reason: &mut ProviderFinishReason,
    response_id: &mut Value,
) -> Result<()> {
    let Some(response) = payload.get("response") else {
        return Ok(());
    };
    if let Some(status) = response.get("status").and_then(Value::as_str) {
        match status {
            "failed" => return Err(anyhow::Error::new(upstream_error::failed(Some(response)))),
            "cancelled" => bail!("response.cancelled"),
            _ => {}
        }
    }
    let incomplete_reason = if payload.get("type").and_then(Value::as_str)
        == Some("response.incomplete")
        || response.get("status").and_then(Value::as_str) == Some("incomplete")
    {
        Some(
            match response
                .pointer("/incomplete_details/reason")
                .and_then(Value::as_str)
            {
                Some("max_output_tokens") => ProviderFinishReason::Length,
                Some("content_filter") => ProviderFinishReason::ContentFilter,
                _ => bail!("{}", response_incomplete_message(Some(response))),
            },
        )
    } else {
        None
    };
    if let Some(id) = response.get("id") {
        *response_id = id.clone();
    }
    *usage = normalize_usage(response.get("usage").unwrap_or(&Value::Null));
    if let Some(items) = response.get("output").and_then(Value::as_array) {
        for item in items {
            tool_calls.upsert_from_item(Some(item));
        }
    }
    if text.is_empty() {
        if let Some(output_text) = response
            .get("output")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| response_item_text(Some(item)))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .filter(|value| !value.is_empty())
        {
            text.push_str(&output_text);
        }
    }
    *finish_reason = incomplete_reason.unwrap_or_else(|| {
        if tool_calls.is_empty() {
            ProviderFinishReason::Stop
        } else {
            ProviderFinishReason::ToolCall
        }
    });
    Ok(())
}

fn response_incomplete_message(response: Option<&Value>) -> String {
    let reason = response
        .and_then(|value| value.get("incomplete_details"))
        .and_then(|value| value.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    format!("response.incomplete: {reason}")
}

fn upsert_tool_call(tool_calls: &mut Vec<ProviderToolCall>, call: ProviderToolCall) {
    if let Some(existing) = tool_calls
        .iter_mut()
        .find(|existing| existing.id == call.id)
    {
        let previous = std::mem::replace(existing, call);
        merge_tool_call_fields(existing, previous);
    } else {
        tool_calls.push(call);
    }
}

fn provider_tool_call_from_response_item(item: Option<&Value>) -> Option<ProviderToolCall> {
    let item = item?;
    let item_type = item.get("type").and_then(Value::as_str)?;
    let arguments = match item_type {
        "function_call" => item
            .get("arguments")
            .and_then(Value::as_str)
            .and_then(|value| serde_json::from_str::<Value>(value).ok())
            .unwrap_or_else(|| json!({})),
        "custom_tool_call" => item
            .get("input")
            .cloned()
            .map(normalize_custom_tool_input)
            .unwrap_or_else(|| json!({})),
        _ => return None,
    };
    Some(ProviderToolCall {
        namespace: item
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::to_owned),
        id: item
            .get("call_id")
            .or_else(|| item.get("id"))
            .map(value_to_string)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "tool_call_1".to_string()),
        name: item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown_tool")
            .to_string(),
        arguments,
    })
}

fn response_item_id(item: Option<&Value>) -> Option<String> {
    item.and_then(|item| item.get("id"))
        .map(value_to_string)
        .filter(|value| !value.is_empty())
}

fn response_item_id_from_payload(payload: &Value) -> Option<String> {
    payload
        .get("item_id")
        .map(value_to_string)
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseToolCallKind {
    Function,
    Custom,
}

fn provider_tool_call_from_function_call_arguments_done(
    payload: &Value,
    tool_calls: &ResponseToolCalls,
    kind: ResponseToolCallKind,
) -> Option<ProviderToolCall> {
    let call_id = payload
        .get("call_id")
        .map(value_to_string)
        .filter(|value| !value.is_empty());
    let item_id = response_item_id_from_payload(payload);
    let id = call_id
        .clone()
        .or_else(|| {
            item_id
                .as_deref()
                .and_then(|id| tool_calls.call_id_for_item_id(id))
                .map(ToOwned::to_owned)
        })
        .or_else(|| item_id.clone())?;
    let existing = tool_calls.find_by_id_or_item_id(&id);
    let name = payload
        .get("name")
        .or_else(|| payload.get("item").and_then(|item| item.get("name")))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            existing
                .filter(|call| call.name != "unknown_tool")
                .map(|call| call.name.clone())
        });
    let name = name?;
    let arguments = match kind {
        ResponseToolCallKind::Function => payload
            .get("arguments")
            .map(function_call_arguments_value)
            .or_else(|| existing.map(|call| call.arguments.clone()))
            .unwrap_or_else(|| json!({})),
        ResponseToolCallKind::Custom => payload
            .get("input")
            .cloned()
            .map(normalize_custom_tool_input)
            .or_else(|| existing.map(|call| call.arguments.clone()))
            .unwrap_or_else(|| json!({})),
    };

    Some(ProviderToolCall {
        namespace: payload
            .get("namespace")
            .or_else(|| payload.get("item")?.get("namespace"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| existing.and_then(|call| call.namespace.clone())),
        id,
        name,
        arguments,
    })
}

fn function_call_arguments_value(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!({})),
        Value::Null => json!({}),
        other => other.clone(),
    }
}

fn normalize_custom_tool_input(input: Value) -> Value {
    match input {
        Value::String(text) => {
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "input": text }))
        }
        Value::Null => json!({}),
        other => other,
    }
}

fn response_item_text(item: Option<&Value>) -> Option<String> {
    let item = item?;
    if item.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }
    let content = item.get("content")?.as_array()?;
    let text = content
        .iter()
        .filter_map(|part| {
            if part.get("type").and_then(Value::as_str) != Some("output_text") {
                return None;
            }
            part.get("text").and_then(Value::as_str)
        })
        .collect::<Vec<_>>()
        .join("");
    (!text.is_empty()).then_some(text)
}

fn normalize_usage(raw: &Value) -> ProviderUsage {
    ProviderUsage {
        input_tokens: raw.get("input_tokens").and_then(Value::as_u64),
        output_tokens: raw.get("output_tokens").and_then(Value::as_u64),
        total_tokens: raw.get("total_tokens").and_then(Value::as_u64),
        reasoning_tokens: raw
            .get("output_tokens_details")
            .and_then(|value| value.get("reasoning_tokens"))
            .and_then(Value::as_u64),
        cache_read_tokens: raw
            .get("input_tokens_details")
            .and_then(|value| value.get("cached_tokens"))
            .and_then(Value::as_u64),
        // https://developers.openai.com/api/docs/guides/prompt-caching
        cache_write_tokens: raw
            .get("input_tokens_details")
            .and_then(|value| value.get("cache_write_tokens"))
            .and_then(Value::as_u64),
        input_cache_miss_tokens: None,
        cache_write_by_ttl_seconds: None,
    }
}

fn emit_new_events<F>(events: &[ProviderStreamEvent], on_event: &mut F) -> Result<()>
where
    F: FnMut(&ProviderStreamEvent) -> Result<()>,
{
    for event in events {
        on_event(event)?;
    }
    Ok(())
}

fn count_tokens_result(input: Value) -> Value {
    let mut generate_input = input.clone();
    if let Some(object) = generate_input.as_object_mut() {
        object.insert(
            "operation".to_string(),
            Value::String("generate".to_string()),
        );
        object.remove("profile");
        if let Some(Value::Array(capabilities)) = object.get_mut("required_capabilities") {
            capabilities.retain(|capability| capability.as_str() != Some("count_tokens"));
        }
    }
    let wire_body = serde_json::from_value::<ProviderInvocationInput>(generate_input)
        .ok()
        .and_then(|input| {
            build_openai_generate_request(&input)
                .ok()
                .map(|request| request.body)
        })
        .unwrap_or_else(|| count_tokens_fallback_body(&input));
    count_tokens::provider_estimate(wire_body)
}

fn count_tokens_fallback_body(input: &Value) -> Value {
    let mut body = Map::new();
    for key in ["model", "messages", "system", "tools", "response_format"] {
        if let Some(value) = input.get(key) {
            body.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(body)
}

#[cfg(test)]
#[path = "_tests/chat_tool_calls.rs"]
mod chat_tool_calls_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
        thread,
        time::Duration,
    };
    use tokio_tungstenite::tungstenite::{
        accept_hdr_with_config,
        handshake::server::{
            Request as ServerHandshakeRequest, Response as ServerHandshakeResponse,
        },
    };

    #[test]
    fn reasoning_intent_yields_one_effort_on_the_wire() {
        let mut input = ProviderInvocationInput::default();
        input.model = "example".into();
        input.protocol = "openai_responses".into();
        input.model_parameters.insert(
            "reasoning".into(),
            json!({"mode":"adaptive", "effort":"low", "budget_tokens":512}),
        );
        input
            .model_parameters
            .insert("reasoning_effort".into(), json!("high"));
        let wire = build_responses_body(&input).unwrap();
        assert_eq!(wire["reasoning"]["effort"], "high");
        assert!(!(wire.get("reasoning").is_some() && wire.get("reasoning_effort").is_some()));
    }

    #[test]
    fn full_url_requires_explicit_base_url() {
        let mut input = json!({"full_url": true, "api_key": "fixture"});
        assert!(normalize_provider_config(&input).is_err());
        input["base_url"] = json!("  ");
        assert!(normalize_provider_config(&input).is_err());
    }

    #[test]
    fn legacy_base_appends_path_before_query() {
        let config = normalize_provider_config(&json!({
            "base_url": "https://example.test/v1/?route=a/", "api_key": "fixture"
        }))
        .unwrap();
        assert_eq!(
            build_inference_url(
                &config,
                "/chat/completions",
                &RestoredProtocolContext::default()
            )
            .unwrap()
            .as_str(),
            "https://example.test/v1/chat/completions?route=a/"
        );
    }

    #[test]
    fn full_url_is_inference_only() {
        let endpoint = "https://example.test/v1/responses?route=a%2Fb&route=c";
        let config = normalize_provider_config(&json!({
            "base_url": endpoint, "full_url": true, "api_key": "fixture"
        }))
        .unwrap();
        let context = RestoredProtocolContext::default();
        assert_eq!(
            build_websocket_url(&config, &context).unwrap().as_str(),
            "wss://example.test/v1/responses?route=a%2Fb&route=c"
        );
        for path in ["/responses", "/chat/completions"] {
            assert_eq!(
                build_inference_url(&config, path, &context)
                    .unwrap()
                    .as_str(),
                endpoint
            );
        }
        for path in ["/models", "/responses", "/responses/compact"] {
            assert_eq!(
                build_url_with_protocol_context(&config, path, &context).unwrap(),
                format!("https://example.test/v1{path}")
            );
        }
    }

    #[test]
    fn wp_r3_foreign_context_receipt_is_bounded_and_contains_no_raw_values() {
        let envelope = ProtocolContextEnvelope {
            source_protocol: "anthropic_messages".to_string(),
            body: BTreeMap::from([("raw-canary".to_string(), json!("must-not-leak"))]),
            ..ProtocolContextEnvelope::default()
        };
        let mut metadata = json!({ "provider": "openai" });
        attach_foreign_protocol_context_decision(&mut metadata, Some(&envelope)).unwrap();
        assert_eq!(
            metadata["provider_request_translation"]["decisions"],
            json!(["omitted_foreign_protocol_context"])
        );
        assert!(!metadata.to_string().contains("raw-canary"));
        assert!(!metadata.to_string().contains("must-not-leak"));
        assert!(metadata.to_string().len() <= 512);
    }

    #[test]
    fn issue_1743_manifest_declares_output_and_continuation_without_history_input() {
        let manifest = include_str!("../manifest.yaml");

        assert!(manifest.contains("- reasoning_output_supported"));
        assert!(manifest.contains("- native_continuation_supported"));
        assert!(!manifest.contains("- reasoning_history_input_supported"));
    }

    #[test]
    fn issue_1743_provider_capabilities_deserialize_frozen_reasoning_schema() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "required_capabilities": [
                "reasoning_output_supported",
                "reasoning_history_input_supported",
                "native_continuation_supported",
                "message_blocks.reasoning_history.v1",
                "message_blocks.redacted_reasoning_history.v1"
            ]
        }))
        .expect("the provider must accept every frozen reasoning capability spelling");

        assert!(input
            .required_capabilities
            .contains(&ProviderInvocationCapability::ReasoningOutputSupported));
        assert!(input
            .required_capabilities
            .contains(&ProviderInvocationCapability::ReasoningHistoryInputSupported));
        assert!(input
            .required_capabilities
            .contains(&ProviderInvocationCapability::NativeContinuationSupported));
    }

    #[test]
    fn issue_1743_host_projected_reasoning_omission_preserves_visible_assistant_text() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "messages": [{
                "role": "assistant",
                "content": "visible answer",
                "content_blocks": [
                    {"type": "text", "text": "visible answer"}
                ]
            }]
        }))
        .expect("host-projected invocation should deserialize");

        let request = build_openai_generate_request(&input)
            .expect("visible assistant text should remain a valid Responses input");

        assert_eq!(request.body["input"][0]["content"], "visible answer");
        assert!(request.translation_decisions.is_empty());
    }

    #[test]
    fn issue_1743_openai_lowering_omits_raw_signed_and_redacted_reasoning() {
        const RAW: &str = "raw-reasoning-canary";
        const SIGNED: &str = "signed-reasoning-canary";
        const SIGNATURE: &str = "reasoning-signature-canary";
        const REDACTED: &str = "redacted-reasoning-canary";
        for protocol in ["openai_chat", "openai_responses"] {
            let input: ProviderInvocationInput = serde_json::from_value(json!({
                "contract_version": "1flowbase.provider/v2",
                "provider_instance_id": "provider-openai",
                "provider_code": "openai",
                "protocol": protocol,
                "model": "gpt-5.4-mini",
                "messages": [{
                    "role": "assistant",
                    "content": "visible answer",
                    "content_blocks": [
                        {"type": "reasoning", "text": RAW},
                        {"type": "reasoning", "text": SIGNED, "signature": SIGNATURE},
                        {"type": "reasoning_redacted", "data": REDACTED},
                        {"type": "text", "text": "visible answer"}
                    ]
                }]
            }))
            .expect("provider-bound canonical invocation should deserialize");

            let request = build_openai_generate_request(&input)
                .expect("OpenAI lowering should retain only visible content");
            let wire = request.body.to_string();

            assert!(wire.contains("visible answer"), "protocol={protocol}");
            for secret in [RAW, SIGNED, SIGNATURE, REDACTED] {
                assert!(!wire.contains(secret), "protocol={protocol}");
            }
            assert_eq!(
                request.translation_decisions,
                vec!["omitted_reasoning_history"],
                "protocol={protocol}"
            );
        }
    }

    #[test]
    fn issue_1743_non_assistant_reasoning_with_visible_text_fails_closed_on_all_wires() {
        for protocol in ["openai_chat", "openai_responses"] {
            for role in ["user", "system", "tool"] {
                for block_type in ["reasoning", "reasoning_redacted"] {
                    let input: ProviderInvocationInput = serde_json::from_value(json!({
                        "contract_version": "1flowbase.provider/v2",
                        "provider_instance_id": "provider-openai",
                        "provider_code": "openai",
                        "protocol": protocol,
                        "model": "gpt-5.4-mini",
                        "messages": [
                            {"role": "user", "content": "first message"},
                            {
                                "role": role,
                                "content": "visible answer",
                                "tool_call_id": (role == "tool").then_some("call_1"),
                                "content_blocks": [
                                    {"type": block_type, "text": "must-not-be-omitted"},
                                    {"type": "text", "text": "visible answer"}
                                ]
                            }
                        ]
                    }))
                    .expect("non-assistant reasoning fixture should deserialize");

                    let error = build_openai_generate_request(&input)
                        .expect_err("non-assistant reasoning must never be omitted");
                    let message = error.to_string();

                    assert!(message.contains("non-assistant message"));
                    assert!(message.contains("messages[1]"));
                }
            }
        }
    }

    #[test]
    fn issue_1743_reasoning_only_assistant_input_fails_closed() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "messages": [{
                "role": "assistant",
                "content": "must-not-be-disguised-as-visible-text",
                "content_blocks": [
                    {"type": "reasoning", "text": "reasoning-only-canary"}
                ]
            }]
        }))
        .expect("bypassed provider invocation should deserialize before lowering");

        let error = build_openai_generate_request(&input)
            .expect_err("reasoning-only assistant input must not become empty OpenAI input");

        assert!(error
            .to_string()
            .contains("reasoning-only assistant message"));
    }

    #[test]
    fn issue_1743_native_continuation_keeps_previous_response_id() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "previous_response_id": "resp_previous",
            "required_capabilities": ["native_continuation_supported"],
            "messages": [{"role": "user", "content": "continue"}]
        }))
        .expect("native continuation capability should deserialize");

        let body = build_responses_body(&input).expect("native continuation should render");

        assert_eq!(body["previous_response_id"], "resp_previous");
    }

    #[test]
    fn issue_1743_translation_decisions_share_the_existing_receipt() {
        let envelope = ProtocolContextEnvelope {
            source_protocol: "anthropic_messages".to_string(),
            ..ProtocolContextEnvelope::default()
        };
        let mut metadata = json!({"provider": "openai"});

        append_request_translation_decisions(&mut metadata, ["omitted_reasoning_history"]).unwrap();
        attach_foreign_protocol_context_decision(&mut metadata, Some(&envelope)).unwrap();

        assert_eq!(
            metadata["provider_request_translation"]["decisions"],
            json!([
                "omitted_reasoning_history",
                "omitted_foreign_protocol_context"
            ])
        );
    }

    #[tokio::test]
    async fn ac_005_validate_redacts_configured_proxy_url() {
        let proxy_url = "http://proxy-user:proxy-pass@127.0.0.1:8080";
        let response = handle_request(ProviderStdioRequest {
            method: "validate".to_string(),
            input: json!({
                "api_key": "provider-secret",
                "validate_model": false,
                "proxy_url": proxy_url
            }),
        })
        .await
        .unwrap();

        assert!(response.ok);
        assert_eq!(response.result["sanitized"]["proxy_url"], "***");
        assert!(!response.result.to_string().contains(proxy_url));
    }

    fn read_http_request_with_body(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("request read timeout");
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream
                .read(&mut buffer)
                .expect("request should be readable");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':').and_then(|(name, value)| {
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                })
                .unwrap_or(0);
            if request.len() >= header_end + 4 + content_length {
                break;
            }
        }
        String::from_utf8(request).expect("request should be utf8")
    }

    fn start_generate_sse_server() -> (String, mpsc::Receiver<String>) {
        start_generate_sse_server_with_body(concat!(
            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_generate\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2},\"output\":[]}}\n\n"
        ))
    }

    fn start_generate_sse_server_with_body(
        body: impl Into<String>,
    ) -> (String, mpsc::Receiver<String>) {
        start_generate_http_server("200 OK", "text/event-stream", body, None)
    }

    fn start_generate_http_server(
        status: &str,
        content_type: &str,
        body: impl Into<String>,
        declared_content_length: Option<usize>,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("generate listener should bind");
        let base_url = format!("http://{}", listener.local_addr().expect("listener addr"));
        let (request_tx, request_rx) = mpsc::channel();
        let status = status.to_string();
        let content_type = content_type.to_string();
        let body = body.into();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("generate request should connect");
            let request = read_http_request_with_body(&mut stream);
            let _ = request_tx.send(request);
            let content_length = declared_content_length.unwrap_or(body.len());
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {content_length}\r\nconnection: close\r\n\r\n{}",
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("generate response should be writable");
        });

        (base_url, request_rx)
    }

    fn start_counted_http_failure(
        status: &str,
        content_type: &str,
        body: &str,
        declared_length: Option<usize>,
    ) -> (String, thread::JoinHandle<TcpListener>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let status = status.to_owned();
        let content_type = content_type.to_owned();
        let body = body.to_owned();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_http_request_with_body(&mut stream);
            assert!(request.starts_with("POST /responses HTTP/1.1"));
            write!(stream, "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", declared_length.unwrap_or(body.len()), body).unwrap();
            listener.set_nonblocking(true).unwrap();
            listener
        });
        (base, server)
    }

    enum HttpFailureFixture {
        PostCommitEof,
        PreCommitUntyped,
    }

    fn assert_single_safe_http_failure(
        error: &anyhow::Error,
        server: thread::JoinHandle<TcpListener>,
        fixture: HttpFailureFixture,
    ) {
        let (message, commit_level, kind, category) = match fixture {
            HttpFailureFixture::PostCommitEof => (
                "websocket disconnected before response.completed",
                "terminal",
                "http_eof",
                "transport_disconnected",
            ),
            HttpFailureFixture::PreCommitUntyped => (
                "provider failure; unclassified details redacted",
                "terminal",
                "provider_untyped",
                "unclassified",
            ),
        };
        let typed = error
            .downcast_ref::<ProviderRuntimeError>()
            .expect("recovery diagnostics require a canonical typed boundary");
        assert_eq!(
            typed.kind,
            ProviderRuntimeErrorKind::ProviderTransportUnavailable
        );
        assert_eq!(typed.message, message);
        let details = typed.provider_details.as_ref().unwrap();
        let receipt = &details[recovery::RECOVERY_RECEIPT_METADATA_KEY];
        assert_eq!(receipt["transport"], "provider_http");
        assert_eq!(receipt["attempt"], 0);
        assert_eq!(receipt["commit_level"], commit_level);
        assert_eq!(receipt["disposition"], "terminal_interruption");
        let diagnostics = &details[recovery_diagnostics::KEY];
        assert_eq!(diagnostics["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(diagnostics["first_failure"], diagnostics["last_failure"]);
        assert_eq!(diagnostics["first_failure"]["kind"], kind);
        assert_eq!(diagnostics["first_failure"]["consumed_attempts"], 1);
        assert_eq!(diagnostics["first_failure"]["reason_category"], category);
        assert!(diagnostics["first_failure"]["socket_incarnation"].is_null());
        let serialized = serde_json::to_string(typed).unwrap();
        assert!(!serialized.contains("wire-secret"));
        assert!(!serialized.contains("transport-fixture-secret"));
        let listener = server.join().unwrap();
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "terminal HTTP failure must not perform another request with remaining budget"
        );
    }

    fn start_chunked_sse_server(chunks: Vec<Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("SSE listener should bind");
        let address = format!("http://{}", listener.local_addr().expect("listener addr"));

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("SSE request should connect");
            let _ = read_http_request_with_body(&mut stream);
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n",
                )
                .expect("SSE response headers should be writable");
            for chunk in chunks {
                write!(stream, "{:x}\r\n", chunk.len()).expect("chunk size should be writable");
                stream
                    .write_all(&chunk)
                    .expect("chunk payload should be writable");
                stream
                    .write_all(b"\r\n")
                    .expect("chunk trailer should be writable");
                stream.flush().expect("chunk should flush");
            }
            stream
                .write_all(b"0\r\n\r\n")
                .expect("terminating chunk should be writable");
        });

        address
    }

    fn split_chinese_and_emoji_tcp_chunks(body: &str) -> Vec<Vec<u8>> {
        let bytes = body.as_bytes();
        let chinese = body
            .find('中')
            .expect("fixture should contain Chinese text");
        let emoji = body.find('🙂').expect("fixture should contain emoji");
        vec![
            bytes[..chinese + 1].to_vec(),
            bytes[chinese + 1..emoji + 2].to_vec(),
            bytes[emoji + 2..].to_vec(),
        ]
    }

    fn start_compact_json_server(
        status: &str,
        response_body: Value,
    ) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("compact listener should bind");
        let base_url = format!("http://{}", listener.local_addr().expect("listener addr"));
        let (request_tx, request_rx) = mpsc::channel();
        let status = status.to_string();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("compact request should connect");
            let request = read_http_request_with_body(&mut stream);
            request_tx
                .send(request)
                .expect("compact request should be captured");
            let body = response_body.to_string();
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("compact response should be writable");
        });

        (base_url, request_rx)
    }

    #[allow(clippy::result_large_err)]
    fn start_websocket_connect_proxy() -> (String, mpsc::Receiver<String>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("proxy listener should bind");
        let proxy_url = format!(
            "http://{}",
            listener.local_addr().expect("proxy listener addr")
        );
        let (request_tx, request_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener
                .accept()
                .expect("websocket should connect to proxy");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("proxy read timeout");

            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let read = stream
                    .read(&mut chunk)
                    .expect("CONNECT request should be readable");
                if read == 0 {
                    panic!("proxy connection closed before CONNECT request");
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }

            let connect_request =
                String::from_utf8(buffer).expect("CONNECT request should be utf8");
            request_tx
                .send(connect_request)
                .expect("CONNECT request should be observed");
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .expect("CONNECT response should be writable");

            let _websocket = accept_hdr_with_config(
                stream,
                |_request: &ServerHandshakeRequest, mut response: ServerHandshakeResponse| {
                    response
                        .headers_mut()
                        .insert("x-codex-turn-state", "proxy-turn".parse().unwrap());
                    Ok(response)
                },
                Some(Default::default()),
            )
            .expect("websocket handshake should succeed through proxy");
        });

        (proxy_url, request_rx, handle)
    }

    #[tokio::test]
    async fn openai_chat_sse_preserves_chinese_and_emoji_split_across_tcp_chunks() {
        let body = concat!(
            ": keepalive\r\n",
            "event: message\r\n",
            "data: {\"id\":\"chatcmpl_split\",\"choices\":[{\"delta\":{\"content\":\"中文🙂\"},\"finish_reason\":null}]}\r\n\r\n",
            "data: {\"id\":\"chatcmpl_split\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1,\"total_tokens\":2}}\r\n\r\n",
            "data: [DONE]\r\n\r\n"
        );
        let response = reqwest::get(start_chunked_sse_server(
            split_chinese_and_emoji_tcp_chunks(body),
        ))
        .await
        .unwrap();
        let mut events = Vec::new();

        let envelope =
            read_chat_streaming_response(response, "gpt-5.4".to_string(), &mut |event| {
                events.push(event.clone());
                Ok(())
            })
            .await
            .unwrap();

        assert_eq!(envelope.result.final_content.as_deref(), Some("中文🙂"));
        assert!(events.contains(&ProviderStreamEvent::TextDelta {
            delta: "中文🙂".to_string(),
        }));
    }

    #[tokio::test]
    async fn openai_responses_sse_preserves_chinese_and_emoji_split_across_tcp_chunks() {
        let body = concat!(
            ": keepalive\r\n",
            "event: response.output_text.delta\r\n",
            "data: {\"type\":\"response.output_text.delta\",\"response_id\":\"resp_split\",\"delta\":\"中文🙂\"}\r\n\r\n",
            "event: response.completed\r\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_split\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":1,\"total_tokens\":2}}}\r\n\r\n"
        );
        let response = reqwest::get(start_chunked_sse_server(
            split_chinese_and_emoji_tcp_chunks(body),
        ))
        .await
        .unwrap();
        let mut events = Vec::new();

        let envelope = read_streaming_response(
            response,
            "gpt-5.4".to_string(),
            &mut |event| {
                events.push(event.clone());
                Ok(())
            },
            false,
        )
        .await
        .unwrap();

        assert_eq!(envelope.result.final_content.as_deref(), Some("中文🙂"));
        assert!(events.contains(&ProviderStreamEvent::TextDelta {
            delta: "中文🙂".to_string(),
        }));
    }

    #[tokio::test]
    async fn openai_chat_sse_rejects_invalid_utf8_without_replacing_or_finishing() {
        let mut invalid_event = b"data: ".to_vec();
        invalid_event.extend([0xf0, 0x9f]);
        let response = reqwest::get(start_chunked_sse_server(vec![
            b"data: {\"id\":\"chatcmpl_utf8\",\"choices\":[{\"delta\":{\"content\":\"before\"},\"finish_reason\":null}]}\r\n\r\n".to_vec(),
            invalid_event,
        ]))
        .await
        .unwrap();
        let mut events = Vec::new();

        let error = read_chat_streaming_response(response, "gpt-5.4".to_string(), &mut |event| {
            events.push(event.clone());
            Ok(())
        })
        .await
        .expect_err("invalid UTF-8 must fail the Chat Completions SSE stream");

        assert!(error.to_string().to_ascii_lowercase().contains("utf8"));
        assert!(events.contains(&ProviderStreamEvent::TextDelta {
            delta: "before".to_string(),
        }));
        assert!(!events
            .iter()
            .any(|event| matches!(event, ProviderStreamEvent::Finish { .. })));
    }

    #[tokio::test]
    async fn openai_responses_sse_rejects_invalid_utf8_without_replacing_or_finishing() {
        let mut invalid_event = b"data: ".to_vec();
        invalid_event.extend([0xf0, 0x9f]);
        let response = reqwest::get(start_chunked_sse_server(vec![
            b"data: {\"type\":\"response.output_text.delta\",\"response_id\":\"resp_utf8\",\"delta\":\"before\"}\r\n\r\n".to_vec(),
            invalid_event,
        ]))
        .await
        .unwrap();
        let mut events = Vec::new();

        let error = read_streaming_response(
            response,
            "gpt-5.4".to_string(),
            &mut |event| {
                events.push(event.clone());
                Ok(())
            },
            false,
        )
        .await
        .expect_err("invalid UTF-8 must fail the Responses SSE stream");

        assert!(error.to_string().to_ascii_lowercase().contains("utf8"));
        assert!(events.contains(&ProviderStreamEvent::TextDelta {
            delta: "before".to_string(),
        }));
        assert!(!events
            .iter()
            .any(|event| matches!(event, ProviderStreamEvent::Finish { .. })));
    }

    #[test]
    fn wp_d3a_unknown_json_plain_html_and_whitespace_error_bodies_remain_exact() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        headers.insert(
            HeaderName::from_static("x-request-id"),
            HeaderValue::from_static("req_plain"),
        );
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer sk-secret"));
        headers.insert(
            HeaderName::from_static("set-cookie"),
            HeaderValue::from_static("session=secret"),
        );
        for raw_body in [
            r#"{"future_error":{"shape":"unknown"}}"#,
            "plain upstream failure\nwith a trailing newline\n",
            "<html><body>future provider failure</body></html>",
            " \r\n\t leading and trailing whitespace \n ",
            " \r\n\t ",
        ] {
            let error = provider_upstream_error_from_parts(
                reqwest::StatusCode::BAD_REQUEST,
                &headers,
                raw_body.to_string(),
            );

            assert_eq!(error.kind, ProviderRuntimeErrorKind::ProviderUpstreamError);
            assert_eq!(error.message, raw_body);
            assert_eq!(error.provider_summary.as_deref(), Some(raw_body));
            assert_eq!(
                error.provider_details,
                Some(
                    json!({ "status": 400, "status_code":400, "raw_body":raw_body, "semantic_terminal":true, "request_id": "req_plain" })
                )
            );
            let encoded = serde_json::to_string(&error).unwrap();
            assert!(!encoded.contains("sk-secret"));
            assert!(!encoded.contains("session=secret"));
        }

        let empty = provider_upstream_error_from_parts(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            &headers,
            String::new(),
        );
        assert_eq!(empty.message, "HTTP 503 Service Unavailable");
        assert_eq!(
            empty.provider_summary.as_deref(),
            Some("HTTP 503 Service Unavailable")
        );
    }

    #[tokio::test]
    async fn wp_d3a_chat_and_responses_errors_enter_runtime_error_unchanged() {
        for (protocol, pathname, content_type, raw_body) in [
            (
                "openai_responses",
                "/responses",
                "application/problem+json",
                " \r\n{\"future_error\":{\"shape\":\"unknown\"}}\n ",
            ),
            (
                "openai_chat",
                "/chat/completions",
                "text/html",
                "<html><body>chat upstream failure</body></html>\n",
            ),
        ] {
            let (base_url, request_rx) =
                start_generate_http_server("400 Bad Request", content_type, raw_body, None);
            let input: ProviderInvocationInput = serde_json::from_value(json!({
                "contract_version": "1flowbase.provider/v2",
                "provider_instance_id": "provider-openai",
                "provider_code": "openai",
                "protocol": protocol,
                "model": "gpt-5.4-mini",
                "provider_config": {
                    "base_url": base_url,
                    "api_key": "error-fixture-secret",
                    "transport_mode": "http_sse"
                },
                "messages": [{ "role": "user", "content": "fixture" }],
                "required_capabilities": ["protocol_context"],
                "client_protocol_envelope": {
                    "source_protocol": protocol,
                    "query": {"fixture": ["one", "two"]},
                    "headers": {"x-client-name": ["wp-d3a"]},
                    "body": {"future_option": {"mode": "exact"}}
                }
            }))
            .expect("error fixture input should deserialize");

            let error = OpenAiProviderRuntime::default()
                .invoke_response(input)
                .await
                .expect_err("non-success upstream response should fail");
            let runtime_error = error
                .downcast_ref::<ProviderRuntimeError>()
                .expect("upstream response should remain a typed ProviderRuntimeError");

            assert_eq!(
                runtime_error.kind,
                ProviderRuntimeErrorKind::ProviderUpstreamError
            );
            assert_eq!(runtime_error.message, raw_body);
            assert_eq!(runtime_error.provider_summary.as_deref(), Some(raw_body));

            let request = request_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("error fixture should capture the request");
            let (request_head, request_body) = request
                .split_once("\r\n\r\n")
                .expect("captured request should contain headers and body");
            assert!(request_head
                .starts_with(&format!("POST {pathname}?fixture=one&fixture=two HTTP/1.1")));
            assert!(request_head
                .to_ascii_lowercase()
                .contains("x-client-name: wp-d3a"));
            let request_body: Value = serde_json::from_str(request_body)
                .expect("captured request body should remain JSON");
            assert_eq!(request_body["future_option"]["mode"], "exact");
        }
    }

    #[tokio::test]
    async fn wp_d3a_error_body_transport_failure_has_safe_canonical_evidence() {
        let raw_body = "truncated";
        let (base_url, server) = start_counted_http_failure(
            "502 Bad Gateway",
            "text/plain",
            raw_body,
            Some(raw_body.len() + 64),
        );
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "provider_config": {
                "base_url": base_url,
                "api_key": "transport-fixture-secret",
                "transport_mode": "http_sse"
            },
            "run_context":{"provider_recovery":{"policy":{"type":"semantic_mapped","budget":{"max_inner_attempts":3,"absolute_deadline_unix_ms":4102444800000_i64}},"transport_epoch":9,"initial_commit_level":"lifecycle_only"}},
            "messages": [{ "role": "user", "content": "fixture" }]
        }))
        .expect("transport failure fixture input should deserialize");

        let mut emitted = Vec::new();
        let error = OpenAiProviderRuntime::default()
            .invoke_response_with_event_sink(input, |event| {
                emitted.push(event.clone());
                Ok(())
            })
            .await
            .expect_err("truncated upstream body should remain a transport failure");

        assert!(
            emitted.is_empty(),
            "truncated error body must emit no semantic output or Finish"
        );
        assert_single_safe_http_failure(&error, server, HttpFailureFixture::PreCommitUntyped);
    }

    #[test]
    fn responses_body_maps_native_tool_calls_and_tool_results() {
        let input = ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            protocol: "openai_responses".to_string(),
            model: "gpt-5.1".to_string(),
            required_capabilities: BTreeSet::from([ProviderInvocationCapability::ProtocolContext]),
            client_protocol_envelope: Some(ProtocolContextEnvelope {
                source_protocol: "openai_responses".to_string(),
                ..Default::default()
            }),
            previous_response_id: Some("resp_previous".to_string()),
            messages: vec![
                ProviderMessage {
                    role: ProviderMessageRole::Assistant,
                    content: String::new(),
                    content_blocks: None,
                    name: None,
                    tool_call_id: None,
                    is_error: None,
                    tool_calls: Some(
                        json!([{ "id": "call_1", "name": "lookup", "arguments": { "query": "refund" }}]),
                    ),
                },
                ProviderMessage {
                    role: ProviderMessageRole::Tool,
                    content: "found".to_string(),
                    content_blocks: None,
                    name: None,
                    tool_call_id: Some("call_1".to_string()),
                    is_error: None,
                    tool_calls: None,
                },
            ],
            tools: vec![json!({
                "type": "function",
                "function": {
                    "name": "lookup",
                    "description": "Lookup docs",
                    "parameters": { "type": "object" },
                    "strict": true
                }
            })],
            model_parameters: BTreeMap::from([
                ("response_format".to_string(), json!("json_object")),
                ("reasoning_effort".to_string(), json!("xhigh")),
                ("tool_choice".to_string(), json!("required")),
                ("parallel_tool_calls".to_string(), json!(true)),
                (
                    "include".to_string(),
                    json!(["reasoning.encrypted_content"]),
                ),
                ("prompt_cache_key".to_string(), json!("thread_1")),
            ]),
            ..Default::default()
        };

        let body = build_responses_body(&input).unwrap();
        assert_eq!(body["model"], "gpt-5.1");
        assert_eq!(body["previous_response_id"], "resp_previous");
        assert_eq!(body["tools"][0]["name"], "lookup");
        assert_eq!(body["tools"][0]["strict"], true);
        assert_eq!(body["tool_choice"], "required");
        assert_eq!(body["reasoning"], json!({ "effort": "xhigh" }));
        assert_eq!(body["text"]["format"], json!({ "type": "json_object" }));
        assert_eq!(body["parallel_tool_calls"], true);
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        assert_eq!(body["prompt_cache_key"], "thread_1");
        assert_eq!(body["input"][0]["type"], "function_call");
        assert_eq!(body["input"][0]["call_id"], "call_1");
        assert_eq!(body["input"][0]["arguments"], r#"{"query":"refund"}"#);
        assert_eq!(body["input"][1]["type"], "function_call_output");
        assert_eq!(body["input"][1]["call_id"], "call_1");
    }

    #[test]
    fn d4_ac_016_native_responses_body_preserves_opaque_fields_and_overrides_route_model() {
        const SECRET: &str = "Bearer provider-native-secret";
        let input = ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            model: "gpt-5.4".to_string(),
            required_capabilities: BTreeSet::from([
                ProviderInvocationCapability::ResponsesNativePassthrough,
                ProviderInvocationCapability::ResponsesNativeOutputV1,
            ]),
            native_transport: Some(ProviderNativeTransport {
                protocol: "openai_responses".to_string(),
                wire_body: json!({
                    "model": "1flowbase",
                    "input": [{"type": "item_reference", "id": "item_1"}],
                    "tools": [{"type": "mcp", "authorization": SECRET}],
                    "future_extension": {"opaque": true},
                    "stream": false
                }),
                digest: "sha256:test".to_string(),
                size_bytes: 256,
            }),
            ..Default::default()
        };

        let body = build_responses_body(&input).expect("native body should render");
        assert_eq!(body["model"], "gpt-5.4");
        assert_eq!(body["input"][0]["id"], "item_1");
        assert_eq!(body["tools"][0]["authorization"], SECRET);
        assert_eq!(body["future_extension"]["opaque"], true);
        assert_eq!(body["stream"], true);
        assert!(!format!("{input:?}").contains(SECRET));
    }

    fn native_store_policy_input(
        policy: Value,
        client_store: Option<bool>,
    ) -> ProviderInvocationInput {
        let mut wire_body = json!({
            "model": "1flowbase",
            "input": [{"type": "message", "role": "user", "content": "inspect"}]
        });
        if let Some(store) = client_store {
            wire_body["store"] = Value::Bool(store);
        }
        ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            model: "gpt-5.6-terra".to_string(),
            model_parameters: BTreeMap::from([("store".to_string(), policy)]),
            required_capabilities: BTreeSet::from([
                ProviderInvocationCapability::ResponsesNativePassthrough,
                ProviderInvocationCapability::ResponsesNativeOutputV1,
            ]),
            native_transport: Some(ProviderNativeTransport {
                protocol: "openai_responses".to_string(),
                wire_body,
                digest: "sha256:store-policy".to_string(),
                size_bytes: 128,
            }),
            ..Default::default()
        }
    }

    fn semantic_store_policy_input(policy: Value) -> ProviderInvocationInput {
        ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            protocol: "openai_responses".to_string(),
            model: "gpt-5.6-terra".to_string(),
            model_parameters: BTreeMap::from([("store".to_string(), policy)]),
            ..Default::default()
        }
    }

    #[test]
    fn client_tool_round_keeps_the_same_native_policy_before_and_after_images() {
        let mut input = native_store_policy_input(json!("inherit"), None);
        for kind in ["function", "custom", "namespace"] {
            input.native_transport.as_mut().unwrap().wire_body["tools"] =
                json!([{"type":kind,"name":"inspect"}]);
            assert_eq!(
                build_responses_body(&input).unwrap()["truncation"],
                "disabled"
            );
        }
        input.native_transport.as_mut().unwrap().wire_body["tools"] =
            json!([{"type":"web_search"}]);
        assert!(build_responses_body(&input)
            .unwrap()
            .get("truncation")
            .is_none());
    }

    #[test]
    fn responses_tool_media_explicit_default_preserves_client_choice_and_input() {
        let mut input = native_store_policy_input(json!("inherit"), None);
        let result = json!([{"type":"function_call_output","call_id":"call_1","output":[
            {"type":"input_text","text":"read"},
            {"type":"input_image","image_url":"data:image/png;base64,aQ=="}
        ]}]);
        assert!(build_responses_body(&input)
            .unwrap()
            .get("truncation")
            .is_none());
        input.native_transport.as_mut().unwrap().wire_body["input"] = result.clone();
        let body = build_responses_body(&input).unwrap();
        assert_eq!(body["input"], result);
        assert_eq!(body["truncation"], "disabled");
        input.native_transport.as_mut().unwrap().wire_body["truncation"] = json!("auto");
        assert_eq!(build_responses_body(&input).unwrap()["truncation"], "auto");
        let body = &mut input.native_transport.as_mut().unwrap().wire_body;
        body.as_object_mut().unwrap().remove("truncation");
        body["input"][0]["output"] = json!("input_image");
        assert!(build_responses_body(&input)
            .unwrap()
            .get("truncation")
            .is_none());
    }

    #[test]
    fn responses_store_policy_inherit_preserves_client_presence_and_value() {
        let false_body =
            build_responses_body(&native_store_policy_input(json!("inherit"), Some(false)))
                .expect("inherit should preserve explicit client false");
        assert_eq!(false_body["store"], false);

        let omitted_body = build_responses_body(&native_store_policy_input(json!("inherit"), None))
            .expect("inherit should preserve client omission");
        assert!(omitted_body.get("store").is_none());
    }

    #[test]
    fn responses_store_policy_force_values_override_native_client_input() {
        let enabled = build_responses_body(&native_store_policy_input(
            json!("force_enabled"),
            Some(false),
        ))
        .expect("force enabled should render");
        assert_eq!(enabled["store"], true);

        let disabled = build_responses_body(&native_store_policy_input(
            json!("force_disabled"),
            Some(true),
        ))
        .expect("force disabled should render");
        assert_eq!(disabled["store"], false);
    }

    #[test]
    fn responses_store_policy_semantic_inherit_omits_store_and_force_values_render() {
        let inherited = build_responses_body(&semantic_store_policy_input(json!("inherit")))
            .expect("semantic inherit should render without an explicit store value");
        assert!(inherited.get("store").is_none());

        let enabled = build_responses_body(&semantic_store_policy_input(json!("force_enabled")))
            .expect("semantic force enabled should render");
        assert_eq!(enabled["store"], true);

        let disabled = build_responses_body(&semantic_store_policy_input(json!("force_disabled")))
            .expect("semantic force disabled should render");
        assert_eq!(disabled["store"], false);
    }

    #[test]
    fn responses_store_policy_accepts_legacy_boolean_and_rejects_unknown_values() {
        let legacy = build_responses_body(&native_store_policy_input(json!(false), Some(true)))
            .expect("legacy boolean should preserve released node behavior");
        assert_eq!(legacy["store"], false);

        let error = build_responses_body(&native_store_policy_input(json!("sometimes"), None))
            .expect_err("unknown store policy must fail before upstream invocation");
        assert!(error.to_string().contains("store policy"));
    }

    #[test]
    fn d5_ac_001_003_hosted_tool_requests_remain_opaque_in_native_responses_body() {
        let hosted_tools = json!([
            {"type": "web_search", "external_web_access": false, "search_context_size": "high"},
            {"type": "file_search", "vector_store_ids": ["vs_provider_owned"]},
            {"type": "code_interpreter", "container": {"type": "auto", "file_ids": ["file_provider_owned"]}},
            {"type": "image_generation", "quality": "high", "output_format": "png"},
            {"type": "tool_search", "execution": "server", "description": "discover tools"},
            {"type": "shell", "environment": {"type": "container_auto"}},
            {"type": "future_hosted_tool", "future": {"opaque": true}}
        ]);
        let input = ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            model: "gpt-5.4".to_string(),
            required_capabilities: BTreeSet::from([
                ProviderInvocationCapability::ResponsesNativePassthrough,
                ProviderInvocationCapability::ResponsesNativeOutputV1,
            ]),
            native_transport: Some(ProviderNativeTransport {
                protocol: "openai_responses".to_string(),
                wire_body: json!({
                    "model": "1flowbase",
                    "input": [{"type": "item_reference", "id": "item_provider_owned"}],
                    "tools": hosted_tools.clone(),
                    "tool_choice": {"type": "allowed_tools", "mode": "auto", "tools": hosted_tools},
                    "parallel_tool_calls": true
                }),
                digest: "sha256:hosted".to_string(),
                size_bytes: 1024,
            }),
            ..Default::default()
        };

        let body = build_responses_body(&input).expect("hosted request should remain opaque");
        assert_eq!(body["model"], "gpt-5.4");
        assert_eq!(body["tools"][0]["external_web_access"], false);
        assert_eq!(body["tools"][1]["vector_store_ids"][0], "vs_provider_owned");
        assert_eq!(
            body["tools"][2]["container"]["file_ids"][0],
            "file_provider_owned"
        );
        assert_eq!(body["tools"][3]["output_format"], "png");
        assert_eq!(body["tools"][4]["execution"], "server");
        assert_eq!(body["tools"][5]["environment"]["type"], "container_auto");
        assert_eq!(body["tools"][6]["future"]["opaque"], true);
        assert_eq!(body["tool_choice"]["type"], "allowed_tools");
        assert_eq!(body["parallel_tool_calls"], true);
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn d6_ac_001_mcp_definition_choice_and_approval_response_remain_opaque() {
        const AUTHORIZATION: &str = "Bearer mcp-wire-canary";
        let input = ProviderInvocationInput {
            contract_version: ProviderInvocationContractVersion::Current,
            model: "gpt-5.4".to_string(),
            previous_response_id: Some("resp_provider_owned".to_string()),
            required_capabilities: BTreeSet::from([
                ProviderInvocationCapability::ResponsesNativePassthrough,
                ProviderInvocationCapability::ResponsesNativeOutputV1,
            ]),
            native_transport: Some(ProviderNativeTransport {
                protocol: "openai_responses".to_string(),
                wire_body: json!({
                    "model": "1flowbase",
                    "previous_response_id": "resp_provider_owned",
                    "input": [{
                        "type": "mcp_approval_response",
                        "approval_request_id": "approval_provider_owned",
                        "approve": true,
                        "future_extension": {"opaque": true}
                    }],
                    "tools": [{
                        "type": "mcp",
                        "server_label": "orders",
                        "server_url": "https://127.0.0.1.invalid/mcp",
                        "connector_id": "connector_provider_owned",
                        "authorization": AUTHORIZATION,
                        "headers": {"X-MCP-Key": "mcp-header-canary"},
                        "allowed_tools": ["lookup"],
                        "allowed_callers": ["code_interpreter"],
                        "require_approval": "always",
                        "defer_loading": true,
                        "future_extension": {"opaque": true}
                    }],
                    "tool_choice": {"type": "mcp", "server_label": "orders"}
                }),
                digest: "sha256:mcp".to_string(),
                size_bytes: 1024,
            }),
            ..Default::default()
        };

        let body = build_responses_body(&input).expect("MCP request should remain opaque");
        assert_eq!(body["previous_response_id"], "resp_provider_owned");
        assert_eq!(
            body["input"][0]["approval_request_id"],
            "approval_provider_owned"
        );
        assert_eq!(body["tools"][0]["authorization"], AUTHORIZATION);
        assert_eq!(
            body["tools"][0]["headers"]["X-MCP-Key"],
            "mcp-header-canary"
        );
        assert_eq!(body["tools"][0]["allowed_callers"][0], "code_interpreter");
        assert_eq!(body["tools"][0]["defer_loading"], true);
        assert_eq!(body["tools"][0]["future_extension"]["opaque"], true);
        assert_eq!(body["tool_choice"]["type"], "mcp");
        assert!(!format!("{input:?}").contains(AUTHORIZATION));
    }

    #[test]
    fn d5_ac_002_hosted_output_actions_and_citations_emit_as_one_native_event() {
        let provider_event = json!({
            "type": "response.web_search_call.completed",
            "output_index": 0,
            "item_id": "ws_provider_owned",
            "action": {"type": "open_page", "url": "https://example.test/source"},
            "annotations": [{
                "type": "url_citation",
                "url": "https://example.test/source",
                "title": "Provider citation"
            }],
            "future_extension": {"opaque": true}
        });
        let mut captured = Vec::new();
        emit_native_response_sse_data(&provider_event.to_string(), &mut |event| {
            captured.push(event.clone());
            Ok(())
        })
        .expect("hosted event should parse");

        assert_eq!(
            captured,
            vec![ProviderStreamEvent::NativeEvent {
                protocol: "openai_responses".to_string(),
                event: provider_event,
            }]
        );
    }

    #[test]
    fn d6_ac_002_mcp_list_call_and_approval_events_stream_without_projection() {
        let provider_events = [
            json!({
                "type": "response.mcp_list_tools.completed",
                "item_id": "list_provider_owned",
                "tools": [{"name": "lookup", "future_extension": {"opaque": true}}]
            }),
            json!({
                "type": "response.mcp_call.arguments.delta",
                "item_id": "call_provider_owned",
                "delta": "{\"order_id\":\"A-1\"}"
            }),
            json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "type": "mcp_approval_request",
                    "id": "approval_provider_owned",
                    "server_label": "orders",
                    "name": "lookup",
                    "arguments": "{\"order_id\":\"A-1\"}"
                }
            }),
        ];
        let mut captured = Vec::new();
        for event in &provider_events {
            emit_native_response_sse_data(&event.to_string(), &mut |event| {
                captured.push(event.clone());
                Ok(())
            })
            .expect("MCP event should parse");
        }

        assert_eq!(captured.len(), provider_events.len());
        for (captured, expected) in captured.iter().zip(provider_events) {
            assert_eq!(
                captured,
                &ProviderStreamEvent::NativeEvent {
                    protocol: "openai_responses".to_string(),
                    event: expected,
                }
            );
        }
    }

    #[test]
    fn d4_ac_026_native_responses_sse_data_emits_exact_provider_event() {
        let mut captured = Vec::new();
        emit_native_response_sse_data(
            r#"{"type":"response.future.delta","future":{"opaque":true}}"#,
            &mut |event| {
                captured.push(event.clone());
                Ok(())
            },
        )
        .expect("native event should parse");

        assert_eq!(
            captured,
            vec![ProviderStreamEvent::NativeEvent {
                protocol: "openai_responses".to_string(),
                event: json!({
                    "type": "response.future.delta",
                    "future": {"opaque": true}
                })
            }]
        );
    }

    #[test]
    fn ac_002_current_generate_input_reaches_responses_renderer_without_projection() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "previous_response_id": null,
            "provider_config": {},
            "messages": [{
                "role": "user",
                "content": "hello",
                "name": null,
                "tool_call_id": null,
                "is_error": null,
                "tool_calls": null,
                "content_blocks": null
            }],
            "system": [{
                "type": "text",
                "text": "D1 seed instructions"
            }],
            "tools": [],
            "mcp_bindings": [],
            "response_format": null,
            "model_parameters": { "max_output_tokens": 512 },
            "client_protocol_envelope": null,
            "trace_context": {},
            "run_context": {}
        }))
        .expect("D1 current ProviderInvocationInput must deserialize directly");

        let body = build_responses_body(&input).expect("Responses body should render");

        assert_eq!(body["instructions"], json!("D1 seed instructions"));
        assert_eq!(body["max_output_tokens"], json!(512));
        assert!(body.get("max_tokens").is_none());
    }

    #[tokio::test]
    async fn ac_002_fake_upstream_receives_exact_openai_generate_wire() {
        let (base_url, request_rx) = start_generate_sse_server();
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "required_capabilities": ["protocol_context"],
            "client_protocol_envelope": {
                "source_protocol": "anthropic_messages",
                "body": { "foreign_raw_canary": "must-not-reach-openai" }
            },
            "model": "gpt-5.4-mini",
            "provider_config": {
                "base_url": base_url,
                "api_key": "wire-secret",
                "transport_mode": "http_sse"
            },
            "messages": [{ "role": "user", "content": "wire prompt" }],
            "system": [{ "type": "text", "text": "wire instructions" }],
            "model_parameters": { "max_output_tokens": 128 }
        }))
        .unwrap();

        OpenAiProviderRuntime::default()
            .invoke_response(input)
            .await
            .expect("current Generate should complete against fake upstream");
        let request = request_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("fake upstream should capture Generate request");
        let (headers, body) = request
            .split_once("\r\n\r\n")
            .expect("captured request should contain headers and body");
        let body: Value = serde_json::from_str(body).unwrap();

        assert!(headers.starts_with("POST /responses HTTP/1.1"));
        assert!(body.get("foreign_raw_canary").is_none());
        assert!(headers
            .to_ascii_lowercase()
            .contains("authorization: bearer wire-secret"));
        assert_eq!(
            body,
            json!({
                "model": "gpt-5.4-mini",
                "input": [{ "role": "user", "content": "wire prompt" }],
                "stream": true,
                "instructions": "wire instructions",
                "max_output_tokens": 128
            })
        );
    }

    #[tokio::test]
    async fn responses_http_stream_eof_before_completed_is_an_error() {
        let (base_url, server) = start_counted_http_failure("200 OK", "text/event-stream", concat!(
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_truncated\"}}\n\n",
            "data: {\"type\":\"response.output_text.delta\",\"response_id\":\"resp_truncated\",\"delta\":\"partial\"}\n\n"
        ), None);
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "provider_config": {
                "base_url": base_url,
                "api_key": "wire-secret",
                "transport_mode": "http_sse"
            },
            "run_context":{"provider_recovery":{"policy":{"type":"semantic_mapped","budget":{"max_inner_attempts":3,"absolute_deadline_unix_ms":4102444800000_i64}},"transport_epoch":9,"initial_commit_level":"lifecycle_only"}},
            "messages": [{ "role": "user", "content": "wire prompt" }]
        }))
        .unwrap();

        let mut emitted = Vec::new();
        let error = OpenAiProviderRuntime::default()
            .invoke_response_with_event_sink(input, |event| {
                emitted.push(event.clone());
                Ok(())
            })
            .await
            .expect_err("EOF before response.completed must fail");

        assert_eq!(emitted.iter().filter(|event| matches!(event, ProviderStreamEvent::TextDelta { delta } if delta == "partial")).count(), 1);
        assert!(
            !emitted
                .iter()
                .any(|event| matches!(event, ProviderStreamEvent::Finish { .. })),
            "EOF must not manufacture a successful Finish"
        );
        assert_single_safe_http_failure(&error, server, HttpFailureFixture::PostCommitEof);
    }

    #[tokio::test]
    async fn responses_http_stream_rejects_malformed_sse_without_finish() {
        let (base_url, _) = start_generate_sse_server_with_body(concat!(
            "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_bad\"}}\n\n",
            "data: {not-json}\n\n"
        ));
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "provider_config": { "base_url": base_url, "api_key": "wire-secret", "transport_mode": "http_sse" },
            "messages": [{ "role": "user", "content": "wire prompt" }]
        }))
        .unwrap();

        OpenAiProviderRuntime::default()
            .invoke_response(input)
            .await
            .expect_err("malformed Responses SSE must fail");
    }

    #[tokio::test]
    async fn duplicate_responses_completed_emits_one_finish() {
        let completed = "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_duplicate\",\"status\":\"completed\",\"output\":[]}}\n\n";
        let body = format!("{completed}{completed}");
        let (base_url, _) = start_generate_sse_server_with_body(body);
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "provider_config": { "base_url": base_url, "api_key": "wire-secret", "transport_mode": "http_sse" },
            "messages": [{ "role": "user", "content": "wire prompt" }]
        }))
        .unwrap();

        let envelope = OpenAiProviderRuntime::default()
            .invoke_response(input)
            .await
            .unwrap();
        assert_eq!(
            envelope
                .events
                .iter()
                .filter(|event| matches!(event, ProviderStreamEvent::Finish { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn k2_legacy_compact_uses_the_dedicated_unary_endpoint_and_response_items() {
        let response_items = vec![json!({
            "type": "message",
            "id": "msg_compact",
            "role": "assistant",
            "content": []
        })];
        let (base_url, request_rx) =
            start_compact_json_server("200 OK", Value::Array(response_items.clone()));
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "operation": "compact",
            "profile": "responses_compact",
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "client_protocol_envelope": { "source_protocol": "openai_responses" },
            "model": "gpt-5.4-mini",
            "provider_config": { "base_url": base_url, "api_key": "legacy-compact-secret" },
            "required_capabilities": ["compact.responses_compact", "protocol_context"],
            "messages": [{ "role": "user", "content": "retain this turn" }]
        }))
        .expect("typed legacy Compact input should deserialize");

        let result = OpenAiProviderRuntime::default()
            .invoke_compact_response(input)
            .await
            .expect("legacy Compact should project the upstream response item array");
        assert!(matches!(
            result,
            ProviderCompactResult::ResponseItems {
                operation: ProviderWireOperation::Compact,
                profile: ProviderCompactProfile::ResponsesCompact,
                response_items: items,
            } if items == response_items
        ));

        let request = request_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("fake upstream should capture legacy Compact request");
        let (headers, body) = request
            .split_once("\r\n\r\n")
            .expect("captured request should contain headers and body");
        let body: Value = serde_json::from_str(body).expect("legacy Compact body should be JSON");
        assert!(headers.starts_with("POST /responses/compact HTTP/1.1"));
        assert!(headers
            .to_ascii_lowercase()
            .contains("authorization: bearer legacy-compact-secret"));
        assert_eq!(
            body,
            json!({
                "model": "gpt-5.4-mini",
                "input": [{ "role": "user", "content": "retain this turn" }]
            })
        );
        assert!(body.get("stream").is_none());
    }

    #[tokio::test]
    async fn k2_v2_compact_preserves_the_opaque_value_and_emits_the_exact_trigger() {
        const ENCRYPTED_CONTENT: &str = "opaque-byte-canary:AAECAwQFBgc=";
        let (base_url, request_rx) = start_compact_json_server(
            "200 OK",
            json!({
                "id": "resp_compact_v2",
                "status": "completed",
                "output": [{
                    "type": "compaction",
                    "encrypted_content": ENCRYPTED_CONTENT
                }]
            }),
        );
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "operation": "compact",
            "profile": "responses_compaction_v2",
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "client_protocol_envelope": { "source_protocol": "openai_responses" },
            "model": "gpt-5.4-mini",
            "provider_config": { "base_url": base_url, "api_key": "v2-compact-secret" },
            "required_capabilities": ["compact.responses_compaction_v2", "protocol_context"],
            "messages": [{ "role": "user", "content": "retain this turn" }]
        }))
        .expect("typed V2 Compact input should deserialize");

        let result = OpenAiProviderRuntime::default()
            .invoke_compact_response(input)
            .await
            .expect("V2 Compact should project the provider-produced opaque item");
        assert!(matches!(
            result,
            ProviderCompactResult::CompletedOpaqueCompactionItem {
                operation: ProviderWireOperation::Compact,
                profile: ProviderCompactProfile::ResponsesCompactionV2,
                response_id: Some(response_id),
                compaction_item,
                encrypted_content,
            } if response_id == "resp_compact_v2"
                && encrypted_content == ENCRYPTED_CONTENT
                && compaction_item == json!({
                    "type": "compaction",
                    "encrypted_content": ENCRYPTED_CONTENT
                })
        ));

        let request = request_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("fake upstream should capture V2 Compact request");
        let (headers, body) = request
            .split_once("\r\n\r\n")
            .expect("captured request should contain headers and body");
        let body: Value = serde_json::from_str(body).expect("V2 Compact body should be JSON");
        assert!(headers.starts_with("POST /responses HTTP/1.1"));
        assert_eq!(
            body,
            json!({
                "model": "gpt-5.4-mini",
                "input": [
                    { "role": "user", "content": "retain this turn" },
                    { "type": "compaction_trigger" }
                ]
            })
        );
        assert!(body.get("stream").is_none());
    }

    #[tokio::test]
    async fn k2_remote_compact_failure_remains_an_upstream_error_without_generate_fallback() {
        let (base_url, request_rx) = start_compact_json_server(
            "503 Service Unavailable",
            json!({ "error": { "message": "remote compact unavailable" } }),
        );
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "operation": "compact",
            "profile": "responses_compaction_v2",
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "client_protocol_envelope": { "source_protocol": "openai_responses" },
            "model": "gpt-5.4-mini",
            "provider_config": { "base_url": base_url, "api_key": "remote-failure-secret" },
            "required_capabilities": ["compact.responses_compaction_v2", "protocol_context"],
            "messages": [{ "role": "user", "content": "retain this turn" }]
        }))
        .expect("typed V2 Compact input should deserialize");

        let error = OpenAiProviderRuntime::default()
            .invoke_compact_response(input)
            .await
            .expect_err("remote Compact failure must not downgrade to a local Generate result");
        let runtime_error = error
            .downcast_ref::<ProviderRuntimeError>()
            .expect("remote Compact failure should retain the typed Provider error");
        assert_eq!(
            runtime_error.kind,
            ProviderRuntimeErrorKind::ProviderUpstreamError
        );
        assert_eq!(runtime_error.message, "remote compact unavailable");
        let details = runtime_error.provider_details.as_ref().unwrap();
        assert_eq!(details["status_code"], 503);
        assert_eq!(
            details["raw_body"],
            r#"{"error":{"message":"remote compact unavailable"}}"#
        );
        assert_eq!(
            details["upstream_error"],
            json!({"message":"remote compact unavailable"})
        );

        let request = request_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("remote failure fixture should still receive exactly the Compact request");
        assert!(request.starts_with("POST /responses HTTP/1.1"));
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body["input"].as_array().unwrap().last().unwrap(),
            &json!({"type":"compaction_trigger"})
        );
        assert!(
            body.get("stream").is_none(),
            "Compact failure must not issue Generate"
        );
        assert!(
            request_rx.try_recv().is_err(),
            "only one Compact request is permitted"
        );
    }

    #[test]
    fn k2_v2_compact_rejects_incomplete_or_non_unique_upstream_shapes() {
        for payload in [
            json!({ "status": "incomplete", "output": [] }),
            json!({ "status": "completed", "output": [] }),
            json!({
                "status": "completed",
                "output": [
                    { "type": "compaction", "encrypted_content": "opaque" },
                    { "type": "compaction", "encrypted_content": "second" }
                ]
            }),
            json!({
                "status": "completed",
                "output": [{ "type": "message", "content": [] }]
            }),
            json!({
                "status": "completed",
                "output": [{ "type": "compaction" }]
            }),
        ] {
            assert!(
                compact_result_from_upstream(
                    ProviderCompactProfile::ResponsesCompactionV2,
                    payload
                )
                .is_err(),
                "V2 Compact must not produce a local or synthesized fallback result"
            );
        }
    }

    #[test]
    fn ac_002_current_generate_input_rejects_missing_legacy_and_unknown_contract_shapes() {
        let error = serde_json::from_value::<ProviderInvocationInput>(json!({
            "model": "gpt-5.4-mini",
            "provider_config": {
                "base_url": "http://127.0.0.1:9",
                "api_key": "test-key"
            },
            "messages": [{ "role": "user", "content": "hello" }]
        }))
        .expect_err("missing current contract must fail before provider invocation");

        assert!(error.to_string().contains("contract_version"));

        let legacy = serde_json::from_value::<ProviderInvocationInput>(json!({
            "contract_version": "1flowbase.provider/v1",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini"
        }))
        .expect_err("legacy provider contract must be rejected");
        assert!(legacy.to_string().contains("1flowbase.provider/v1"));

        let unknown = serde_json::from_value::<ProviderInvocationInput>(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "raw_body": "must-not-be-accepted"
        }))
        .expect_err("unknown current contract fields must be rejected");
        assert!(unknown.to_string().contains("raw_body"));
    }

    #[test]
    fn d4_package_manifest_declares_remote_compact_and_native_responses_capabilities() {
        let manifest = include_str!("../manifest.yaml");
        let gpt_5_4 = include_str!("../models/llm/gpt-5.4.yaml");

        assert!(manifest.contains("contract_version: 1flowbase.provider/v2"));
        assert!(!manifest.contains("1flowbase.provider/v1"));
        let capabilities = manifest
            .split("  capabilities:\n")
            .nth(1)
            .and_then(|section| section.split("  limits:\n").next())
            .expect("runtime capabilities section");
        for capability in [
            "count_tokens",
            "compact.responses_compact",
            "compact.responses_compaction_v2",
            "responses.native_passthrough",
            "responses.native_output.v1",
            "protocol_context.restore.openai_chat.v1",
            "protocol_context.restore.openai_responses.v1",
            "reasoning_output_supported",
            "native_continuation_supported",
            "network_egress_handoff/v1",
        ] {
            assert!(capabilities
                .lines()
                .any(|line| line.trim() == format!("- {capability}")));
        }
        assert_eq!(
            capabilities
                .lines()
                .filter(|line| line.trim().starts_with("- "))
                .count(),
            12
        );
        assert!(!manifest
            .lines()
            .any(|line| line.trim() == "- protocol_context"));
        assert_eq!(manifest.matches("protocol_context.restore.").count(), 2);
        assert!(!manifest.contains("protocol_context.consume."));
        assert!(!manifest.contains("system_prompt_blocks"));
        assert!(gpt_5_4.contains("context_window: 1000000"));
    }

    #[test]
    fn ac_002_openai_rejects_undeclared_generate_capabilities_without_projection() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4-mini",
            "system": [{
                "type": "text",
                "text": "must preserve cache policy",
                "cache_control": { "type": "ephemeral" }
            }],
            "required_capabilities": [
                "system_prompt_blocks",
                "system_prompt_cache_control"
            ]
        }))
        .unwrap();

        let error = build_responses_body(&input)
            .expect_err("undeclared Generate capabilities must not be projected away");

        assert!(error.to_string().contains("semantic capabilities"));
    }

    #[test]
    fn responses_body_preserves_media_content_blocks() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.1",
            "messages": [
                {
                    "role": "user",
                    "content": "Describe image",
                    "content_blocks": [
                        {"type": "text", "text": "Describe image"},
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": "aW1hZ2U="
                            }
                        }
                    ]
                },
                {
                    "role": "tool",
                    "tool_call_id": "call_read",
                    "content": "",
                    "content_blocks": [
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": "image/png",
                                "data": "cmVzdWx0"
                            }
                        }
                    ]
                }
            ]
        }))
        .unwrap();

        let body = build_responses_body(&input).unwrap();

        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
        assert_eq!(
            body["input"][0]["content"][1]["image_url"],
            "data:image/png;base64,aW1hZ2U="
        );
        assert_eq!(body["input"][1]["type"], "function_call_output");
        assert_eq!(body["truncation"], "disabled");
        assert_eq!(body["input"][1]["output"][0]["type"], "input_image");
        assert_eq!(
            body["input"][1]["output"][0]["image_url"],
            "data:image/png;base64,cmVzdWx0"
        );
    }

    #[test]
    fn responses_body_accepts_native_image_source_data_without_type() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.1",
            "messages": [
                {
                    "role": "tool",
                    "tool_call_id": "call_read",
                    "content": "",
                    "content_blocks": [
                        {
                            "type": "image",
                            "source": {
                                "data": "cmVzdWx0"
                            }
                        }
                    ]
                }
            ]
        }))
        .unwrap();

        let body = build_responses_body(&input).unwrap();

        assert_eq!(body["input"][0]["type"], "function_call_output");
        assert_eq!(body["input"][0]["output"][0]["type"], "input_image");
        assert_eq!(
            body["input"][0]["output"][0]["image_url"],
            "data:image/png;base64,cmVzdWx0"
        );
    }

    #[test]
    fn finalized_response_exposes_native_response_id() {
        let mut emitted = Vec::new();
        let envelope = finalize_response_stream(
            Vec::new(),
            "hello".to_string(),
            Vec::new(),
            ProviderUsage::default(),
            ProviderFinishReason::Stop,
            json!("resp_current"),
            json!({ "transport": "http_sse" }),
            &mut |event| {
                emitted.push(event.clone());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(envelope.result.response_id.as_deref(), Some("resp_current"));
        assert_eq!(
            envelope.result.provider_metadata["response_id"],
            json!("resp_current")
        );
        assert!(emitted.iter().any(|event| {
            matches!(
                event,
                ProviderStreamEvent::Finish {
                    reason: ProviderFinishReason::Stop
                }
            )
        }));
    }

    #[test]
    fn response_completed_commits_function_calls() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{\"query\":\"refund\"}"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        process_response_sse_data(
            r#"{"type":"response.completed","response":{"id":"resp_1","output":[{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{\"query\":\"refund\"}"}],"usage":{"input_tokens":2,"output_tokens":3,"total_tokens":5}}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(response_id, json!("resp_1"));
        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].id, "call_1");
        assert_eq!(tool_calls[0].name, "lookup");
        assert_eq!(tool_calls[0].arguments["query"], "refund");
        assert_eq!(usage.total_tokens, Some(5));
        assert_eq!(finish_reason, ProviderFinishReason::ToolCall);
    }

    #[test]
    fn response_function_arguments_done_merges_output_item_alias() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"Bash","arguments":""}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        process_response_sse_data(
            r#"{"type":"response.function_call_arguments.done","item_id":"fc_1","arguments":"{\"command\":\"pwd\"}" }"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].id, "call_1");
        assert_eq!(tool_calls[0].name, "Bash");
        assert_eq!(tool_calls[0].arguments["command"], "pwd");
    }

    #[test]
    fn response_function_arguments_done_without_alias_waits_for_complete_item() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.function_call_arguments.done","item_id":"fc_1","arguments":"{\"command\":\"pwd\"}" }"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        assert!(tool_calls.is_empty());

        process_response_sse_data(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"Bash","arguments":"{\"command\":\"pwd\"}"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].id, "call_1");
        assert_eq!(tool_calls[0].name, "Bash");
        assert_eq!(tool_calls[0].arguments["command"], "pwd");
    }

    #[test]
    fn response_output_item_added_without_name_waits_for_stable_identity() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","arguments":""}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        assert!(tool_calls.is_empty());

        process_response_sse_data(
            r#"{"type":"response.function_call_arguments.done","item_id":"fc_1","call_id":"call_1","arguments":"{\"command\":\"pwd\"}" }"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        assert!(tool_calls.is_empty());

        process_response_sse_data(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"Bash","arguments":"{\"command\":\"pwd\"}"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        assert_eq!(tool_calls.len(), 1);
        assert_eq!(tool_calls[0].id, "call_1");
        assert_eq!(tool_calls[0].name, "Bash");
    }

    #[test]
    fn response_done_completes_websocket_stream() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_payload(
            r#"{"type":"response.done","response":{"id":"resp_ws","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"OK"}]}],"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(response_id, json!("resp_ws"));
        assert_eq!(text, "OK");
        assert_eq!(usage.total_tokens, Some(2));
        assert_eq!(finish_reason, ProviderFinishReason::Stop);
    }

    #[test]
    fn responses_mcp_approval_is_emitted_as_typed_output_item() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_payload(
            r#"{"type":"response.output_item.added","output_index":2,"item":{"id":"approval_1","type":"mcp_approval_request","server_label":"fixture_mcp","name":"lookup","arguments":"{}"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(
            events,
            vec![ProviderStreamEvent::OutputItem {
                phase: ProviderOutputItemPhase::Added,
                output_index: 2,
                item: json!({
                    "id": "approval_1",
                    "type": "mcp_approval_request",
                    "server_label": "fixture_mcp",
                    "name": "lookup",
                    "arguments": "{}"
                }),
            }]
        );
    }

    #[test]
    fn response_done_failed_status_returns_provider_error() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        let error = process_response_sse_payload(
            r#"{"type":"response.done","response":{"id":"resp_ws","status":"failed","error":{"code":"server_error","message":"upstream closed"}}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap_err();

        let typed = error.downcast_ref::<ProviderRuntimeError>().unwrap();
        assert_eq!(typed.kind, ProviderRuntimeErrorKind::ProviderUpstreamError);
        assert_eq!(typed.message, "upstream closed");
        assert_eq!(
            typed.provider_details.as_ref().unwrap()["upstream_error"],
            json!({"code":"server_error","message":"upstream closed"})
        );
    }

    #[test]
    fn response_created_and_text_delta_remains_unfinished_without_terminal_event() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_payload(
            r#"{"type":"response.created","response":{"id":"resp_ws"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        process_response_sse_payload(
            r#"{"type":"response.output_text.delta","delta":"OK"}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(response_id, json!("resp_ws"));
        assert!(!response_stream_finished(&finish_reason));
        assert_eq!(text, "OK");
    }

    #[test]
    fn response_text_delta_captures_top_level_response_id() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_payload(
            r#"{"type":"response.output_text.delta","response_id":"resp_delta","delta":"OK"}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(response_id, json!("resp_delta"));
        assert_eq!(text, "OK");
        assert!(!response_stream_finished(&finish_reason));
    }

    #[test]
    fn response_created_without_content_does_not_finalize_on_transport_close() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_payload(
            r#"{"type":"response.created","response":{"id":"resp_ws"}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(response_id, json!("resp_ws"));
        assert!(!response_stream_finished(&finish_reason));
    }

    #[test]
    fn response_failed_event_returns_error() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        let error = process_response_sse_data(
            r#"{"type":"response.failed","response":{"error":{"code":"insufficient_quota","message":"quota exceeded"}}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap_err();

        assert!(error.to_string().contains("quota exceeded"));
    }

    #[test]
    fn issue_1743_reasoning_output_parser_regression_maps_reasoning_and_custom_tool_delta() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.reasoning_text.delta","item_id":"rs_1","output_index":0,"content_index":0,"delta":"thinking"}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();
        process_response_sse_data(
            r#"{"type":"response.custom_tool_call_input.delta","item_id":"call_custom","call_id":"call_custom","output_index":1,"delta":"{\"cmd\":\"pwd\"}"}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(
            events,
            vec![
                ProviderStreamEvent::ResponsesOutputDelta {
                    event: json!({"type":"response.reasoning_text.delta","item_id":"rs_1","output_index":0,"content_index":0,"delta":"thinking"})
                },
                ProviderStreamEvent::ReasoningDelta {
                    delta: "thinking".to_string()
                },
                ProviderStreamEvent::ResponsesOutputDelta {
                    event: json!({"type":"response.custom_tool_call_input.delta","item_id":"call_custom","call_id":"call_custom","output_index":1,"delta":"{\"cmd\":\"pwd\"}"})
                },
                ProviderStreamEvent::ToolCallDelta {
                    call_id: "call_custom".to_string(),
                    delta: json!("{\"cmd\":\"pwd\"}")
                }
            ]
        );
    }

    #[test]
    fn response_incomplete_preserves_partial_content_usage_and_finish_reason() {
        for event_type in ["response.incomplete", "response.completed"] {
            for (reason, expected) in [
                ("max_output_tokens", ProviderFinishReason::Length),
                ("content_filter", ProviderFinishReason::ContentFilter),
            ] {
                let payload = json!({"type":event_type,"response":{"id":"resp_partial","status":"incomplete","incomplete_details":{"reason":reason},"output":[{"type":"message","content":[{"type":"output_text","text":"partial"}]}],"usage":{"input_tokens":2,"output_tokens":3,"total_tokens":5}}});
                let mut events = vec![];
                let mut text = String::new();
                let mut calls = ResponseToolCalls::default();
                let mut usage = ProviderUsage::default();
                let mut finish = ProviderFinishReason::Unknown;
                let mut id = Value::Null;
                process_response_sse_data(
                    &payload.to_string(),
                    &mut events,
                    &mut text,
                    &mut calls,
                    &mut usage,
                    &mut finish,
                    &mut id,
                )
                .unwrap();
                assert_eq!(finish, expected);
                assert_eq!(text, "partial");
                assert_eq!(id, "resp_partial");
                assert_eq!(usage.total_tokens, Some(5));
                let mut invalid = payload;
                invalid["response"]["incomplete_details"]["reason"] = json!("unknown");
                assert!(process_response_sse_data(
                    &invalid.to_string(),
                    &mut events,
                    &mut text,
                    &mut calls,
                    &mut usage,
                    &mut finish,
                    &mut id
                )
                .is_err());
            }
        }
    }

    #[test]
    fn response_output_item_done_supplies_text_fallback() {
        let mut events = Vec::new();
        let mut text = String::new();
        let mut tool_calls = ResponseToolCalls::default();
        let mut usage = ProviderUsage::default();
        let mut finish_reason = ProviderFinishReason::Unknown;
        let mut response_id = Value::Null;

        process_response_sse_data(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"id":"msg_fallback","type":"message","role":"assistant","content":[{"type":"output_text","text":"Hello"},{"type":"output_text","text":" world"}]}}"#,
            &mut events,
            &mut text,
            &mut tool_calls,
            &mut usage,
            &mut finish_reason,
            &mut response_id,
        )
        .unwrap();

        assert_eq!(text, "Hello world");
    }

    #[test]
    fn custom_tool_call_done_maps_to_provider_tool_call() {
        let call = provider_tool_call_from_response_item(Some(&json!({
            "type": "custom_tool_call",
            "call_id": "call_custom",
            "name": "shell",
            "input": "{\"cmd\":\"pwd\"}"
        })))
        .unwrap();

        assert_eq!(
            call,
            ProviderToolCall {
                namespace: None,
                id: "call_custom".to_string(),
                name: "shell".to_string(),
                arguments: json!({ "cmd": "pwd" })
            }
        );
    }

    #[test]
    fn stream_headers_request_event_stream() {
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-test".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::Auto,
            proxy_url: None,
        };

        let headers = build_stream_headers(&config, &RestoredProtocolContext::default()).unwrap();

        assert_eq!(
            headers.get(ACCEPT).and_then(|value| value.to_str().ok()),
            Some("text/event-stream")
        );
    }

    #[test]
    fn wp_d2c_same_protocol_headers_preserve_repeated_values_and_provider_auth_wins_last() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.1",
            "required_capabilities": ["protocol_context"],
            "client_protocol_envelope": {
                "source_protocol": "openai_responses",
                "headers": {
                    "x-client-name": ["fixture", "fixture-v2"]
                },
                "body": {"future_option": {"mode": "exact"}}
            }
        }))
        .unwrap();
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-provider".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::HttpSse,
            proxy_url: None,
        };
        let request = build_openai_generate_request(&input).unwrap();
        let headers = build_json_headers(&config, true, &request.protocol_context).unwrap();

        assert_eq!(headers.get(AUTHORIZATION).unwrap(), "Bearer sk-provider");
        assert!(headers.get("x-api-key").is_none());
        assert_eq!(
            headers
                .get_all("x-client-name")
                .iter()
                .map(|value| value.to_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["fixture", "fixture-v2"]
        );
        assert_eq!(request.body["future_option"]["mode"], "exact");
    }

    #[test]
    fn wp_d2c_chat_and_responses_prepare_typed_model_intent_before_residual_restore() {
        let chat: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4",
            "messages": [{"role": "user", "content": "hello"}],
            "model_parameters": {
                "requested_context_window": 1000000,
                "reasoning": {"mode": "adaptive", "effort": "max"}
            },
            "required_capabilities": ["protocol_context"],
            "client_protocol_envelope": {
                "source_protocol": "openai_chat",
                "body": {"future_chat_option": {"mode": "exact"}}
            }
        }))
        .unwrap();
        let responses: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4",
            "messages": [{"role": "user", "content": "hello"}],
            "model_parameters": {
                "requested_context_window": 1000000,
                "reasoning": {"mode": "adaptive", "effort": "max"}
            },
            "required_capabilities": ["protocol_context"],
            "client_protocol_envelope": {
                "source_protocol": "openai_responses",
                "body": {"future_responses_option": {"mode": "exact"}}
            }
        }))
        .unwrap();

        let chat = build_openai_generate_request(&chat).unwrap();
        let responses = build_openai_generate_request(&responses).unwrap();

        assert_eq!(
            (
                chat.protocol,
                chat.pathname,
                chat.body["reasoning_effort"].clone()
            ),
            (OpenAiWireProtocol::Chat, "/chat/completions", json!("max"))
        );
        assert_eq!(
            (
                responses.protocol,
                responses.pathname,
                responses.body["reasoning"].clone()
            ),
            (
                OpenAiWireProtocol::Responses,
                "/responses",
                json!({"effort": "max"})
            )
        );
        assert_eq!(chat.body["future_chat_option"]["mode"], "exact");
        assert_eq!(responses.body["future_responses_option"]["mode"], "exact");
        for request in [&chat, &responses] {
            assert!(request.body.get("requested_context_window").is_none());
            assert!(request.body.get("context_window").is_none());
            assert_eq!(
                request.model_intent.provider_metadata(),
                json!({
                    "requested_context_window": 1000000,
                    "reasoning": {"mode": "adaptive", "effort": "max"}
                })
            );
        }
    }

    #[test]
    fn wp_d2c_disabled_reasoning_uses_none_without_defaulting_absent_effort() {
        let mut input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.4",
            "messages": [{"role": "user", "content": "hello"}],
            "model_parameters": {"reasoning": {"mode": "disabled"}}
        }))
        .unwrap();

        let disabled = build_openai_generate_request(&input).unwrap();
        assert_eq!(disabled.body["reasoning"], json!({"effort": "none"}));

        input.model_parameters =
            BTreeMap::from([("reasoning".to_string(), json!({"mode": "adaptive"}))]);
        let adaptive = build_openai_generate_request(&input).unwrap();
        assert!(adaptive.body.get("reasoning").is_none());
    }

    #[test]
    fn default_transport_mode_is_http_sse() {
        let config = normalize_provider_config(&json!({
            "api_key": "sk-test"
        }))
        .unwrap();

        assert_eq!(config.transport_mode, OpenAiTransportMode::HttpSse);
    }

    #[test]
    fn explicit_auto_transport_mode_stays_available() {
        let config = normalize_provider_config(&json!({
            "api_key": "sk-test",
            "transport_mode": "auto"
        }))
        .unwrap();

        assert_eq!(config.transport_mode, OpenAiTransportMode::Auto);
    }

    #[test]
    fn node_websocket_switch_overrides_provider_transport_default() {
        let config = normalize_provider_config(&json!({
            "api_key": "sk-test",
            "transport_mode": "http_sse"
        }))
        .unwrap();
        let input = ProviderInvocationInput {
            model_parameters: BTreeMap::from([(
                "use_responses_websocket".to_string(),
                json!(true),
            )]),
            ..Default::default()
        };

        assert_eq!(
            resolve_responses_node_transport(&config, &input).unwrap(),
            OpenAiTransportMode::ForceWebsocket
        );
    }

    #[test]
    fn historical_false_follows_client_and_true_forces_websocket() {
        let config = normalize_provider_config(&json!({
            "api_key": "sk-test",
            "transport_mode": "responses_websocket"
        }))
        .unwrap();
        let mut input = ProviderInvocationInput {
            model_parameters: BTreeMap::from([(
                "use_responses_websocket".to_string(),
                json!(false),
            )]),
            client_transport: Some(ProviderClientTransport::Websocket),
            ..Default::default()
        };

        assert_eq!(
            resolve_responses_node_transport(&config, &input).unwrap(),
            OpenAiTransportMode::ResponsesWebsocket
        );
        input.client_transport = Some(ProviderClientTransport::Http);
        input
            .model_parameters
            .insert("use_responses_websocket".into(), json!(true));
        assert_eq!(
            resolve_responses_node_transport(&config, &input).unwrap(),
            OpenAiTransportMode::ForceWebsocket
        );
    }

    #[test]
    fn node_transport_policy_follows_or_forces_upstream_transport() {
        let config = normalize_provider_config(&json!({
            "api_key": "sk-test",
            "transport_mode": "http_sse"
        }))
        .unwrap();
        let mut input = ProviderInvocationInput {
            client_transport: Some(ProviderClientTransport::Websocket),
            ..Default::default()
        };
        for (policy, expected) in [
            ("inherit", OpenAiTransportMode::ResponsesWebsocket),
            ("force_http_sse", OpenAiTransportMode::HttpSse),
            ("force_websocket", OpenAiTransportMode::ForceWebsocket),
        ] {
            input
                .model_parameters
                .insert("responses_transport_policy".into(), json!(policy));
            assert_eq!(
                resolve_responses_node_transport(&config, &input).unwrap(),
                expected
            );
        }
        input
            .model_parameters
            .insert("transport_preference".into(), json!("force_http_sse"));
        assert_eq!(
            resolve_responses_node_transport(&config, &input).unwrap(),
            OpenAiTransportMode::HttpSse
        );
        input.model_parameters.remove("transport_preference");
        input.client_transport = Some(ProviderClientTransport::Http);
        input
            .model_parameters
            .insert("responses_transport_policy".into(), json!("inherit"));
        assert_eq!(
            resolve_responses_node_transport(&config, &input).unwrap(),
            OpenAiTransportMode::HttpSse
        );
        input
            .model_parameters
            .insert("responses_transport_policy".into(), json!("invalid"));
        assert!(resolve_responses_node_transport(&config, &input).is_err());
    }

    #[test]
    fn websocket_url_maps_responses_https_to_wss() {
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-test".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::ResponsesWebsocket,
            proxy_url: None,
        };

        assert_eq!(
            build_websocket_url(&config, &RestoredProtocolContext::default())
                .unwrap()
                .as_str(),
            "wss://api.openai.com/v1/responses"
        );
    }

    #[tokio::test]
    async fn ac_004_websocket_connects_through_configured_proxy_url() {
        let (proxy_url, request_rx, handle) = start_websocket_connect_proxy();
        let config = ProviderConfig {
            base_url: "http://127.0.0.1:9/v1".to_string(),
            inference_endpoint: None,
            api_key: "sk-test".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::ResponsesWebsocket,
            proxy_url: Some(proxy_url),
        };

        let session = connect_responses_websocket(
            &config,
            None,
            &RestoredProtocolContext::default(),
            1,
            None,
            Instant::now(),
            None,
        )
        .await
        .expect("websocket should connect through configured proxy");

        assert_eq!(session.turn_state.as_deref(), Some("proxy-turn"));
        drop(session);
        let connect_request = request_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("proxy should observe CONNECT request");
        assert!(
            connect_request.starts_with("CONNECT 127.0.0.1:9 HTTP/1.1"),
            "proxy should receive CONNECT target, got: {connect_request}"
        );
        handle.join().expect("proxy thread should finish");
    }

    #[test]
    fn host_network_egress_handoff_overrides_configured_proxy_and_socket_affinity() {
        let mut input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-test",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-6-luna",
            "provider_config": {
                "base_url": "https://api.openai.com/v1",
                "api_key": "test-key",
                "proxy_url": "http://configured-proxy.invalid:8080"
            },
            "required_capabilities": ["network_egress_handoff/v1"],
            "run_context": {"network_egress": {
                "mode": "required_http_proxy",
                "http_proxy_url": "http://host-egress.invalid:3128",
                "expires_at": "2026-09-23T07:00:00Z",
                "required": true
            }}
        }))
        .unwrap();
        let configured = normalize_provider_config(&input.provider_config).unwrap();
        let routed = provider_config_for_invocation(&input).unwrap();
        assert_eq!(
            routed.proxy_url.as_deref(),
            Some("http://host-egress.invalid:3128/")
        );
        assert_ne!(
            websocket_session_key(&configured, &input, None),
            websocket_session_key(&routed, &input, None)
        );

        input.run_context.remove("network_egress");
        assert!(provider_config_for_invocation(&input).is_err());
        input.run_context.insert(
            "network_egress".into(),
            json!({"mode":"required_http_proxy","http_proxy_url":"https://wrong.invalid","expires_at":"2026-09-23T07:00:00Z","required":true}),
        );
        assert!(provider_config_for_invocation(&input).is_err());
    }

    #[test]
    fn websocket_body_wraps_response_create_and_optional_previous_response() {
        let body = json!({
            "model": "gpt-5.1",
            "stream": true,
            "background": false,
            "input": [],
            "previous_response_id": "resp_previous"
        });

        let websocket_body = build_websocket_response_create_body(body);

        assert_eq!(websocket_body["type"], "response.create");
        assert_eq!(websocket_body["model"], "gpt-5.1");
        assert!(websocket_body.get("stream").is_none());
        assert!(websocket_body.get("background").is_none());
        assert_eq!(websocket_body["previous_response_id"], "resp_previous");
    }

    #[test]
    fn websocket_headers_request_responses_beta_without_content_type() {
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-test".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::ResponsesWebsocket,
            proxy_url: None,
        };

        let headers =
            build_websocket_headers(&config, None, &RestoredProtocolContext::default()).unwrap();

        assert_eq!(
            headers
                .get(HeaderName::from_static("openai-beta"))
                .and_then(|value| value.to_str().ok()),
            Some(RESPONSES_WEBSOCKETS_BETA)
        );
        assert!(headers.get(CONTENT_TYPE).is_none());
    }

    #[test]
    fn websocket_headers_replay_turn_state_when_available() {
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-test".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::ResponsesWebsocket,
            proxy_url: None,
        };

        let envelope: ProtocolContextEnvelope = serde_json::from_value(json!({
            "source_protocol": "openai_responses",
            "headers": {"openai-beta": [RESPONSES_WEBSOCKETS_BETA], "x-codex-turn-state": ["client-original"]}
        })).unwrap();
        let (_, context) =
            restore_protocol_context(OpenAiWireProtocol::Responses, json!({}), Some(&envelope))
                .unwrap();
        let headers = build_websocket_headers(&config, Some("sticky-turn-1"), &context).unwrap();

        assert_eq!(
            headers
                .get(HeaderName::from_static(X_CODEX_TURN_STATE_HEADER))
                .and_then(|value| value.to_str().ok()),
            Some("sticky-turn-1")
        );
    }

    #[test]
    fn wp_d2c_websocket_headers_reject_collisions_with_transport_owned_fields() {
        let input: ProviderInvocationInput = serde_json::from_value(json!({
            "contract_version": "1flowbase.provider/v2",
            "provider_instance_id": "provider-openai",
            "provider_code": "openai",
            "protocol": "openai_responses",
            "model": "gpt-5.1",
            "required_capabilities": ["protocol_context"],
            "client_protocol_envelope": {
                "source_protocol": "openai_responses",
                "headers": {
                    "openai-beta": ["client-beta"],
                    "x-codex-turn-state": ["client-turn-state"]
                }
            }
        }))
        .unwrap();
        let config = ProviderConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            inference_endpoint: None,
            api_key: "sk-provider".to_string(),
            organization: None,
            project: None,
            validate_model: false,
            transport_mode: OpenAiTransportMode::ResponsesWebsocket,
            proxy_url: None,
        };
        let request = build_openai_generate_request(&input).unwrap();

        let error =
            build_websocket_headers(&config, Some("sticky-turn-1"), &request.protocol_context)
                .unwrap_err();

        assert_eq!(
            error.to_string(),
            "protocol context header collides with an owned field: openai-beta"
        );
    }

    #[test]
    fn websocket_lifecycle_frame_does_not_block_http_fallback() {
        assert!(!websocket_payload_blocks_http_fallback(
            r#"{"type":"response.created","response":{"id":"resp_1"}}"#
        ));
        assert!(!websocket_payload_blocks_http_fallback(
            r#"{"type":"error","status":426}"#
        ));
        assert!(websocket_payload_blocks_http_fallback(
            r#"{"type":"response.failed","response":{"error":{"message":"failed"}}}"#
        ));
        assert!(websocket_payload_blocks_http_fallback(
            r#"{"type":"response.done","response":{"status":"failed","error":{"message":"failed"}}}"#
        ));
    }
}

#[cfg(test)]
#[path = "_tests/cache_write_usage.rs"]
mod cache_write_usage_tests;

#[cfg(test)]
#[path = "_tests/native_tool_roundtrip.rs"]
mod native_tool_roundtrip;

#[cfg(test)]
#[path = "_tests/websocket_lifecycle.rs"]
mod websocket_lifecycle_tests;

#[cfg(test)]
#[path = "_tests/response_tool_choice.rs"]
mod response_tool_choice_tests;

#[cfg(test)]
#[path = "_tests/websocket_connect.rs"]
mod websocket_connect_tests;
