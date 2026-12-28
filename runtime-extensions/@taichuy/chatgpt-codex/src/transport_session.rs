use super::*;

const MAX_LIFETIME_MS: u64 = 86_400_000;
const RECEIPT_KEY: &str = "1flowbase_physical_transport_session";

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize)]
struct Identity {
    logical_session_id: String,
    generation: u64,
    worker_incarnation: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Active,
    Waiting,
    Idle,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Directive {
    logical_session_id: String,
    generation: u64,
    worker_incarnation: u64,
    task_id: String,
    #[serde(rename = "state")]
    _state: State,
    physical_deadline_unix_ms: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Drain,
    Close,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    logical_session_id: String,
    generation: u64,
    worker_incarnation: u64,
    action: Action,
    deadline_unix_ms: i64,
}

#[derive(Serialize)]
struct Receipt {
    generation: u64,
    reused: bool,
    connection_age_ms: u64,
    ttl_remaining_ms: u64,
    #[serde(flatten)]
    state: PhysicalState,
}

#[derive(Serialize)]
#[serde(tag = "physical_state", rename_all = "snake_case")]
enum PhysicalState {
    Ready,
    Faulted,
    Closed {
        close_reason: CloseReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        close_acknowledged: Option<bool>,
        closure_evidence: ClosureEvidence,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum CloseReason {
    RequestedDrain,
    RequestedClose,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum NoAck {
    Timeout,
    TransportError,
    Unknown,
}

#[derive(Serialize)]
struct ClosureEvidence {
    source: &'static str,
    identity: Identity,
    local_released: bool,
    peer_close_acknowledged: Option<bool>,
    no_ack_reason: Option<NoAck>,
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}
fn valid_id(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}
fn age_ms(created: Instant) -> u64 {
    created.elapsed().as_millis().min(MAX_LIFETIME_MS.into()) as u64
}

#[derive(Debug, Default)]
pub(super) struct Sessions {
    standalone: WebsocketState,
    worker: Option<u64>,
    active: HashMap<Identity, WebsocketState>,
    completed: HashMap<Identity, (Instant, Value)>,
}

impl Sessions {
    fn prune(&mut self) {
        // Only duplicate-control receipts expire, never outstanding release evidence.
        self.completed
            .retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
    }
    pub(super) fn admit(&mut self, input: &ProviderInvocationInput) -> Result<&mut WebsocketState> {
        let Some(value) = input.run_context.get("physical_transport_session") else {
            return Ok(&mut self.standalone);
        };
        let d: Directive = serde_json::from_value(value.clone())?;
        if !valid_id(&d.logical_session_id)
            || !valid_id(&d.task_id)
            || d.generation == 0
            || d.worker_incarnation == 0
            || d.physical_deadline_unix_ms <= unix_ms()
        {
            bail!("invalid or expired physical transport session");
        }
        let id = Identity {
            logical_session_id: d.logical_session_id,
            generation: d.generation,
            worker_incarnation: d.worker_incarnation,
        };
        self.prune();
        if self
            .worker
            .is_some_and(|worker| worker != id.worker_incarnation)
            || self.completed.contains_key(&id)
        {
            bail!("transport session identity fence rejected invocation");
        }
        self.worker = Some(id.worker_incarnation);
        let state = self.active.entry(id).or_default();
        let deadline = state
            .host
            .map_or(d.physical_deadline_unix_ms, |(_, previous)| {
                previous.min(d.physical_deadline_unix_ms)
            });
        if deadline <= unix_ms() {
            bail!("transport generation expired");
        }
        state.host = Some((d.generation, deadline));
        Ok(state)
    }

    pub(super) async fn control(&mut self, value: Value) -> Result<Value> {
        let command: Command = serde_json::from_value(value)?;
        let id = Identity {
            logical_session_id: command.logical_session_id,
            generation: command.generation,
            worker_incarnation: command.worker_incarnation,
        };
        self.prune();
        if let Some((_, receipt)) = self.completed.get(&id) {
            return Ok(receipt.clone());
        }
        let remaining = command.deadline_unix_ms.saturating_sub(unix_ms());
        if remaining <= 0 {
            bail!("transport session command deadline expired")
        }
        // Stdio is serial. Taking ownership fences this entire generation, including
        // its cursor history. No socket is reachable again after this point.
        let mut state = self
            .active
            .remove(&id)
            .context("transport session identity fence rejected command")?;
        let mut age = state.failed_age_ms.unwrap_or(0);
        let had_socket = state.failed_age_ms.is_some() || !state.websocket_sessions.is_empty();
        let mut missing = state.failed_age_ms.map(|_| NoAck::TransportError);
        let closing = async {
            for (_, mut session) in state.websocket_sessions.drain() {
                age = age.max(age_ms(session.created_at));
                if !close_peer(&mut session).await {
                    missing = Some(NoAck::TransportError);
                }
            }
        };
        // Leave time for stdio to return local evidence even if the peer never replies.
        let budget = Duration::from_millis(remaining as u64) / 2;
        if tokio::time::timeout(budget.min(Duration::from_secs(2)), closing)
            .await
            .is_err()
        {
            missing = Some(NoAck::Timeout);
        }
        drop(state);
        let ack = had_socket.then_some(missing.is_none());
        let receipt = serde_json::to_value(Receipt {
            generation: id.generation,
            reused: had_socket,
            connection_age_ms: age,
            ttl_remaining_ms: 0,
            state: PhysicalState::Closed {
                close_reason: match command.action {
                    Action::Drain => CloseReason::RequestedDrain,
                    Action::Close => CloseReason::RequestedClose,
                },
                close_acknowledged: ack,
                closure_evidence: ClosureEvidence {
                    source: "provider_local_release",
                    identity: id.clone(),
                    local_released: true,
                    peer_close_acknowledged: ack,
                    no_ack_reason: if had_socket {
                        missing
                    } else {
                        Some(NoAck::Unknown)
                    },
                },
            },
        })?;
        self.completed.insert(id, (Instant::now(), receipt.clone()));
        Ok(receipt)
    }
}

async fn close_peer<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    session: &mut ResponsesWebsocketSession<S>,
) -> bool {
    if session.stream.send(Message::Close(None)).await.is_err() {
        return false;
    }
    while let Some(Ok(frame)) = session.stream.next().await {
        if matches!(frame, Message::Close(_)) {
            return true;
        }
    }
    false
}

impl WebsocketState {
    pub(super) fn discard(&mut self, key: &str) {
        if let Some(session) = self.websocket_sessions.remove(key) {
            self.failed_age_ms = Some(
                self.failed_age_ms
                    .unwrap_or(0)
                    .max(age_ms(session.created_at)),
            );
        }
    }
    pub(super) fn attach_transport(
        &self,
        metadata: &mut Value,
        created: Instant,
        reused: bool,
        reusable: bool,
    ) {
        let Some((generation, deadline)) = self.host else {
            return;
        };
        let ttl = deadline
            .saturating_sub(unix_ms())
            .clamp(0, MAX_LIFETIME_MS as i64) as u64;
        let ready = reusable && ttl > 0;
        metadata[RECEIPT_KEY] = json!(Receipt {
            generation,
            reused,
            state: if ready {
                PhysicalState::Ready
            } else {
                PhysicalState::Faulted
            },
            connection_age_ms: age_ms(created),
            ttl_remaining_ms: if ready { ttl } else { 0 },
        });
    }
}

#[cfg(test)]
#[path = "_tests/transport_session.rs"]
mod tests;
