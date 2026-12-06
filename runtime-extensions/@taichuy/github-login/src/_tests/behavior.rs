use base64::{engine::general_purpose::STANDARD, Engine};
use runtime_extension_sdk::{
    serve_io, MultiplexEnvelope, MultiplexHostMessage, MultiplexHostService, MultiplexWorkerMessage,
};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const CALLBACK: &str = "https://flow.example/api/public/auth/entries/entry-1/callback";
const SECRET: &str = "fixture-client-secret";
const CODE: &str = "fixture-private-code";
const TOKEN: &str = "fixture-access-token";
fn config() -> Value {
    json!({"client_id":"fixture-client-id","client_secret":SECRET,"public_origin":"https://flow.example/",
        "self_registration_enabled":true,"minimum_account_age_years":0})
}
fn http(value: Value) -> Value {
    json!({"result":{"status":200,"headers":{"content-type":"application/json"},
        "body_base64":STANDARD.encode(serde_json::to_vec(&value).unwrap())}})
}
async fn invoke<F>(config: Value, operation: Value, mut callback: F) -> Value
where
    F: FnMut(MultiplexHostService, Value) -> Value,
{
    tokio::task::LocalSet::new()
        .run_until(async {
            let (host, worker) = tokio::io::duplex(8192);
            let (worker_read, worker_write) = tokio::io::split(worker);
            let runner =
                tokio::task::spawn_local(serve_io(worker_read, worker_write, crate::dispatch));
            let (host_read, mut host_write) = tokio::io::split(host);
            let mut reader = BufReader::new(host_read);
            let frame = MultiplexEnvelope::new(MultiplexHostMessage::Call {
                call_id: "1".into(),
                request: json!({"method":"execute","input":{
                "handler":"authenticate","config_payload":config,"input_payload":operation}}),
            });
            host_write
                .write_all(format!("{}\n", serde_json::to_string(&frame).unwrap()).as_bytes())
                .await
                .unwrap();
            let response = loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                let frame: MultiplexEnvelope<MultiplexWorkerMessage> =
                    serde_json::from_str(&line).unwrap();
                match frame.message {
                    MultiplexWorkerMessage::Callback {
                        call_id,
                        callback_id,
                        service,
                        request,
                    } => {
                        assert!(request.get("actor_id").is_none());
                        let frame = MultiplexEnvelope::new(MultiplexHostMessage::CallbackResult {
                            call_id,
                            callback_id,
                            response: callback(service, request),
                        });
                        host_write
                            .write_all(
                                format!("{}\n", serde_json::to_string(&frame).unwrap()).as_bytes(),
                            )
                            .await
                            .unwrap();
                    }
                    MultiplexWorkerMessage::Response { response, .. } => break response,
                    other => panic!("unexpected fixture frame: {other:?}"),
                }
            };
            host_write.shutdown().await.unwrap();
            runner.await.unwrap().unwrap();
            response
        })
        .await
}
fn no_http(_: MultiplexHostService, _: Value) -> Value {
    panic!("unexpected network callback")
}
fn assert_safe(value: &Value) {
    for private in [SECRET, CODE, TOKEN, &"v".repeat(43)] {
        assert!(!value.to_string().contains(private));
    }
}

fn unix(value: &str) -> i64 {
    OffsetDateTime::parse(value, &Rfc3339)
        .unwrap()
        .unix_timestamp()
}
#[tokio::test]
async fn registration_uses_utc_calendar_anniversaries_and_february_28_leap_policy() {
    for (created, minimum, now, expected) in [
        ("2026-10-19T00:00:00Z", 0, "2026-10-19T00:00:00Z", true),
        ("2025-10-20T00:00:00Z", 1, "2026-10-19T23:59:59Z", false),
        ("2025-10-19T23:59:59Z", 1, "2026-10-19T00:00:00Z", true),
        ("2020-02-29T12:00:00Z", 1, "2021-02-27T23:59:59Z", false),
        ("2020-02-29T12:00:00Z", 1, "2021-02-28T00:00:00Z", true),
        ("2020-02-29T12:00:00Z", 4, "2024-02-28T23:59:59Z", false),
        ("2020-02-29T12:00:00Z", 4, "2024-02-29T00:00:00Z", true),
        ("2025-10-20T00:30:00+01:00", 1, "2026-10-19T00:00:00Z", true),
        ("2027-01-01T00:00:00Z", 0, "2026-10-19T00:00:00Z", false),
        ("invalid", 0, "2026-10-19T00:00:00Z", false),
        ("", 2, "2026-10-19T00:00:00Z", false),
    ] {
        assert_eq!(
            crate::eligibility::evaluate(minimum, &json!({"created_at":created}), unix(now)),
            expected
        );
    }
}
#[derive(Default)]
struct Store(std::collections::BTreeMap<String, Value>);
impl Store {
    fn service(&mut self, service: MultiplexHostService, req: Value) -> Value {
        assert!(matches!(service, MultiplexHostService::PluginEphemeralV1));
        let key = req["key"].as_str().unwrap();
        match req["operation"].as_str().unwrap() {
            "put" => {
                assert_eq!(req["ttl_ms"], 600000);
                assert!(self.0.insert(key.into(), req["value"].clone()).is_none());
            }
            "get" => {
                if let Some(value) = self.0.get(key) {
                    return json!({"result":{"value":value}});
                }
            }
            "delete" => {
                self.0.remove(key).unwrap();
            }
            _ => panic!(),
        };
        json!({"result":{}})
    }
}
async fn start(store: &mut Store, query: Value) -> (Value, Value) {
    let response = invoke(
        config(),
        json!({"login_entry_id":"entry-1","action":"start","method":"GET","query":query}),
        |s, r| store.service(s, r),
    )
    .await;
    assert_safe(&response);
    for value in query.as_object().unwrap().values() {
        assert!(!response.to_string().contains(value.as_str().unwrap()));
    }
    let result = &response["result"];
    let url = url::Url::parse(result["location"].as_str().unwrap()).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://github.com");
    assert_eq!(url.path(), "/login/oauth/authorize");
    let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(pairs.len(), 7);
    assert_eq!(pairs["scope"], "user:email");
    assert_eq!(pairs["response_type"], "code");
    assert_eq!(pairs["client_id"], "fixture-client-id");
    assert_eq!(pairs["redirect_uri"], CALLBACK);
    let state = &pairs["state"];
    let hash = crate::crypto::hash(state);
    let name = format!("flowbase_ext_auth_gh_{hash}");
    let cookie = &result["set_cookies"][0];
    assert_eq!(cookie["name"], name);
    assert_eq!(cookie["max_age_seconds"], 600);
    assert_eq!(cookie["secure"], true);
    let nonce = cookie["value"].as_str().unwrap();
    let tx = store.0[&format!("oauth_tx:{hash}")].clone();
    let verifier = tx["code_verifier"].as_str().unwrap();
    for token in [state.as_str(), nonce, verifier] {
        assert_eq!(token.len(), 43);
        assert_eq!(
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(token)
                .unwrap()
                .len(),
            32
        );
    }
    assert_ne!(state, nonce);
    assert_ne!(nonce, verifier);
    assert_ne!(state, verifier);
    assert!(!response.to_string().contains(verifier));
    assert_eq!(pairs["code_challenge_method"], "S256");
    assert_eq!(pairs["code_challenge"], crate::crypto::hash(verifier));
    assert_eq!(tx["browser_hash"], crate::crypto::hash(nonce));
    assert_eq!(tx["login_entry_id"], "entry-1");
    assert_eq!(tx["callback_url"], CALLBACK);
    (
        json!({"method":"GET","action":"callback","login_entry_id":"entry-1","query":{"state":state,"code":CODE},"cookies":{(name):nonce}}),
        tx,
    )
}
fn cleared(response: &Value, cb: &Value, path: &str) {
    assert_safe(response);
    let name = cb["cookies"].as_object().unwrap().keys().next().unwrap();
    assert_eq!(
        response,
        &json!({"ok":true,"result":{"type":"redirect","location":path,"set_cookies":[{"name":name,"value":"","max_age_seconds":0,"secure":true}]}})
    );
}
#[tokio::test]
async fn callback_exchanges_one_verified_identity_then_rejects_replay() {
    for (years, binding, error, path) in [
        (0, false, None, "/home"),
        (100, false, None, "/home"),
        (
            100,
            false,
            Some("registration_ineligible"),
            "/sign-in?auth_error=account_too_new",
        ),
        (
            0,
            false,
            Some("email_required"),
            "/sign-in?auth_error=email_required",
        ),
        (100, true, None, "/me/security"),
    ] {
        let mut store = Store::default();
        let mut q = json!({"invitation_token":"private-invite"});
        if binding {
            q["intent_ticket"] = json!("private-ticket");
        }
        let (cb, tx) = start(&mut store, q).await;
        let mut cfg = config();
        cfg["minimum_account_age_years"] = json!(years);
        cfg["self_registration_enabled"] = json!(false);
        let mut exchanges = 0;
        let host = |s, r: Value| match s {
            MultiplexHostService::PluginEphemeralV1 => store.service(s, r),
            MultiplexHostService::HttpEgressV1 => {
                assert!(store.0.is_empty());
                match r["url"].as_str().unwrap() {
                    "https://github.com/login/oauth/access_token" => {
                        let bytes = STANDARD.decode(r["body_base64"].as_str().unwrap()).unwrap();
                        let form: std::collections::BTreeMap<_, _> =
                            url::form_urlencoded::parse(&bytes).into_owned().collect();
                        assert_eq!(form["redirect_uri"], CALLBACK);
                        assert_eq!(form["code_verifier"], tx["code_verifier"]);
                        assert_eq!(form["code"], CODE);
                        assert_eq!(form["client_secret"], SECRET);
                        http(json!({"access_token":TOKEN}))
                    }

                    "https://api.github.com/user" => {
                        assert_eq!(r["headers"]["authorization"], format!("Bearer {TOKEN}"));
                        http(
                            json!({"id":42,"login":"fixture","name":"Fixture User","created_at":"2020-02-29T12:00:00Z","access_token":TOKEN,"private":SECRET}),
                        )
                    }

                    "https://api.github.com/user/emails" => {
                        http(json!([{"verified":false,"primary":true,"email":"bad"},
{"verified":true,"primary":true,"email":"good@example.test"}]))
                    }
                    _ => panic!(),
                }
            }

            MultiplexHostService::AuthenticationExchangeV1 => {
                exchanges += 1;
                assert_safe(&r);
                assert!(!r
                    .to_string()
                    .contains(tx["code_verifier"].as_str().unwrap()));
                assert_eq!(r["subject_value"], "42");
                assert_eq!(r["subject_type"], "github_user_id");
                assert_eq!(r["issuer"], "https://github.com");
                assert!(r["realm"].is_null());
                assert_eq!(r["profile"]["email"], "good@example.test");
                assert_eq!(r["profile"]["nickname"], "Fixture User");
                assert_eq!(r["invitation_token"], "private-invite");
                assert_eq!(
                    r["intent_ticket"].as_str(),
                    binding.then_some("private-ticket")
                );
                assert_eq!(r["registration_eligible"], binding || years == 0);
                if let Some(code) = error {
                    json!({"error":{"code":code,"redirect_path":format!("/sign-in?auth_error={code}")}})
                } else {
                    json!({"result":{"outcome":if binding {"bound"} else {"signed_in"},
"redirect_path":path}})
                }
            }
            _ => panic!(),
        };
        let response = invoke(cfg, cb.clone(), host).await;

        assert_eq!(exchanges, 1);
        cleared(&response, &cb, path);
        let replay = invoke(config(), cb.clone(), |s, r| store.service(s, r)).await;
        cleared(&replay, &cb, "/sign-in?auth_error=external_auth_failed");
    }
}
#[tokio::test]
async fn callback_cancellation_and_mismatches_do_not_contact_github() {
    for (case, path) in [
        ("cancel", "/sign-in?auth_error=cancelled"),
        ("binding", "/me/security?auth_error=cancelled"),
        ("ambiguous", "/me/security?auth_error=verification_failed"),
        ("cookie", "/sign-in?auth_error=external_auth_failed"),
        ("entry", "/sign-in?auth_error=external_auth_failed"),
        ("origin", "/sign-in?auth_error=external_auth_failed"),
    ] {
        let mut store = Store::default();
        let (mut cb, _) = start(
            &mut store,
            if matches!(case, "binding" | "ambiguous") {
                json!({"intent_ticket":"private-ticket"})
            } else {
                json!({})
            },
        )
        .await;
        let mut cfg = config();
        match case {
            "cookie" => {
                *cb["cookies"]
                    .as_object_mut()
                    .unwrap()
                    .values_mut()
                    .next()
                    .unwrap() = json!("wrong")
            }
            "entry" => cb["login_entry_id"] = json!("other"),
            "origin" => cfg["public_origin"] = json!("https://other.test"),
            _ => {
                cb["query"]["error"] = json!("access_denied");
                if case != "ambiguous" {
                    cb["query"].as_object_mut().unwrap().remove("code");
                }
            }
        };
        cleared(
            &invoke(cfg, cb.clone(), |s, r| store.service(s, r)).await,
            &cb,
            path,
        );
        assert!(store.0.is_empty());
    }
}
#[tokio::test]
async fn start_rejects_bad_origins_routes_and_unknown_parameters() {
    let op = json!({"method":"GET","action":"start","login_entry_id":"entry-1"});
    for origin in [
        "http://example.com",
        "https://user@host",
        "https://u:p@host",
        "https://host/path",
        "https://host/?q",
        "https://host#f",
        "file:///",
        "https://host//",
    ] {
        let mut cfg = config();
        cfg["public_origin"] = json!(origin);
        assert_eq!(invoke(cfg, op.clone(), no_http).await["ok"], false);
    }
    for origin in [
        "http://localhost:3000/",
        "http://127.0.0.1",
        "http://[::1]:8080",
    ] {
        let mut cfg = config();
        cfg["public_origin"] = json!(origin);
        let res = invoke(cfg, op.clone(), |s, r| Store::default().service(s, r)).await;
        assert_eq!(res["result"]["set_cookies"][0]["secure"], false);
    }
    for (k, v) in [
        ("login_entry_id", json!("")),
        ("login_entry_id", json!("../x")),
        ("method", json!("POST")),
        ("query", json!({"next":"evil"})),
    ] {
        let mut bad = op.clone();
        bad[k] = v;
        assert_eq!(invoke(config(), bad, no_http).await["ok"], false);
    }
}
#[path = "concurrency.rs"]
mod concurrency;
