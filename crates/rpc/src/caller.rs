//! Who made the call a task serves (Halterio): this device's own app or CLI,
//! an agent's `halterio mcp` server, another device through the account
//! relay, or a device paired over Direct Link.
//!
//! The IPC server knows which bearer a connection presented
//! ([`crate::ipc_auth`]): the full token (`ipc-token`, the app's and the
//! CLI's) or the agent-scoped one (`ipc-token-agent`, the only one the
//! engine hands the MCP servers it injects into agents' runs). A handler
//! that must never answer an agent, such as allowing a customization's
//! capabilities, asks [`caller`] and refuses anything but [`Caller::Local`].
//!
//! A remote call keeps its origin when an engine forwards it on
//! (`targetDeviceId`): [`crate::RpcClient`] stamps the frame with
//! [`Caller::origin`], and the next hop serves it as
//! [`Caller::served`], which is never more than either the transport it came
//! in on or the origin it carries. A call that crossed the relay once stays
//! [`Caller::Peer`] on every later hop.

use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{RpcError, RpcReply, RpcService};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// Full-token local IPC (the app, the CLI) or an in-process client.
    Local,
    /// Local IPC with the agent-scoped token: an agent's MCP server.
    Agent,
    /// Another device, through the account relay (on this hop or an
    /// earlier one).
    Peer,
    /// A device paired with this computer over Direct Link, by its paired
    /// device id.
    DirectLink { device_id: String },
}

impl Caller {
    pub fn is_local(&self) -> bool {
        matches!(self, Caller::Local)
    }

    /// Another device: through the relay or over Direct Link.
    pub fn is_remote(&self) -> bool {
        matches!(self, Caller::Peer | Caller::DirectLink { .. })
    }

    /// Through the account relay, on this hop or an earlier one.
    pub fn is_relay(&self) -> bool {
        matches!(self, Caller::Peer)
    }

    /// What a call forwarded on this caller's behalf tells the next hop.
    pub fn origin(&self) -> Option<Origin> {
        match self {
            Caller::Local | Caller::Agent => None,
            Caller::Peer => Some(Origin::Relay),
            Caller::DirectLink { device_id } => Some(Origin::DirectLink {
                device_id: device_id.clone(),
            }),
        }
    }

    /// The caller of a call that came in over `transport` stamped with
    /// `origin`: the narrower of the two. An origin only ever narrows (any
    /// sender may stamp one, so it never widens what the transport is).
    pub fn served(transport: Caller, origin: Option<&Origin>) -> Caller {
        match (transport, origin) {
            (_, Some(Origin::Relay)) | (Caller::Peer, _) => Caller::Peer,
            (direct @ Caller::DirectLink { .. }, _) => direct,
            (_, Some(Origin::DirectLink { device_id })) => Caller::DirectLink {
                device_id: device_id.clone(),
            },
            (transport, None) => transport,
        }
    }
}

/// Where a forwarded call started, carried in its frame to the next hop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Origin {
    Relay,
    #[serde(rename_all = "camelCase")]
    DirectLink {
        device_id: String,
    },
}

tokio::task_local! {
    static CALLER: Caller;
}

/// The caller of the request this task serves (`Local` when none was set:
/// the in-process app). Every remote transport sets one: the relay's
/// device room and [`as_caller`] around what it serves, Direct Link's
/// scoped service around every call.
pub fn caller() -> Caller {
    CALLER.try_with(Clone::clone).unwrap_or(Caller::Local)
}

/// Run `f` as `caller`.
pub async fn with_caller<F: Future>(caller: Caller, f: F) -> F::Output {
    CALLER.scope(caller, f).await
}

/// Run `f` as `caller`, or as the caller this task already serves when that
/// is narrower ([`Caller::served`]): a remote call stays remote.
pub async fn narrowed_to<F: Future>(caller: Caller, f: F) -> F::Output {
    let current = self::caller();
    let caller = Caller::served(caller, current.origin().as_ref());
    CALLER.scope(caller, f).await
}

/// `service`, served as `caller` whatever transport reaches it (narrowed,
/// [`narrowed_to`]): a service built for remote callers never answers as
/// [`Caller::Local`] because a transport forgot to say who called.
pub fn as_caller(caller: Caller, service: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
    struct AsCaller(Caller, Arc<dyn RpcService>);

    #[async_trait]
    impl RpcService for AsCaller {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            narrowed_to(self.0.clone(), self.1.handle(method, params)).await
        }
    }

    Arc::new(AsCaller(caller, service))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(id: &str) -> Caller {
        Caller::DirectLink {
            device_id: id.into(),
        }
    }

    #[test]
    fn an_origin_only_narrows() {
        let relay = Some(Origin::Relay);
        let phone = Some(Origin::DirectLink {
            device_id: "phone".into(),
        });
        // A call that crossed the relay is a peer on every later hop.
        assert_eq!(Caller::served(direct("ctl"), relay.as_ref()), Caller::Peer);
        assert_eq!(Caller::served(Caller::Local, relay.as_ref()), Caller::Peer);
        // A Direct Link transport stays itself; a stamp can't make it local.
        assert_eq!(Caller::served(direct("ctl"), phone.as_ref()), direct("ctl"));
        assert_eq!(Caller::served(direct("ctl"), None), direct("ctl"));
        assert_eq!(
            Caller::served(Caller::Local, phone.as_ref()),
            direct("phone")
        );
        assert_eq!(
            Caller::served(Caller::Agent, phone.as_ref()),
            direct("phone")
        );
        // The relay transport is never widened by a Direct Link stamp.
        assert_eq!(Caller::served(Caller::Peer, phone.as_ref()), Caller::Peer);
        assert_eq!(Caller::served(Caller::Local, None), Caller::Local);
        assert_eq!(Caller::served(Caller::Agent, None), Caller::Agent);
    }

    #[test]
    fn origins_round_trip_as_json() {
        let origin = Origin::DirectLink {
            device_id: "phone".into(),
        };
        let json = serde_json::to_value(&origin).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "directLink", "deviceId": "phone"})
        );
        assert_eq!(serde_json::from_value::<Origin>(json).unwrap(), origin);
        assert_eq!(
            serde_json::to_value(Origin::Relay).unwrap(),
            serde_json::json!({"kind": "relay"})
        );
    }

    #[tokio::test]
    async fn a_remote_service_is_never_local_even_unset() {
        struct Who;
        #[async_trait]
        impl RpcService for Who {
            async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
                Ok(RpcReply::Value(serde_json::json!(format!(
                    "{:?}",
                    caller()
                ))))
            }
        }
        let peer = as_caller(Caller::Peer, Arc::new(Who));
        let Ok(RpcReply::Value(who)) = peer.handle("Who", serde_json::Value::Null).await else {
            panic!("no reply");
        };
        assert_eq!(who, "Peer");
        // Served as a Direct Link device on a hop that already crossed the
        // relay: still a peer.
        let paired = as_caller(direct("phone"), Arc::new(Who));
        let Ok(RpcReply::Value(who)) =
            with_caller(Caller::Peer, paired.handle("Who", serde_json::Value::Null)).await
        else {
            panic!("no reply");
        };
        assert_eq!(who, "Peer");
    }
}
