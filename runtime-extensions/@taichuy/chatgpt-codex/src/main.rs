use std::io::{self, BufRead, Write};

use chatgpt_codex_provider::{
    ChatGptProviderRuntime, ProviderFinishReason, ProviderInvocationInput,
    ProviderInvocationResult, ProviderRuntimeError, ProviderStdioRequest, ProviderStdioResponse,
    ProviderUsage, ProviderWireOperation,
};

// The stdio worker executes one request at a time; avoid one runtime worker per host core.
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let stdin = io::stdin();
    let mut runtime = ChatGptProviderRuntime::default();
    for line in stdin.lock().lines() {
        let line = line.unwrap_or_default();
        if line.trim().is_empty() {
            continue;
        }
        let request: ProviderStdioRequest =
            serde_json::from_str(&line).unwrap_or(ProviderStdioRequest {
                method: "invalid".to_string(),
                input: serde_json::Value::Null,
            });
        if request.method == "invoke" {
            if unary_invoke(&request) {
                run_unary_request(&mut runtime, request).await;
            } else {
                run_streaming_invoke(&mut runtime, request).await;
            }
            continue;
        }

        run_unary_request(&mut runtime, request).await;
    }
}

fn unary_invoke(request: &ProviderStdioRequest) -> bool {
    request
        .input
        .get("operation")
        .and_then(serde_json::Value::as_str)
        == Some("count_tokens")
        || serde_json::from_value::<ProviderInvocationInput>(request.input.clone())
            .map(|input| input.operation == ProviderWireOperation::Compact)
            .unwrap_or(false)
}

async fn run_unary_request(runtime: &mut ChatGptProviderRuntime, request: ProviderStdioRequest) {
    let response = runtime
        .handle_request(request)
        .await
        .unwrap_or_else(|error| {
            error
                .downcast_ref::<ProviderRuntimeError>()
                .cloned()
                .map(ProviderStdioResponse::runtime_error)
                .unwrap_or_else(|| {
                    ProviderStdioResponse::error("provider_invalid_response", error.to_string())
                })
        });
    println!("{}", serde_json::to_string(&response).unwrap());
    io::stdout().flush().unwrap();
}

async fn run_streaming_invoke(runtime: &mut ChatGptProviderRuntime, request: ProviderStdioRequest) {
    let mut stdout = io::stdout().lock();
    let result = runtime
        .handle_invoke_request_streaming(request.input, |event| {
            writeln!(stdout, "{}", serde_json::to_string(event)?)?;
            stdout.flush()?;
            Ok(())
        })
        .await;

    match result {
        Ok(result) => {
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "type": "result",
                    "result": result,
                }))
                .unwrap()
            )
            .unwrap();
            stdout.flush().unwrap();
        }
        Err(error) => {
            let runtime_error = error
                .downcast_ref::<ProviderRuntimeError>()
                .cloned()
                .unwrap_or_else(|| {
                    ProviderRuntimeError::normalize("invoke", error.to_string(), None)
                });
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "type": "error",
                    "error": runtime_error,
                }))
                .unwrap()
            )
            .unwrap();
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "type": "result",
                    "result": ProviderInvocationResult {
                        final_content: None,
                        response_id: None,
                        tool_calls: Vec::new(),
                        mcp_calls: Vec::new(),
                        usage: ProviderUsage::default(),
                        finish_reason: Some(ProviderFinishReason::Error),
                        provider_metadata: serde_json::json!({}),
                    },
                }))
                .unwrap()
            )
            .unwrap();
            stdout.flush().unwrap();
        }
    }
}
