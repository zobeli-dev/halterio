//! Secret request RPCs (`crate::secret_requests`). `WatchSecretRequests` and
//! `AnswerSecretRequest` reach a chat's host over Direct Link; the account
//! relay refuses answers (`secret_requests::refuse_over_relay`), and this
//! engine never forwards one there (`EngineRpc::handle`).

use super::*;
use crate::secret_requests::{
    Answer, Ask, DEFAULT_TIMEOUT, SecretRequests,
};
use halterio_proto::secret_requests::{SecretDelivery, SecretRequestsSnapshot};
use zeroize::Zeroizing;

pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::REQUEST_SECRET | methods::WATCH_SECRET_REQUESTS | methods::ANSWER_SECRET_REQUEST
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestParams {
    chat_id: String,
    label: String,
    reason: String,
    #[serde(default)]
    placeholder: Option<String>,
    #[serde(default)]
    delivery: SecretDelivery,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct WatchParams {
    #[serde(default)]
    chat_id: Option<String>,
}

/// Never `Debug`: it carries the value.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerParams {
    chat_id: String,
    request_id: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    decline: bool,
}

pub(super) async fn dispatch(
    requests: &SecretRequests,
    method: &str,
    params: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    match method {
        methods::REQUEST_SECRET => {
            let p: RequestParams = parse_params(params)?;
            let timeout = p
                .timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(DEFAULT_TIMEOUT);
            let outcome = requests
                .request(Ask {
                    chat_id: p.chat_id,
                    label: p.label,
                    reason: p.reason,
                    placeholder: p.placeholder,
                    delivery: p.delivery,
                    timeout,
                })
                .await
                .map_err(|e| RpcError::Failed(e.to_string()))?;
            RpcReply::value(&outcome.to_json())
        }
        methods::WATCH_SECRET_REQUESTS => {
            let p: WatchParams = if params.is_null() {
                WatchParams::default()
            } else {
                parse_params(params)?
            };
            let stream = futures::stream::unfold(
                (requests.watch(), false),
                move |(mut rx, emitted)| {
                    let chat_id = p.chat_id.clone();
                    async move {
                        if emitted {
                            rx.changed().await.ok()?;
                        }
                        let snapshot = SecretRequestsSnapshot {
                            requests: rx
                                .borrow_and_update()
                                .iter()
                                .filter(|r| chat_id.as_ref().is_none_or(|c| *c == r.chat_id))
                                .cloned()
                                .collect(),
                        };
                        let value = serde_json::to_value(snapshot).ok()?;
                        Some((value, (rx, true)))
                    }
                },
            )
            .boxed();
            Ok(RpcReply::Stream(stream))
        }
        methods::ANSWER_SECRET_REQUEST => {
            let p: AnswerParams = parse_params(params)?;
            let answer = match (p.value, p.decline) {
                (_, true) => Answer::Decline,
                (Some(value), false) => Answer::Save(Zeroizing::new(value)),
                (None, false) => {
                    return Err(RpcError::Failed("value or decline is required".into()));
                }
            };
            requests
                .answer(&p.chat_id, &p.request_id, answer)
                .map_err(|e| RpcError::Failed(e.to_string()))?;
            RpcReply::value(&serde_json::json!({}))
        }
        _ => Err(RpcError::UnknownMethod(method.to_string())),
    }
}
