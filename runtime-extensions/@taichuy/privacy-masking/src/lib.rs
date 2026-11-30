//! Managed Privacy Masking control-plane plugin for 1flowbase.
//! Trusted workspace identity, regex compilation, hot-path masking, and audit logs live in the Host.
mod operations;
mod store;
mod workspace_lock;

use runtime_extension_sdk::{
    MultiplexEmitter, MultiplexHostService, PluginDataError, PluginDataOperation,
    PluginDataOperationResult, PluginDataRequest, PluginDataResponse,
    PrivacyMaskingBuiltinRuleDescriptorDto, PrivacyMaskingCallerDto, PrivacyMaskingClient,
    PrivacyMaskingClientError, PrivacyMaskingLogsPage, PrivacyMaskingLogsQuery,
    PrivacyMaskingPreviewResult, PrivacyMaskingSubjectsPage, PrivacyMaskingSyncReceipt,
    PrivacyMaskingWorkspacePolicyDto,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;

#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

pub type Result<T> = std::result::Result<T, Failure>;

pub fn fail(code: &str) -> Failure {
    Failure {
        code: code.to_string(),
        status: None,
        details: None,
    }
}

pub fn fail_status(code: &str, status: u16) -> Failure {
    Failure {
        code: code.to_string(),
        status: Some(status),
        details: None,
    }
}

impl From<PrivacyMaskingClientError> for Failure {
    fn from(error: PrivacyMaskingClientError) -> Self {
        match error {
            PrivacyMaskingClientError::Host(err) => Self {
                code: err.code,
                status: err.status,
                details: err.details,
            },
            _ => fail("privacy_masking_host_transport"),
        }
    }
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + 'a>>;

pub(crate) trait PrivacyHost {
    fn inspect_caller(&self) -> BoxFuture<'_, Option<PrivacyMaskingCallerDto>>;
    fn list_builtin_rules(&self) -> BoxFuture<'_, Vec<PrivacyMaskingBuiltinRuleDescriptorDto>>;
    fn list_subjects(&self) -> BoxFuture<'_, PrivacyMaskingSubjectsPage>;
    fn sync_policy(
        &self,
        policy: PrivacyMaskingWorkspacePolicyDto,
    ) -> BoxFuture<'_, PrivacyMaskingSyncReceipt>;
    fn plugin_data(
        &self,
        operations: Vec<PluginDataOperation>,
    ) -> BoxFuture<'_, Vec<PluginDataOperationResult>>;
    fn preview_masking(
        &self,
        text: String,
        policy: Option<PrivacyMaskingWorkspacePolicyDto>,
        restore_output: bool,
    ) -> BoxFuture<'_, PrivacyMaskingPreviewResult>;
    fn list_logs(&self, query: PrivacyMaskingLogsQuery) -> BoxFuture<'_, PrivacyMaskingLogsPage>;
}

pub(crate) struct MultiplexHost {
    emitter: MultiplexEmitter,
}

impl MultiplexHost {
    fn privacy(&self) -> PrivacyMaskingClient {
        PrivacyMaskingClient::new(self.emitter.clone())
    }
}

impl PrivacyHost for MultiplexHost {
    fn inspect_caller(&self) -> BoxFuture<'_, Option<PrivacyMaskingCallerDto>> {
        Box::pin(async move {
            self.privacy()
                .inspect_caller_context()
                .await
                .map_err(Into::into)
        })
    }

    fn list_builtin_rules(&self) -> BoxFuture<'_, Vec<PrivacyMaskingBuiltinRuleDescriptorDto>> {
        Box::pin(async move {
            self.privacy()
                .list_builtin_rules()
                .await
                .map_err(Into::into)
        })
    }

    fn list_subjects(&self) -> BoxFuture<'_, PrivacyMaskingSubjectsPage> {
        Box::pin(async move { self.privacy().list_subjects().await.map_err(Into::into) })
    }

    fn sync_policy(
        &self,
        policy: PrivacyMaskingWorkspacePolicyDto,
    ) -> BoxFuture<'_, PrivacyMaskingSyncReceipt> {
        Box::pin(async move { self.privacy().sync_policy(policy).await.map_err(Into::into) })
    }

    fn plugin_data(
        &self,
        operations: Vec<PluginDataOperation>,
    ) -> BoxFuture<'_, Vec<PluginDataOperationResult>> {
        Box::pin(async move {
            let count = operations.len();
            let request = serde_json::to_value(PluginDataRequest {
                idempotency_key: None,
                operations,
            })
            .map_err(|_| fail("plugin_data_request"))?;
            let response = self
                .emitter
                .callback(MultiplexHostService::PluginDataV1, request)
                .await
                .map_err(|_| fail("plugin_data_transport"))?;
            if let Some(error) = response.get("error").filter(|v| !v.is_null()) {
                let error: PluginDataError = serde_json::from_value(error.clone())
                    .map_err(|_| fail("plugin_data_response"))?;
                return Err(fail(&error.code));
            }
            let result: PluginDataResponse = serde_json::from_value(response["result"].clone())
                .map_err(|_| fail("plugin_data_response"))?;
            if result.results.len() != count {
                return Err(fail("plugin_data_response"));
            }
            Ok(result.results)
        })
    }

    fn preview_masking(
        &self,
        text: String,
        policy: Option<PrivacyMaskingWorkspacePolicyDto>,
        restore_output: bool,
    ) -> BoxFuture<'_, PrivacyMaskingPreviewResult> {
        Box::pin(async move {
            self.privacy()
                .preview_masking(text, policy, restore_output)
                .await
                .map_err(Into::into)
        })
    }

    fn list_logs(&self, query: PrivacyMaskingLogsQuery) -> BoxFuture<'_, PrivacyMaskingLogsPage> {
        Box::pin(async move { self.privacy().list_logs(query).await.map_err(Into::into) })
    }
}

#[derive(Deserialize)]
struct Invocation {
    input: InvocationInput,
}

#[derive(Deserialize)]
struct InvocationInput {
    handler: String,
    input_payload: Value,
}

pub async fn dispatch(request: Value, emitter: MultiplexEmitter) -> Value {
    let result = async {
        let invocation: Invocation =
            serde_json::from_value(request).map_err(|_| fail("invalid_invocation"))?;
        let host = MultiplexHost { emitter };
        operations::execute(
            &host,
            &invocation.input.handler,
            invocation.input.input_payload,
        )
        .await
    }
    .await;
    let output = match result {
        Ok(value) => value,
        Err(error) => json!({ "success": false, "error": error }),
    };
    json!({ "ok": true, "result": output })
}

#[cfg(test)]
#[path = "_tests/mod.rs"]
mod tests;
