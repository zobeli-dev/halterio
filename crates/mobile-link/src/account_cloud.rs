//! Cloud computers from a signed-in phone, with no computer in between
//! (MC2, docs/design/mobile-app.md §4.10): the edge's own routes
//! (`/cloud/{org}/computers…`, edge/src/cloud/routes.ts) list, add, start and
//! stop them. The phone talks to a Cloud computer itself, over Direct Link
//! with its own account key: the computer mirrors the account device
//! directory, so no pairing is made (D-05, [`Account::pair_cloud_computer`]).
//! Whose cloud provider account they are made in is
//! [`crate::account_providers`]'s.
//!
//! Replies cross as JSON in the shape the apps already read from a
//! computer's `CloudComputers` (`{computers, available, …}`).

use halterio_proto::{PROVIDER_NEEDS_RECONNECT, PROVIDER_NOT_CONNECTED, PROVIDER_REFUSED};

use crate::account::{Account, EdgeFailure, endpoint, http, send};
use crate::{LinkError, PairedHostRecord, PairingDevice, on_runtime};

/// What stands in the way of Cloud, where the phone puts it right: Computers.
pub(crate) const CONNECT_PROVIDER: &str =
    "Cloud runs in your own cloud provider account. Connect one under Computers, then try again.";
pub(crate) const RECONNECT_PROVIDER: &str =
    "Your cloud provider no longer lets Halterio in. Reconnect it under Computers, then try again.";

/// What the phone says for an edge refusal: the edge's own sentence, unless
/// it points at the desktop's Settings pages, which a phone doesn't have.
pub(crate) fn refusal_text(code: &str, message: Option<&str>) -> String {
    match code {
        "forbidden" | "not_found" => "Cloud isn’t available for this account.".into(),
        "unauthenticated" => "Sign in to Halterio again.".into(),
        // An older edge's own limit. It says to delete one, which the phones
        // can't.
        "computer_limit" => "This account can’t have more Cloud computers. Delete one in Halterio on a computer to add another.".into(),
        _ => message
            .map(str::trim)
            .filter(|message| !message.is_empty() && !message.contains("Settings →"))
            .map_or_else(
                || {
                    match code {
                        PROVIDER_NOT_CONNECTED => CONNECT_PROVIDER,
                        PROVIDER_NEEDS_RECONNECT => RECONNECT_PROVIDER,
                        PROVIDER_REFUSED => "Your cloud provider said no, without a reason.",
                        "key_rejected" => "Your cloud provider didn’t accept that key.",
                        _ => "Halterio couldn’t do that. Try again in a moment.",
                    }
                    .to_string()
                },
                str::to_string,
            ),
    }
}

/// Whether a list (`/computers`, `/sandboxes`) that failed has an answer all
/// the same: nothing connected and no machine left, which the edge says with
/// its 503, or an edge without that list. Any other failure, also a 503
/// without the reason, passes: it says nothing about what the account has.
fn nothing_there(failure: &EdgeFailure) -> Option<Nothing> {
    let EdgeFailure::Status {
        status, code, body, ..
    } = failure
    else {
        return None;
    };
    if *status == 503 {
        return halterio_proto::nothing_connected(Some(code), body["reason"].as_str())
            .then_some(Nothing::Left);
    }
    matches!(status, 404 | 501).then_some(Nothing::Offered)
}

#[derive(Clone, Copy, PartialEq)]
enum Nothing {
    /// No provider is connected and no machine is left anywhere.
    Left,
    /// The edge doesn't have this.
    Offered,
}

/// A Cloud computer id as the edge mints it (`cc-{uuid}`), safe in a path.
fn computer_path(
    inner: &crate::account::Inner,
    id: &str,
    action: &str,
) -> Result<String, LinkError> {
    let valid = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid {
        return Err(LinkError::Failed {
            message: "That isn’t a Cloud computer.".into(),
        });
    }
    let action = if action.is_empty() {
        String::new()
    } else {
        format!("/{action}")
    };
    Ok(endpoint(
        &inner.edge_url,
        &format!("cloud/{}/computers/{id}{action}", inner.org_id),
    ))
}

/// The name this phone gets on the Cloud computer: what the edge's `pair`
/// accepts (letters, digits, space and `._-`, up to 63).
fn controller_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = cleaned.chars().take(63).collect();
    if cleaned.trim().is_empty() {
        "Phone".into()
    } else {
        cleaned.trim().to_string()
    }
}

#[uniffi::export]
impl Account {
    /// The account's Cloud computers: `{computers, limit, machines, use,
    /// available}` (`use`: [`crate::read_cloud_use`]; without it, an older
    /// edge, `limit` is how many there may be). `available` is false when no cloud provider is connected
    /// and no machine is left (`nothingLeft` then: a computer the phone still
    /// knows is gone), and on an edge without Cloud. The edge in trouble is
    /// an error: what the phone knows stays.
    pub async fn cloud_computers(&self) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = endpoint(
                &inner.edge_url,
                &format!("cloud/{}/computers", inner.org_id),
            );
            match send(http().get(url).bearer_auth(token)).await {
                Ok(mut value) => {
                    if let Some(object) = value.as_object_mut() {
                        object.insert("available".into(), true.into());
                    }
                    Ok(value.to_string())
                }
                Err(failure) => match nothing_there(&failure) {
                    Some(nothing) => Ok(serde_json::json!({
                        "computers": [], "limit": 0, "machines": [], "available": false,
                        "nothingLeft": nothing == Nothing::Left
                    })
                    .to_string()),
                    None => Err(failure.into()),
                },
            }
        })
        .await
    }

    /// Add a Cloud computer (`machine`: `default`, `large`, `xlarge`; the
    /// provider's own default when nil). It comes back `provisioning`.
    pub async fn add_cloud_computer(&self, machine: Option<String>) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = endpoint(
                &inner.edge_url,
                &format!("cloud/{}/computers", inner.org_id),
            );
            let body = match machine {
                Some(machine) => serde_json::json!({ "machine": machine }),
                None => serde_json::json!({}),
            };
            // Making the machine can take the edge a while to answer.
            let request = http()
                .post(url)
                .bearer_auth(token)
                .timeout(std::time::Duration::from_secs(120))
                .json(&body);
            Ok(send(request).await?.to_string())
        })
        .await
    }

    pub async fn start_cloud_computer(&self, id: String) -> Result<String, LinkError> {
        self.computer_action(id, "start").await
    }

    pub async fn stop_cloud_computer(&self, id: String) -> Result<String, LinkError> {
        self.computer_action(id, "stop").await
    }

    /// Let the Cloud computer `id` reach the GitHub repository a clone URL
    /// names, before the phone asks it to clone (C-02): the edge gives a Cloud
    /// computer GitHub tokens for the repositories a person's app named, and no
    /// other. A URL that isn't GitHub's needs nothing. Neither does an edge
    /// from before that rule, which has no such route.
    pub async fn allow_cloud_repo(&self, id: String, url: String) -> Result<(), LinkError> {
        let Some(repo) = halterio_proto::cloud_chats::github_full_name(&url) else {
            return Ok(());
        };
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let request = http()
                .post(computer_path(&inner, &id, "repos")?)
                .bearer_auth(token)
                .json(&serde_json::json!({ "repo": repo }));
            match send(request).await {
                Ok(_) | Err(EdgeFailure::Status { status: 404, .. }) => Ok(()),
                Err(other) => Err(other.into()),
            }
        })
        .await
    }

    /// Reach a running Cloud computer from this phone. Once the computer
    /// has been paired by anyone (its creator), no pairing is made any more
    /// (D-05): it mirrors the account device directory, so it already knows
    /// this phone's key, with a phone's scopes there
    /// (docs/design/one-connection-model.md §4). This checks that it does,
    /// with a Direct Link resume at its public URL, and returns the record
    /// the apps keep for it, as a pairing did.
    ///
    /// A computer nobody paired yet (made from this phone) gets its first
    /// pairing from this phone, through the offer the edge has it make, with
    /// every scope: that first pairing is what pins its identity at the edge
    /// (D-06), and its creator keeps it, as a desktop that made one does.
    pub async fn pair_cloud_computer(
        &self,
        id: String,
        private_key: Vec<u8>,
        device: PairingDevice,
    ) -> Result<PairedHostRecord, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let list = send(
                http()
                    .get(endpoint(
                        &inner.edge_url,
                        &format!("cloud/{}/computers", inner.org_id),
                    ))
                    .bearer_auth(token),
            )
            .await?;
            let computer = cloud_computer(&list, &id)?;
            let Some(device_id) = computer.device_id.clone() else {
                return first_pairing(&inner, &id, &private_key, device).await;
            };
            let listing = inner.directory().await?;
            let own_id = crate::account_directory::account_device_id(private_key.clone())?;
            let host_key = reachable_with_own_key(&listing, &device_id, &own_id)?;
            let identity = crate::identity(&private_key)?;
            // The computer reads the directory when the edge nudges it (the
            // phone's own entry may be seconds old): a few tries, no more,
            // since each refused handshake counts against this address.
            let mut last = None;
            for attempt in 0..RESUME_TRIES {
                if attempt > 0 {
                    tokio::time::sleep(RESUME_WAIT).await;
                }
                match halterio_remote::client::resume(&computer.address, &identity, &host_key).await {
                    Ok(link) => {
                        link.client()
                            .call(halterio_rpc::methods::ENGINE_INFO, serde_json::json!({}))
                            .await
                            .map_err(|err| LinkError::Failed { message: err.to_string() })?;
                        return Ok(PairedHostRecord {
                            host_id: device_id.clone(),
                            name: computer.name.clone(),
                            fingerprint: halterio_remote::fingerprint(&host_key),
                            host_key: host_key.to_vec(),
                            addresses: vec![computer.address.clone()],
                            scopes: halterio_remote::AccountKind::Phone
                                .cloud_computer_scopes()
                                .iter()
                                .map(|s| s.name().to_string())
                                .collect(),
                        });
                    }
                    Err(err) => last = Some(err),
                }
            }
            tracing::warn!(error = ?last, "account: the Cloud computer refused this phone's key");
            Err(LinkError::Failed {
                message: "This Cloud computer doesn’t know this phone yet. Stop and start it once so it updates, then try again.".into(),
            })
        })
        .await
    }
}

/// Cloud sandboxes (docs/design/cloud-sandboxes.md §9, §10.5): the account's
/// list and the edge's start, stop and delete, which work while the
/// sandbox's host is asleep. A session's own calls (runs, output, held
/// changes) go to its host instead.
#[uniffi::export]
impl Account {
    /// The account's sandboxes: the edge's `{sandboxes, limit, running,
    /// machines, gpu, use}` plus `available`, which is false when the edge
    /// doesn't know sandboxes (an older edge) or no cloud provider is
    /// connected. The edge in trouble is an error, as for the computers.
    pub async fn cloud_sandboxes(&self) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = endpoint(
                &inner.edge_url,
                &format!("cloud/{}/sandboxes", inner.org_id),
            );
            match send(http().get(url).bearer_auth(token)).await {
                Ok(mut value) => {
                    if let Some(object) = value.as_object_mut() {
                        object.insert("available".into(), true.into());
                    }
                    Ok(value.to_string())
                }
                Err(failure) if nothing_there(&failure).is_some() => Ok(serde_json::json!({
                    "sandboxes": [], "limit": 0, "running": 0, "machines": [], "gpu": false,
                    "available": false
                })
                .to_string()),
                Err(other) => Err(other.into()),
            }
        })
        .await
    }

    /// Wake a stopped sandbox (`POST …/{id}/start`): the edge's view, as it
    /// starts.
    pub async fn start_cloud_sandbox(&self, id: String) -> Result<String, LinkError> {
        self.sandbox_action(id, "start").await
    }

    /// Stop a sandbox now (`POST …/{id}/stop`); it wakes on the next run.
    pub async fn stop_cloud_sandbox(&self, id: String) -> Result<String, LinkError> {
        self.sandbox_action(id, "stop").await
    }

    /// Delete a sandbox (`DELETE …/{id}`). One that is gone already is no
    /// failure: the edge answers 204 for an id nobody has.
    pub async fn delete_cloud_sandbox(&self, id: String) -> Result<(), LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = sandbox_path(&inner, &id, "")?;
            match send(http().delete(url).bearer_auth(token)).await {
                Ok(_) => Ok(()),
                Err(EdgeFailure::Status {
                    status: 404, code, ..
                }) if code == "unknown_sandbox" => Ok(()),
                Err(other) => Err(other.into()),
            }
        })
        .await
    }
}

/// A sandbox id as the edge mints it (`sb-{uuid}`), safe in a path.
fn sandbox_path(
    inner: &crate::account::Inner,
    id: &str,
    action: &str,
) -> Result<String, LinkError> {
    let valid = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid {
        return Err(LinkError::Failed {
            message: "That isn’t a sandbox.".into(),
        });
    }
    let action = if action.is_empty() {
        String::new()
    } else {
        format!("/{action}")
    };
    Ok(endpoint(
        &inner.edge_url,
        &format!("cloud/{}/sandboxes/{id}{action}", inner.org_id),
    ))
}

impl Account {
    async fn sandbox_action(&self, id: String, action: &'static str) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = sandbox_path(&inner, &id, action)?;
            let request = http().post(url).bearer_auth(token);
            Ok(send(request).await?.to_string())
        })
        .await
    }

    async fn computer_action(&self, id: String, action: &'static str) -> Result<String, LinkError> {
        let inner = self.inner.clone();
        on_runtime(async move {
            let token = inner.bearer().await?;
            let url = computer_path(&inner, &id, action)?;
            let request = http()
                .post(url)
                .bearer_auth(token)
                .json(&serde_json::json!({}));
            Ok(send(request).await?.to_string())
        })
        .await
    }
}

/// Resume tries at a Cloud computer that may not have read the directory
/// yet, and the wait between them.
const RESUME_TRIES: usize = 3;
const RESUME_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// The computer's first pairing: the edge has it open an offer for this
/// phone (it refuses once the computer was paired), and the phone pairs at
/// the computer's public URL.
async fn first_pairing(
    inner: &std::sync::Arc<crate::account::Inner>,
    id: &str,
    private_key: &[u8],
    device: PairingDevice,
) -> Result<PairedHostRecord, LinkError> {
    let token = inner.bearer().await?;
    let url = computer_path(inner, id, "pair")?;
    // The computer starts its pairing listener: up to 30 s there.
    let request = http()
        .post(url)
        .bearer_auth(token)
        .timeout(std::time::Duration::from_secs(90))
        .json(&serde_json::json!({ "name": controller_name(&device.name) }));
    let reply = send(request).await?;
    let field = |name: &str| {
        reply
            .get(name)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| LinkError::Failed {
                message: "The Cloud computer didn’t make an offer. Try again.".into(),
            })
    };
    let (link, address) = (field("link")?, field("address")?);
    crate::pair_offer_at(&link, &address, private_key, device).await
}

/// A running Cloud computer as `GET …/computers` lists it. `device_id` is
/// its Direct Link id, which the edge learns at its first pairing.
#[derive(Debug, PartialEq)]
struct CloudComputer {
    device_id: Option<String>,
    address: String,
    name: String,
}

fn cloud_computer(list: &serde_json::Value, id: &str) -> Result<CloudComputer, LinkError> {
    let computer = list["computers"]
        .as_array()
        .and_then(|computers| computers.iter().find(|c| c["id"] == id))
        .ok_or_else(|| LinkError::Failed {
            message: "That isn’t one of this account’s Cloud computers.".into(),
        })?;
    let field = |name: &str| computer[name].as_str().map(str::to_string);
    match field("address") {
        Some(address) if computer["state"] == "ready" => Ok(CloudComputer {
            device_id: field("deviceId"),
            address,
            name: field("name").unwrap_or_else(|| "Cloud computer".into()),
        }),
        _ => Err(LinkError::Failed {
            message: "This Cloud computer isn’t ready yet. Start it, then try again.".into(),
        }),
    }
}

/// The Cloud computer's key, when the directory lists it and this phone
/// (so the computer has mirrored the phone) unrevoked.
fn reachable_with_own_key(
    listing: &crate::account_directory::Listing,
    device_id: &str,
    own_id: &str,
) -> Result<[u8; 32], LinkError> {
    if !listing
        .devices
        .iter()
        .any(|d| d.device_id == own_id && d.revoked_at.is_none())
    {
        return Err(LinkError::Failed {
            message: "Your Halterio account doesn’t list this phone yet. Sign in again on this phone, then try again.".into(),
        });
    }
    if !crate::account_directory::is_cloud(listing, device_id) {
        return Err(LinkError::Failed {
            message: "This Cloud computer isn’t on your account’s device list yet. Try again in a minute.".into(),
        });
    }
    crate::account_directory::relay_route(listing, device_id, own_id).ok_or_else(|| {
        LinkError::Failed {
            message: "This Cloud computer’s key couldn’t be read.".into(),
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_phone_never_points_at_the_desktops_settings() {
        // The edge's sentence stays, unless it names Settings.
        for (code, said) in [
            (
                "busy",
                "This Cloud computer is starting. Try again when that's done.",
            ),
            (
                PROVIDER_REFUSED,
                "Your cloud provider said no: Boat needs a payment method.",
            ),
        ] {
            assert_eq!(refusal_text(code, Some(said)), said);
        }
        // Except where it says to delete a Cloud computer: not on a phone.
        assert_eq!(
            refusal_text(
                "computer_limit",
                Some(
                    "You have 4 Cloud computers, the most there can be. Delete one to add another."
                )
            ),
            "This account can’t have more Cloud computers. Delete one in Halterio on a computer to add another."
        );
        let general = "Halterio couldn’t do that. Try again in a moment.";
        assert_eq!(
            refusal_text("new_code", Some("Do it in Settings → Cloud.")),
            general
        );
        assert_eq!(refusal_text("failed", None), general);
        // Without words of its own, a provider's refusal says where the
        // phone puts it right.
        assert_eq!(
            refusal_text(
                PROVIDER_NOT_CONNECTED,
                Some(halterio_proto::CLOUD_PROVIDER_NEEDED)
            ),
            CONNECT_PROVIDER
        );
        assert_eq!(
            refusal_text(PROVIDER_NEEDS_RECONNECT, None),
            RECONNECT_PROVIDER
        );
    }

    #[test]
    fn a_cloud_computer_is_reached_with_the_phone_s_own_key_not_a_pairing() {
        use base64::Engine as _;
        let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32]);
        let list = serde_json::json!({ "computers": [
            { "id": "cc-1", "name": "Cloud computer", "state": "ready", "deviceId": "box", "address": "wss://b-28655.on.boat.dev" },
            { "id": "cc-2", "state": "stopped", "deviceId": "box2", "address": "wss://c" }
        ]});
        assert_eq!(
            cloud_computer(&list, "cc-1").unwrap(),
            CloudComputer {
                device_id: Some("box".into()),
                address: "wss://b-28655.on.boat.dev".into(),
                name: "Cloud computer".into()
            }
        );
        // Never paired: the phone makes its first pairing.
        let fresh = serde_json::json!({ "computers": [{ "id": "cc-4", "state": "ready", "address": "wss://d" }] });
        assert_eq!(cloud_computer(&fresh, "cc-4").unwrap().device_id, None);
        assert!(cloud_computer(&list, "cc-2").is_err());
        assert!(cloud_computer(&list, "cc-3").is_err());
        let listing = |devices: serde_json::Value| -> crate::account_directory::Listing {
            serde_json::from_value(serde_json::json!({ "userId": "u", "devices": devices }))
                .unwrap()
        };
        let me = serde_json::json!({ "deviceId": "phone-1", "kind": "phone", "publicKey": key });
        let cloud = serde_json::json!({ "deviceId": "box", "kind": "cloud", "publicKey": key });
        assert_eq!(
            reachable_with_own_key(
                &listing(serde_json::json!([me.clone(), cloud.clone()])),
                "box",
                "phone-1"
            )
            .unwrap(),
            [7; 32]
        );
        // Not published yet, or not a Cloud computer.
        assert!(
            reachable_with_own_key(&listing(serde_json::json!([cloud])), "box", "phone-1").is_err()
        );
        assert!(
            reachable_with_own_key(&listing(serde_json::json!([me])), "box", "phone-1").is_err()
        );
    }

    #[test]
    fn a_phones_name_fits_what_the_edge_accepts() {
        assert_eq!(controller_name("iPhone de Dani"), "iPhone de Dani");
        assert_eq!(controller_name("Dani’s  iPhone 📱"), "Danis iPhone");
        assert_eq!(controller_name("📱"), "Phone");
        assert_eq!(controller_name(&"a".repeat(80)).len(), 63);
    }

    /// A raw HTTP/1.1 edge: records each request line, and answers by it.
    pub(crate) async fn edge(
        answer: fn(&str) -> (u16, String),
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let n = socket.read(&mut buffer).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buffer[..n]);
                    let line = head.lines().next().unwrap_or_default();
                    let line = line.trim_end_matches(" HTTP/1.1").to_string();
                    let (status, body) = answer(&line);
                    log.lock().unwrap().push(line);
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (url, seen)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_accounts_sandboxes_list_start_stop_and_delete_at_the_edge() {
        let (url, seen) = edge(|line| match line {
            "GET /cloud/org_1/sandboxes" => (200, r#"{"sandboxes":[{"id":"sb-1","state":"ready"}],"limit":16,"running":1,"sessionLimit":8,"machines":[],"gpu":false}"#.into()),
            "POST /cloud/org_1/sandboxes/sb-1/start" | "POST /cloud/org_1/sandboxes/sb-1/stop" => (200, r#"{"id":"sb-1","state":"stopping"}"#.into()),
            "DELETE /cloud/org_1/sandboxes/sb-1" => (204, String::new()),
            "DELETE /cloud/org_1/sandboxes/sb-gone" => (404, r#"{"error":"unknown_sandbox","message":"No such sandbox."}"#.into()),
            _ => (409, r#"{"error":"sandbox_limit","message":"16 Cloud sandboxes run at once, and all of them are busy. Stop one to start another."}"#.into()),
        })
        .await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let list: serde_json::Value =
            serde_json::from_str(&account.cloud_sandboxes().await.unwrap()).unwrap();
        assert_eq!(list["available"], true);
        assert_eq!(list["sandboxes"][0]["id"], "sb-1");
        let read = crate::cloud_sandbox_picture::account_sandboxes(list.to_string());
        assert_eq!((read.limit, read.session_limit), (16, 8));
        let stopped: serde_json::Value =
            serde_json::from_str(&account.stop_cloud_sandbox("sb-1".into()).await.unwrap())
                .unwrap();
        assert_eq!(stopped["state"], "stopping");
        account.start_cloud_sandbox("sb-1".into()).await.unwrap();
        account.delete_cloud_sandbox("sb-1".into()).await.unwrap();
        // Deleting one that is gone is no failure.
        account
            .delete_cloud_sandbox("sb-gone".into())
            .await
            .unwrap();
        // An older edge's cap keeps its sentence.
        match account.start_cloud_sandbox("sb-2".into()).await {
            Err(LinkError::Refused { code, message }) => {
                assert_eq!(code, "sandbox_limit");
                assert!(message.starts_with("16 Cloud sandboxes run at once"));
            }
            other => panic!("expected the cap, got {other:?}"),
        }
        assert!(
            account
                .stop_cloud_sandbox("sb-1/../x".into())
                .await
                .is_err()
        );
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "GET /cloud/org_1/sandboxes",
                "POST /cloud/org_1/sandboxes/sb-1/stop",
                "POST /cloud/org_1/sandboxes/sb-1/start",
                "DELETE /cloud/org_1/sandboxes/sb-1",
                "DELETE /cloud/org_1/sandboxes/sb-gone",
                "POST /cloud/org_1/sandboxes/sb-2/start",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cloud_computer_is_given_the_github_repository_it_will_clone() {
        let (url, seen) = edge(|line| match line {
            "POST /cloud/org_1/computers/cc-1/repos" => (200, r#"{"repo":"acme/app"}"#.into()),
            // An edge from before computers were given repositories one by one.
            "POST /cloud/org_1/computers/cc-2/repos" => (404, r#"{"error":"not_found"}"#.into()),
            _ => (400, r#"{"error":"bad_request","message":"No."}"#.into()),
        })
        .await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let allow = |id: &str, url: &str| account.allow_cloud_repo(id.into(), url.into());
        allow("cc-1", "https://github.com/acme/app.git")
            .await
            .unwrap();
        allow("cc-2", "git@github.com:acme/app.git").await.unwrap();
        assert!(
            allow("cc-3", "https://github.com/acme/app")
                .await
                .is_err()
        );
        // Not on GitHub: the edge hears nothing of it.
        allow("cc-1", "https://gitlab.com/acme/app.git")
            .await
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            [
                "POST /cloud/org_1/computers/cc-1/repos",
                "POST /cloud/org_1/computers/cc-2/repos",
                "POST /cloud/org_1/computers/cc-3/repos",
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edge_without_sandboxes_has_none_to_show() {
        let (url, _) = edge(|_| (404, r#"{"error":"not_found"}"#.into())).await;
        let account = Account::dev(url, "u".into(), "org_1".into());
        let list: serde_json::Value =
            serde_json::from_str(&account.cloud_sandboxes().await.unwrap()).unwrap();
        assert_eq!(list["available"], false);
        assert!(!crate::cloud_sandbox_picture::account_sandboxes(list.to_string()).available);
    }

    /// The edge's three ways of having no list, and only one says that the
    /// account's machines are gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_edge_in_trouble_is_not_an_account_without_cloud() {
        let read = |answer: fn(&str) -> (u16, String)| async move {
            let (url, _) = edge(answer).await;
            let account = Account::dev(url, "u".into(), "org_1".into());
            let json = |list: Result<String, LinkError>| {
                list.map(|list| serde_json::from_str::<serde_json::Value>(&list).unwrap())
            };
            (
                json(account.cloud_computers().await),
                json(account.cloud_sandboxes().await),
            )
        };
        let (computers, sandboxes) = read(|_| {
            (503, r#"{"error":"unavailable","message":"Connect a cloud provider.","reason":"provider_not_connected"}"#.into())
        })
        .await;
        let computers = computers.unwrap();
        assert_eq!(computers["available"], false);
        assert_eq!(computers["nothingLeft"], true);
        assert_eq!(sandboxes.unwrap()["available"], false);

        let (computers, sandboxes) = read(|_| {
            (503, r#"{"error":"unavailable","message":"Cloud is temporarily unavailable; try again."}"#.into())
        })
        .await;
        assert!(matches!(computers, Err(LinkError::Unreachable { .. })));
        assert!(matches!(sandboxes, Err(LinkError::Unreachable { .. })));

        let (computers, _) = read(|_| (404, r#"{"error":"not_found"}"#.into())).await;
        let computers = computers.unwrap();
        assert_eq!(computers["available"], false);
        assert_eq!(computers["nothingLeft"], false);
    }

    #[test]
    fn only_a_plain_id_goes_into_a_path() {
        let account = Account::dev("https://edge.example".into(), "u".into(), "org_1".into());
        assert_eq!(
            computer_path(&account.inner, "cc-1b2c", "start").unwrap(),
            "https://edge.example/cloud/org_1/computers/cc-1b2c/start"
        );
        assert!(computer_path(&account.inner, "cc-1/../../vault", "start").is_err());
        assert!(computer_path(&account.inner, "", "start").is_err());
    }
}
