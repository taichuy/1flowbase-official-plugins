//! GitHub protocol only. Host owns encrypted config, identity binding and sessions.
mod config;
mod crypto;
mod eligibility;
mod remote;

use config::Config;
use runtime_extension_sdk::{AuthenticationRequest, AuthenticationResponse, MultiplexEmitter};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Failure(&'static str);
pub(crate) type Result<T> = std::result::Result<T, Failure>;

#[derive(Deserialize)]
struct Invocation {
    method: String,
    input: InvocationInput,
}
#[derive(Deserialize)]
struct InvocationInput {
    handler: String,
    config_payload: Value,
    input_payload: Value,
}

pub async fn dispatch(request: Value, emitter: MultiplexEmitter) -> Value {
    let result = async {
        let request: Invocation =
            serde_json::from_value(request).map_err(|_| Failure("github_invocation_invalid"))?;
        if request.method != "execute" || request.input.handler != "authenticate" {
            return Err(Failure("github_operation_unsupported"));
        }
        let config: Config = serde_json::from_value(request.input.config_payload)
            .map_err(|_| Failure("github_config_invalid"))?;
        config.validate()?;
        let operation: AuthenticationRequest = serde_json::from_value(request.input.input_payload)
            .map_err(|_| Failure("github_request_invalid"))?;
        execute(&config, operation, emitter).await
    }
    .await;
    match result {
        Ok(response) => json!({"ok":true,"result":response}),
        // Never forward provider response bodies, Host diagnostics, serde errors or credentials.
        Err(Failure(code)) => json!({"ok":false,"error":{"message":code}}),
    }
}

use crypto::{hash, token};
use runtime_extension_sdk::{
    AuthenticationCookie, AuthenticationExchangeClient, AuthenticationExchangeClientError,
    AuthenticationExchangeRequest, PluginEphemeralClient,
};

#[derive(serde::Serialize, Deserialize)]
struct Transaction {
    login_entry_id: String,
    callback_url: String,
    browser_hash: String,
    code_verifier: String,
    invitation_token: Option<String>,
    intent_ticket: Option<String>,
}

async fn execute(
    config: &Config,
    request: AuthenticationRequest,
    emitter: MultiplexEmitter,
) -> Result<AuthenticationResponse> {
    let callback_url = config.callback_url(&request.login_entry_id)?;
    let ephemeral = PluginEphemeralClient::new(emitter.clone());
    let cookie = |state_hash: &str, value: String, age| AuthenticationCookie {
        name: format!("flowbase_ext_auth_gh_{state_hash}"),
        value,
        max_age_seconds: Some(age),
        secure: callback_url.starts_with("https://"),
    };
    let invalid = Failure("github_request_invalid");
    match (request.method.as_str(), request.action.as_str()) {
        ("GET", "start") => {
            if request
                .query
                .keys()
                .any(|k| !matches!(k.as_str(), "invitation_token" | "intent_ticket"))
            {
                return Err(invalid);
            }
            let (state, nonce, verifier) = (token()?, token()?, token()?);
            let state_hash = hash(&state);
            let challenge = hash(&verifier);
            let tx = Transaction {
                login_entry_id: request.login_entry_id,
                callback_url: callback_url.clone(),
                browser_hash: hash(&nonce),
                code_verifier: verifier,
                invitation_token: request.query.get("invitation_token").cloned(),
                intent_ticket: request.query.get("intent_ticket").cloned(),
            };
            ephemeral
                .put(format!("oauth_tx:{state_hash}"), json!(tx), 600_000)
                .await
                .map_err(|_| Failure("github_transaction_unavailable"))?;
            let mut url = url::Url::parse("https://github.com/login/oauth/authorize").unwrap();
            url.query_pairs_mut().extend_pairs([
                ("response_type", "code"),
                ("client_id", &config.client_id),
                ("redirect_uri", &callback_url),
                ("state", &state),
                ("scope", "user:email"),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ]);
            Ok(AuthenticationResponse::Redirect {
                location: url.into(),
                set_cookies: vec![cookie(&state_hash, nonce, 600)],
            })
        }
        ("GET", "callback") => {
            const FAILED: &str = "/sign-in?auth_error=external_auth_failed";
            let Some(state) = request.query.get("state").filter(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            }) else {
                return Ok(AuthenticationResponse::Redirect {
                    location: FAILED.into(),
                    set_cookies: vec![],
                });
            };
            let state_hash = hash(state);
            let clear = cookie(&state_hash, String::new(), 0);
            let location = async {
                let nonce = request.cookies.get(&clear.name)?;
                let key = format!("oauth_tx:{state_hash}");
                let value = ephemeral.get(key.clone()).await.ok()??;
                ephemeral.delete(key).await.ok()?;
                let tx: Transaction = serde_json::from_value(value).ok()?;
                if tx.login_entry_id != request.login_entry_id
                    || tx.callback_url != callback_url
                    || tx.browser_hash != hash(nonce)
                {
                    return None;
                }
                let binding = tx.intent_ticket.is_some();
                let failed = if binding {
                    "/me/security?auth_error=verification_failed"
                } else {
                    FAILED
                };
                let code = request.query.get("code");
                if let Some(error) = request.query.get("error") {
                    return Some(
                        match (error.as_str(), code, binding) {
                            ("access_denied", None, true) => "/me/security?auth_error=cancelled",
                            ("access_denied", None, false) => "/sign-in?auth_error=cancelled",
                            _ => failed,
                        }
                        .into(),
                    );
                }
                let Some(code) = code.filter(|s| !s.is_empty()) else {
                    return Some(failed.into());
                };
                let Ok((subject_value, profile)) = remote::complete(
                    config,
                    &callback_url,
                    code,
                    &tx.code_verifier,
                    emitter.clone(),
                )
                .await
                else {
                    return Some(failed.into());
                };
                let eligible = binding
                    || eligibility::evaluate(
                        config.minimum_account_age_years,
                        &profile,
                        time::OffsetDateTime::now_utc().unix_timestamp(),
                    );
                let result = AuthenticationExchangeClient::new(emitter)
                    .execute(AuthenticationExchangeRequest {
                        subject_type: "github_user_id".into(),
                        subject_value,
                        issuer: "https://github.com".into(),
                        realm: None,
                        profile,
                        registration_eligible: eligible,
                        invitation_token: tx.invitation_token,
                        intent_ticket: tx.intent_ticket,
                    })
                    .await;
                Some(match result {
                    Ok(res) => res.redirect_path,
                    Err(AuthenticationExchangeClientError::Host(err))
                        if !eligible && err.code == "registration_ineligible" =>
                    {
                        "/sign-in?auth_error=account_too_new".into()
                    }
                    Err(AuthenticationExchangeClientError::Host(err)) => err.redirect_path,
                    Err(_) => failed.into(),
                })
            }
            .await
            .unwrap_or_else(|| FAILED.into());
            Ok(AuthenticationResponse::Redirect {
                location,
                set_cookies: vec![clear],
            })
        }
        _ => Err(invalid),
    }
}
#[cfg(test)]
#[path = "_tests/behavior.rs"]
mod behavior_tests;
