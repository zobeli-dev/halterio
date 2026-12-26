//! `halterio remote …` (docs/design/remote-control.md §6, "Headless host"):
//! turn Direct Link on and off, pair a device from a terminal, and manage
//! paired devices, through the running engine's IPC and the local-only §5.2
//! RPCs. A headless host is set up with these alone. `connect`, `hosts` and
//! `disconnect` are the other side (RC3): this computer pairing with a host.

use std::io::{IsTerminal, Write};
use std::time::Duration;

use clap::{Parser, Subcommand};
use halterio_remote::{AuditEntry, BindMode, Scope, Scopes};
use halterio_rpc::{RpcClient, methods};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Parser)]
#[command(name = "remote")]
pub struct RemoteArgs {
    /// Print JSON (one document, or one event per line for `pair`).
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: RemoteCommand,
}

#[derive(Subcommand)]
pub enum RemoteCommand {
    /// Show whether remote access is on, where it listens, and the host key.
    Status,
    /// Turn remote access on (or re-apply it after the network changed).
    Enable {
        /// lan, tailnet, all, or one IP address. Keeps the saved one if omitted.
        #[arg(long)]
        bind: Option<BindMode>,
        /// Keeps the saved port (28655 by default) if omitted.
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
        port: Option<u16>,
        /// Don't ask before binding every interface.
        #[arg(long, short)]
        yes: bool,
    },
    /// Turn remote access off and close every connection.
    Disable,
    /// Pair a device: show a QR code and a code, then approve the request.
    Pair {
        /// Scopes to grant, comma separated. Defaults to what the device asks
        /// for, without terminal and admin.
        #[arg(long, value_parser = parse_scopes)]
        scopes: Option<Scopes>,
        /// Name to save the device under instead of the one it sends.
        #[arg(long)]
        name: Option<String>,
        /// Approve the first request without asking (for scripts). A device
        /// that typed the code instead of scanning the link is refused: its
        /// key check needs a person.
        #[arg(long)]
        approve: bool,
        /// Approve only the device with this Direct Link key (base64url, as
        /// the account directory lists it), refusing any other: a pairing
        /// offer the edge opens on a Cloud computer for one device of the
        /// account (D-05). Implies --approve.
        #[arg(long, value_parser = parse_key)]
        approve_key: Option<[u8; 32]>,
    },
    /// List paired devices, revoked ones included.
    List,
    /// Revoke a paired device: deny its calls and close its connections.
    Revoke {
        /// Device id, unique id prefix, or exact name.
        device: String,
    },
    /// Show what paired devices called, newest first.
    Audit {
        /// Only this device (id, unique id prefix, or exact name).
        device: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Pair this computer with another one, which then shows up here as a
    /// device. Run `halterio remote pair` there first.
    Connect {
        /// The `halterio://pair?…` link, or the 12-character code.
        offer: String,
        /// The other computer's `host[:port]`. With a code and no address,
        /// the one computer advertising itself on this network is used;
        /// with a link, tried before the link's own addresses.
        #[arg(long)]
        address: Option<String>,
    },
    /// List the computers this one paired with.
    Hosts,
    /// List computers with remote access on that advertise themselves on
    /// this network (mDNS).
    Nearby {
        /// Seconds to listen for them.
        #[arg(long, default_value_t = 2)]
        wait: u64,
    },
    /// Forget a computer this one paired with.
    Disconnect {
        /// Host id, unique id prefix, or exact name.
        host: String,
    },
}

fn parse_key(text: &str) -> Result<[u8; 32], String> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| "a key is 32 bytes, base64url without padding".to_string())
}

fn parse_scopes(text: &str) -> Result<Scopes, String> {
    let mut scopes = Scopes::NONE;
    for name in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let scope = Scope::EVERY
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                let every: Vec<&str> = Scope::EVERY.iter().map(|s| s.name()).collect();
                format!("unknown scope {name:?} (one of {})", every.join(", "))
            })?;
        scopes = scopes.with(scope);
    }
    if scopes.is_empty() {
        return Err("name at least one scope".into());
    }
    Ok(scopes)
}

/// `RemoteStatus`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    enabled: bool,
    bind: String,
    port: u16,
    listening: bool,
    #[serde(default)]
    addresses: Vec<String>,
    fingerprint: Option<String>,
    #[serde(default)]
    advertised: bool,
    error: Option<String>,
}

/// A `WatchNearbyHosts` row.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Nearby {
    id: String,
    name: String,
    fingerprint: String,
    addresses: Vec<String>,
    #[serde(default)]
    paired: bool,
}

/// How long `connect` with a code and no address listens for computers.
const NEARBY_WAIT: Duration = Duration::from_secs(2);

/// A `ListPairedDevices` row.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    platform: String,
    scopes: Scopes,
    #[serde(default)]
    last_seen_at: Option<u64>,
    #[serde(default)]
    revoked: bool,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    connections: usize,
}

/// A `ListRemoteHosts` row.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Host {
    id: String,
    name: String,
    fingerprint: String,
    #[serde(default)]
    addresses: Vec<String>,
    scopes: Scopes,
    state: String,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    last_connected_at: Option<u64>,
    #[serde(default)]
    error: Option<String>,
}

/// `BeginPairing`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket {
    uri: String,
    code: String,
    expires_at: u64,
}

/// One `WatchPairingRequests` item.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingView {
    pending: Option<Pending>,
    host_fingerprint: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    request_id: String,
    via: String,
    name: String,
    platform: String,
    app_version: String,
    client_fingerprint: String,
    suggested_scopes: Scopes,
    confirm_fingerprint: bool,
    expires_at: u64,
}

pub async fn run(
    ipc_port: u16,
    data_dir: &std::path::Path,
    args: RemoteArgs,
) -> anyhow::Result<()> {
    let json = args.json;
    // Ask before dialing: a refused `all` shouldn't touch the engine.
    let confirm_all = match &args.command {
        RemoteCommand::Enable {
            bind: Some(BindMode::All),
            yes,
            ..
        } => *yes || confirm_bind_all()?,
        _ => false,
    };
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "no engine listening on 127.0.0.1:{ipc_port} ({e}) — start Halterio or `halterio headless` first"
            )
        })?;
    let client = &client;
    match args.command {
        RemoteCommand::Status => {
            let reply = call(client, methods::REMOTE_STATUS, json!({})).await?;
            if json {
                print_json(&reply);
            } else {
                print!("{}", format_status(&serde_json::from_value(reply)?));
            }
        }
        RemoteCommand::Enable { bind, port, .. } => {
            let mut params = json!({ "enabled": true, "confirmAll": confirm_all });
            if let Some(bind) = bind {
                params["bind"] = json!(bind.to_string());
            }
            if let Some(port) = port {
                params["port"] = json!(port);
            }
            let reply = call(client, methods::SET_REMOTE_ACCESS, params).await?;
            let status: Status = serde_json::from_value(reply.clone())?;
            if json {
                print_json(&reply);
            } else {
                print!("{}", format_status(&status));
            }
            if !status.listening {
                anyhow::bail!(
                    "remote access is on, but the listener didn't start: {}",
                    status.error.as_deref().unwrap_or("unknown error")
                );
            }
        }
        RemoteCommand::Disable => {
            let reply = call(
                client,
                methods::SET_REMOTE_ACCESS,
                json!({ "enabled": false }),
            )
            .await?;
            if json {
                print_json(&reply);
            } else {
                println!("Remote access is off.");
            }
        }
        RemoteCommand::Pair {
            scopes,
            name,
            approve,
            approve_key,
        } => pair(client, json, scopes, name, approve, approve_key).await?,
        RemoteCommand::List => {
            let reply = call(client, methods::LIST_PAIRED_DEVICES, json!({})).await?;
            if json {
                print_json(&reply);
            } else {
                let devices: Vec<Device> = serde_json::from_value(reply["devices"].clone())?;
                print!("{}", format_devices(&devices, unix_now()));
            }
        }
        RemoteCommand::Revoke { device } => {
            let devices = list_devices(client).await?;
            let found = resolve_device(&devices, &device)?;
            call(
                client,
                methods::REVOKE_PAIRED_DEVICE,
                json!({ "deviceId": found.id }),
            )
            .await?;
            if json {
                print_json(&json!({ "ok": true, "deviceId": found.id }));
            } else {
                println!("Revoked {} ({}).", found.name, short_id(&found.id));
            }
        }
        RemoteCommand::Audit { device, limit } => {
            let devices = list_devices(client).await?;
            let device_id = match &device {
                Some(key) => Some(resolve_device(&devices, key)?.id.clone()),
                None => None,
            };
            let reply = call(
                client,
                methods::LIST_REMOTE_AUDIT,
                json!({ "deviceId": device_id }),
            )
            .await?;
            let mut entries: Vec<AuditEntry> = serde_json::from_value(reply["entries"].clone())?;
            entries.truncate(limit);
            if json {
                print_json(&json!({ "entries": entries }));
            } else {
                print!("{}", format_audit(&entries, &devices));
            }
        }
        RemoteCommand::Connect { offer, address } => connect(client, json, offer, address).await?,
        RemoteCommand::Hosts => {
            let reply = call(client, methods::LIST_REMOTE_HOSTS, json!({})).await?;
            if json {
                print_json(&reply);
            } else {
                let hosts: Vec<Host> = serde_json::from_value(reply["hosts"].clone())?;
                print!("{}", format_hosts(&hosts, unix_now()));
            }
        }
        RemoteCommand::Nearby { wait } => {
            let hosts = nearby(client, Duration::from_secs(wait)).await?;
            if json {
                print_json(&json!({ "hosts": hosts }));
            } else {
                print!("{}", format_nearby(&hosts));
            }
        }
        RemoteCommand::Disconnect { host } => {
            let reply = call(client, methods::LIST_REMOTE_HOSTS, json!({})).await?;
            let hosts: Vec<Host> = serde_json::from_value(reply["hosts"].clone())?;
            let found = resolve_host(&hosts, &host)?;
            call(
                client,
                methods::REMOVE_REMOTE_HOST,
                json!({ "hostId": found.id }),
            )
            .await?;
            if json {
                print_json(&json!({ "ok": true, "hostId": found.id }));
            } else {
                println!("Forgot {} ({}).", found.name, short_id(&found.id));
            }
        }
    }
    Ok(())
}

/// `connect`: pair with another computer and wait for its person to approve.
async fn connect(
    client: &RpcClient,
    json: bool,
    offer: String,
    address: Option<String>,
) -> anyhow::Result<()> {
    let offer = offer.trim();
    let params = if offer.starts_with("halterio://") {
        json!({ "link": offer, "address": address })
    } else {
        let address = match address {
            Some(address) => address,
            None => {
                let hosts = nearby(client, NEARBY_WAIT).await?;
                let address = pick_nearby(&hosts)?;
                if !json {
                    println!("Using {address}, found on this network.");
                }
                address
            }
        };
        json!({ "code": offer, "address": address })
    };
    let mut events = client
        .subscribe_scoped(methods::ADD_REMOTE_HOST, params)
        .await
        .map_err(|e| anyhow::anyhow!("AddRemoteHost failed: {e}"))?;
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    loop {
        let event = tokio::select! {
            _ = &mut ctrl_c => {
                // Dropping the stream closes the connection; the other
                // computer burns its offer.
                drop(events);
                if json {
                    emit("cancelled", json!({}));
                } else {
                    println!("Cancelled.");
                }
                std::process::exit(130);
            }
            event = events.recv() => event,
        };
        let Some(event) = event else {
            anyhow::bail!("the engine closed the pairing stream");
        };
        if json {
            println!("{event}");
        }
        match event["event"].as_str() {
            Some("waiting") => {
                if !json {
                    println!(
                        "Waiting for the other computer to approve…\n\
                         Check that it shows this as its key: {}",
                        event["fingerprint"].as_str().unwrap_or("?")
                    );
                }
            }
            Some("paired") => {
                if !json {
                    let host: Host = serde_json::from_value(event["host"].clone())?;
                    println!(
                        "Paired with {} ({}) with {}.",
                        host.name,
                        short_id(&host.id),
                        scope_list(host.scopes)
                    );
                }
                return Ok(());
            }
            _ => anyhow::bail!("{}", event["message"].as_str().unwrap_or("pairing failed")),
        }
    }
}

/// The computers advertised on this network, after listening for `wait`.
async fn nearby(client: &RpcClient, wait: Duration) -> anyhow::Result<Vec<Nearby>> {
    let mut rx = client
        .subscribe_scoped(methods::WATCH_NEARBY_HOSTS, json!({}))
        .await
        .map_err(|e| {
            if e.to_string().contains("unknown method") {
                anyhow::anyhow!(
                    "the running engine can't look for computers nearby; update Halterio"
                )
            } else {
                anyhow::anyhow!("WatchNearbyHosts failed: {e}")
            }
        })?;
    let mut hosts = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Some(item)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        hosts = serde_json::from_value(item["hosts"].clone())?;
    }
    Ok(hosts)
}

/// The address to pair with by code when none was given: the one unpaired
/// computer nearby.
fn pick_nearby(hosts: &[Nearby]) -> anyhow::Result<String> {
    let unpaired: Vec<&Nearby> = hosts.iter().filter(|h| !h.paired).collect();
    match unpaired.as_slice() {
        [one] => one
            .addresses
            .first()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("{} advertised no address", one.name)),
        [] => anyhow::bail!(
            "no computer on this network advertises remote access; pass its address: \
             --address <host[:port]> (`halterio remote status` there shows it)"
        ),
        several => {
            let names: Vec<String> = several
                .iter()
                .map(|h| format!("{} ({})", h.name, h.addresses.join(", ")))
                .collect();
            anyhow::bail!(
                "several computers are nearby: {}. Pick one with --address <host[:port]>",
                names.join("; ")
            )
        }
    }
}

/// What the host's `account_lock.refused` means (EC-1).
const LOCK_REFUSED: &str =
    "account lock hasn\u{2019}t approved this device; approve it on one of your devices first";

async fn call(
    client: &RpcClient,
    method: &'static str,
    params: serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    client.call(method, params).await.map_err(|e| {
        let text = e.to_string();
        if text.contains("unknown method") {
            anyhow::anyhow!("the running engine doesn't support remote access; update Halterio")
        } else {
            anyhow::anyhow!("{method} failed: {text}")
        }
    })
}

async fn list_devices(client: &RpcClient) -> anyhow::Result<Vec<Device>> {
    let reply = call(client, methods::LIST_PAIRED_DEVICES, json!({})).await?;
    Ok(serde_json::from_value(reply["devices"].clone())?)
}

fn print_json(value: &impl Serialize) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("json serializes")
    );
}

/// One ndjson event of `pair --json`.
fn emit(event: &str, mut fields: serde_json::Value) {
    fields["event"] = json!(event);
    println!("{fields}");
}

fn confirm_bind_all() -> anyhow::Result<bool> {
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("--bind all listens on every interface; pass --yes to confirm");
    }
    let yes = ask(
        "Binding every interface lets any network this machine joins reach the listener, \
         public Wi-Fi and the internet included when it has a public address. Only paired \
         devices get in, but `--bind tailnet` keeps everyone else from reaching the port. \
         Continue? [y/N] ",
    )?;
    if !yes {
        anyhow::bail!("not changed");
    }
    Ok(true)
}

/// Ask on stderr and read y/N from stdin (blocking).
fn ask(prompt: &str) -> anyhow::Result<bool> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(is_yes(&line))
}

fn is_yes(line: &str) -> bool {
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Read one y/N answer without blocking the runtime. A plain thread, not
/// `spawn_blocking`: an unanswered prompt mustn't hold up the runtime's
/// shutdown when the request goes away.
fn ask_async(prompt: String) -> tokio::sync::oneshot::Receiver<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(ask(&prompt).unwrap_or(false));
    });
    rx
}

/// What `pair` grants without `--scopes`: what the device asked for, minus
/// terminal and admin, which are granted only when named (design §5.3); the
/// platform default when nothing is left.
fn default_grant(pending: &Pending) -> Scopes {
    let asked: Scopes = pending
        .suggested_scopes
        .iter()
        .filter(|s| !matches!(s, Scope::Terminal | Scope::Admin))
        .collect();
    if asked.is_empty() {
        halterio_remote::pairing::default_scopes(&pending.platform)
    } else {
        asked
    }
}

async fn pair(
    client: &RpcClient,
    json: bool,
    scopes: Option<Scopes>,
    name: Option<String>,
    approve: bool,
    approve_key: Option<[u8; 32]>,
) -> anyhow::Result<()> {
    let approve = approve || approve_key.is_some();
    let status: Status =
        serde_json::from_value(call(client, methods::REMOTE_STATUS, json!({})).await?)?;
    if !status.listening {
        match &status.error {
            Some(error) if status.enabled => {
                anyhow::bail!("remote access is on, but the listener isn't running: {error}")
            }
            _ => anyhow::bail!("remote access is off; run `halterio remote enable` first"),
        }
    }
    let ticket: Ticket =
        serde_json::from_value(call(client, methods::BEGIN_PAIRING, json!({})).await?)?;
    let mut watch = client
        .subscribe_scoped(methods::WATCH_PAIRING_REQUESTS, json!({}))
        .await
        .map_err(|e| anyhow::anyhow!("WatchPairingRequests failed: {e}"))?;
    let host_fingerprint = status.fingerprint.clone().unwrap_or_default();

    let tty = !json && std::io::stdout().is_terminal();
    if json {
        emit(
            "offer",
            json!({
                "uri": ticket.uri,
                "code": ticket.code,
                "expiresAt": ticket.expires_at,
                "hostFingerprint": host_fingerprint,
                "addresses": status.addresses,
            }),
        );
    } else {
        println!("Scan this with the Halterio app on the device:\n");
        print!("{}", render_qr(&ticket.uri, tty)?);
        println!();
        println!("Or open:      {}", ticket.uri);
        println!("Or type code: {}", ticket.code);
        println!("Addresses:    {}", status.addresses.join(", "));
        println!("This host:    {host_fingerprint}");
        if !tty {
            println!(
                "Expires in {}. Waiting for a device…",
                countdown(ticket.expires_at, unix_now())
            );
        }
    }

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let request = loop {
        tokio::select! {
            _ = &mut ctrl_c => return cancelled(client, json, tty).await,
            item = watch.recv() => {
                let Some(item) = item else {
                    anyhow::bail!("the engine closed the pairing stream");
                };
                let view: PairingView = serde_json::from_value(item)?;
                if let Some(pending) = view.pending {
                    break (pending, view.host_fingerprint);
                }
            }
            _ = tick.tick() => {
                let now = unix_now();
                if now >= ticket.expires_at {
                    let _ = call(client, methods::CANCEL_PAIRING, json!({})).await;
                    clear_line(tty);
                    if json {
                        emit("expired", json!({}));
                    }
                    anyhow::bail!("the pairing offer expired; run `halterio remote pair` again");
                }
                if tty {
                    print!(
                        "\r\x1b[KWaiting for a device… expires in {}",
                        countdown(ticket.expires_at, now)
                    );
                    let _ = std::io::stdout().flush();
                }
            }
        }
    };
    let (pending, host_fingerprint) = request;
    clear_line(tty);
    let grant = scopes.unwrap_or_else(|| default_grant(&pending));
    if json {
        emit("request", serde_json::to_value(&pending)?);
    } else {
        print!("{}", format_request(&pending, &host_fingerprint));
    }

    // A typed code doesn't pin this host's key on the device, so someone
    // must compare it on both screens (security review R-12).
    if pending.confirm_fingerprint && approve {
        call(
            client,
            methods::REJECT_PAIRING,
            json!({ "requestId": pending.request_id }),
        )
        .await?;
        if json {
            emit("rejected", json!({ "requestId": pending.request_id }));
        }
        anyhow::bail!(
            "{} typed the code, so its key check needs a person; rejected. \
             Pair it with the link or QR code, or run `halterio remote pair` without --approve",
            pending.name
        );
    }

    // Bound to one key: anyone else who got hold of the offer is refused.
    if let Some(key) = approve_key
        && pending.client_fingerprint != halterio_remote::fingerprint(&key)
    {
        call(
            client,
            methods::REJECT_PAIRING,
            json!({ "requestId": pending.request_id }),
        )
        .await?;
        if json {
            emit("rejected", json!({ "requestId": pending.request_id }));
        }
        anyhow::bail!(
            "{} isn't the device this offer is for (key {}); rejected",
            pending.name,
            pending.client_fingerprint
        );
    }

    let approved = if approve {
        true
    } else {
        let prompt = if pending.confirm_fingerprint {
            format!(
                "Does {:?} show this host's key as {host_fingerprint}? Approve it with {}? [y/N] ",
                name.as_deref().unwrap_or(&pending.name),
                scope_list(grant)
            )
        } else {
            format!(
                "Approve {:?} with {}? [y/N] ",
                name.as_deref().unwrap_or(&pending.name),
                scope_list(grant)
            )
        };
        let mut answer = ask_async(prompt);
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(pending.expires_at.saturating_sub(unix_now()));
        loop {
            tokio::select! {
                _ = &mut ctrl_c => {
                    eprintln!();
                    return cancelled(client, json, false).await;
                }
                yes = &mut answer => break yes.unwrap_or(false),
                _ = tokio::time::sleep_until(deadline) => {
                    eprintln!();
                    let _ = call(client, methods::CANCEL_PAIRING, json!({})).await;
                    if json {
                        emit("expired", json!({}));
                    }
                    anyhow::bail!("nobody answered in time; the request expired");
                }
                item = watch.recv() => {
                    let gone = match item {
                        None => true,
                        Some(item) => serde_json::from_value::<PairingView>(item)?
                            .pending
                            .is_none_or(|p| p.request_id != pending.request_id),
                    };
                    if gone {
                        eprintln!();
                        if json {
                            emit("gone", json!({}));
                        }
                        anyhow::bail!(
                            "the request went away (the device disconnected, or it was answered elsewhere)"
                        );
                    }
                }
            }
        }
    };

    if !approved {
        call(
            client,
            methods::REJECT_PAIRING,
            json!({ "requestId": pending.request_id }),
        )
        .await?;
        if json {
            emit("rejected", json!({ "requestId": pending.request_id }));
        } else {
            println!("Rejected {}.", pending.name);
        }
        return Ok(());
    }
    // The host refuses a key its pinned account lock holds back (on a Cloud
    // computer, any key the lock doesn't approve), `--approve-key` or not
    // (EC-1); the request is rejected then.
    let reply = match client
        .call(
            methods::APPROVE_PAIRING,
            // Only reached by a person answering the prompt above when the key
            // check was asked for.
            json!({
                "requestId": pending.request_id,
                "scopes": grant,
                "fingerprintConfirmed": pending.confirm_fingerprint,
            }),
        )
        .await
    {
        Ok(reply) => reply,
        Err(halterio_rpc::RpcError::Capability(code))
            if code == halterio_rpc::capability_errors::ACCOUNT_LOCK_REFUSED =>
        {
            let reason = LOCK_REFUSED;
            if json {
                emit(
                    "rejected",
                    json!({ "requestId": pending.request_id, "reason": reason, "code": code }),
                );
            }
            anyhow::bail!("{reason}");
        }
        Err(err) => return Err(anyhow::anyhow!("{} failed: {err}", methods::APPROVE_PAIRING)),
    };
    let mut device = reply["device"].clone();
    if let Some(name) = name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        let id = device["id"].as_str().unwrap_or_default().to_string();
        let renamed = call(
            client,
            methods::UPDATE_PAIRED_DEVICE,
            json!({ "deviceId": id, "name": name }),
        )
        .await?;
        device = renamed["device"].clone();
    }
    if json {
        emit("paired", json!({ "device": device }));
    } else {
        println!(
            "Paired {} ({}) with {}.",
            device["name"].as_str().unwrap_or("?"),
            short_id(device["id"].as_str().unwrap_or("?")),
            scope_list(grant)
        );
    }
    Ok(())
}

/// Ctrl-C: close the offer so nobody can claim it after we've gone.
async fn cancelled(client: &RpcClient, json: bool, tty: bool) -> anyhow::Result<()> {
    clear_line(tty);
    let _ = call(client, methods::CANCEL_PAIRING, json!({})).await;
    if json {
        emit("cancelled", json!({}));
    } else {
        println!("Pairing cancelled.");
    }
    std::process::exit(130);
}

fn clear_line(tty: bool) {
    if tty {
        print!("\r\x1b[K");
        let _ = std::io::stdout().flush();
    }
}

// ---- formatting ----

fn format_status(status: &Status) -> String {
    let mut out = String::new();
    let state = match (status.enabled, status.listening) {
        (false, _) => "off",
        (true, true) => "on, listening",
        (true, false) => "on, NOT listening",
    };
    out += &format!("Remote access: {state}\n");
    out += &format!("Bind:          {} (port {})\n", status.bind, status.port);
    if status.enabled
        && status
            .bind
            .parse::<BindMode>()
            .is_ok_and(BindMode::is_wildcard)
    {
        out += "Warning:       listening on every network, public ones included. \
                `halterio remote enable --bind tailnet` keeps others from reaching the port.\n";
    }
    if status.listening {
        let addresses = if status.addresses.is_empty() {
            "none".to_string()
        } else {
            status.addresses.join(", ")
        };
        out += &format!("Addresses:     {addresses}\n");
        let found = if status.advertised {
            "advertised, so computers here find it by name"
        } else {
            "not advertised (no local-network address)"
        };
        out += &format!("This network:  {found}\n");
    }
    out += &format!(
        "Fingerprint:   {}\n",
        status.fingerprint.as_deref().unwrap_or("none yet")
    );
    if let Some(error) = &status.error {
        out += &format!("Error:         {error}\n");
    }
    out
}

fn format_devices(devices: &[Device], now: u64) -> String {
    if devices.is_empty() {
        return "No paired devices. Pair one with `halterio remote pair`.\n".into();
    }
    let width = devices
        .iter()
        .map(|d| d.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for device in devices {
        let state = if device.revoked {
            "revoked".to_string()
        } else if device.connections > 0 {
            format!("connected ({})", device.connections)
        } else {
            match device.last_seen_at {
                Some(at) => format!("seen {}", ago(now, at)),
                None => "never connected".into(),
            }
        };
        out += &format!(
            "{}  {:<width$}  {:<8}  {:<34}  {state}\n",
            short_id(&device.id),
            device.name,
            device.platform,
            scope_list(device.scopes),
        );
        if !device.fingerprint.is_empty() {
            out += &format!("          key {}\n", device.fingerprint);
        }
    }
    out
}

fn format_request(pending: &Pending, host_fingerprint: &str) -> String {
    let mut out = String::from("\nPairing request\n");
    out += &format!("  Device:      {} ({})\n", pending.name, pending.platform);
    out += &format!("  App:         {}\n", pending.app_version);
    out += &format!("  Fingerprint: {}\n", pending.client_fingerprint);
    if pending.confirm_fingerprint {
        out += &format!(
            "  It used the typed code. Check that the device shows this host as {host_fingerprint}.\n"
        );
    }
    out
}

fn format_audit(entries: &[AuditEntry], devices: &[Device]) -> String {
    if entries.is_empty() {
        return "No remote activity recorded.\n".into();
    }
    let name = |id: &str| {
        if id.is_empty() {
            return "-".to_string();
        }
        devices
            .iter()
            .find(|d| d.id == id)
            .map_or_else(|| short_id(id).to_string(), |d| d.name.clone())
    };
    let mut out = String::new();
    for entry in entries {
        let outcome = serde_json::to_value(entry.outcome)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        out += &format!(
            "{}  {}  {}  {outcome}",
            local_time(entry.at),
            name(&entry.device_id),
            entry.summary(),
        );
        if let Some(chat) = &entry.chat_id {
            out += &format!("  chat {}", short_id(chat));
        }
        out.push('\n');
    }
    out
}

fn format_hosts(hosts: &[Host], now: u64) -> String {
    if hosts.is_empty() {
        return "No paired computers. Pair one with `halterio remote connect`.\n".into();
    }
    let width = hosts
        .iter()
        .map(|h| h.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for host in hosts {
        let state = match (host.state.as_str(), &host.address) {
            ("connected", Some(address)) => format!("connected via {address}"),
            ("revoked", _) => "revoked by that computer".into(),
            ("refused", _) => "refused".into(),
            (state, _) => match host.last_connected_at {
                Some(at) => format!("{state}, last connected {}", ago(now, at)),
                None => state.to_string(),
            },
        };
        out += &format!(
            "{}  {:<width$}  {:<30}  {state}\n",
            short_id(&host.id),
            host.name,
            scope_list(host.scopes),
        );
        out += &format!("          key {}", host.fingerprint);
        if !host.addresses.is_empty() {
            out += &format!("  at {}", host.addresses.join(", "));
        }
        out.push('\n');
        if let Some(error) = host.error.as_deref().filter(|_| host.state != "connected") {
            out += &format!("          {error}\n");
        }
    }
    out
}

fn format_nearby(hosts: &[Nearby]) -> String {
    if hosts.is_empty() {
        return "No computer on this network advertises remote access.\n".into();
    }
    let width = hosts
        .iter()
        .map(|h| h.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for host in hosts {
        let paired = if host.paired { "  (paired)" } else { "" };
        out += &format!(
            "{}  {:<width$}  {}{paired}\n          key {}\n",
            short_id(&host.id),
            host.name,
            host.addresses.join(", "),
            host.fingerprint,
        );
    }
    out
}

/// A paired computer by id, unique id prefix, or exact name.
fn resolve_host<'a>(hosts: &'a [Host], key: &str) -> anyhow::Result<&'a Host> {
    let key = key.trim();
    if let Some(host) = hosts.iter().find(|h| h.id == key) {
        return Ok(host);
    }
    let by_name: Vec<&Host> = hosts
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case(key))
        .collect();
    let found = if by_name.is_empty() {
        hosts
            .iter()
            .filter(|h| !key.is_empty() && h.id.starts_with(key))
            .collect()
    } else {
        by_name
    };
    match found.as_slice() {
        [one] => Ok(one),
        [] => anyhow::bail!("no paired computer matches {key:?} (see `halterio remote hosts`)"),
        _ => anyhow::bail!("{key:?} matches several computers; use an id"),
    }
}

/// A device by id, unique id prefix, or exact name (case-insensitive).
/// Revoked devices only match by full id.
fn resolve_device<'a>(devices: &'a [Device], key: &str) -> anyhow::Result<&'a Device> {
    let key = key.trim();
    if let Some(device) = devices.iter().find(|d| d.id == key) {
        return Ok(device);
    }
    let live = devices.iter().filter(|d| !d.revoked);
    let by_name: Vec<&Device> = live
        .clone()
        .filter(|d| d.name.eq_ignore_ascii_case(key))
        .collect();
    let found = if by_name.is_empty() {
        live.filter(|d| !key.is_empty() && d.id.starts_with(key))
            .collect()
    } else {
        by_name
    };
    match found.as_slice() {
        [one] => Ok(one),
        [] => anyhow::bail!("no paired device matches {key:?} (see `halterio remote list`)"),
        _ => anyhow::bail!("{key:?} matches several devices; use an id"),
    }
}

fn scope_list(scopes: Scopes) -> String {
    let names: Vec<&str> = scopes.iter().map(Scope::name).collect();
    if names.is_empty() {
        "no scopes".into()
    } else {
        names.join(",")
    }
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn countdown(expires_at: u64, now: u64) -> String {
    let left = expires_at.saturating_sub(now);
    format!("{}:{:02}", left / 60, left % 60)
}

fn ago(now: u64, at: u64) -> String {
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

fn local_time(unix: u64) -> String {
    chrono::DateTime::from_timestamp(unix as i64, 0)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| unix.to_string())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The offer as a QR code, two modules per character row. On a terminal the
/// colors are explicit (black on white), so it scans on dark and light
/// themes alike; otherwise dark modules are drawn as blocks.
fn render_qr(data: &str, ansi: bool) -> anyhow::Result<String> {
    const QUIET: usize = 2;
    let code = qrcode::QrCode::new(data.as_bytes())?;
    let width = code.width();
    let colors = code.to_colors();
    let size = width + 2 * QUIET;
    let dark = |x: usize, y: usize| -> bool {
        x >= QUIET
            && y >= QUIET
            && x - QUIET < width
            && y - QUIET < width
            && colors[(y - QUIET) * width + (x - QUIET)] == qrcode::Color::Dark
    };
    let mut out = String::new();
    for y in (0..size).step_by(2) {
        let mut pen = None;
        for x in 0..size {
            let (top, bottom) = (dark(x, y), y + 1 < size && dark(x, y + 1));
            if ansi {
                // ▀ paints the top half in the foreground color, the bottom
                // half in the background color. Colors change only when needed.
                if pen != Some((top, bottom)) {
                    let color = |d: bool| if d { 16 } else { 231 };
                    out += &format!("\x1b[38;5;{}m\x1b[48;5;{}m", color(top), color(bottom));
                    pen = Some((top, bottom));
                }
                out.push('▀');
            } else {
                out.push(match (top, bottom) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                });
            }
        }
        if ansi {
            out += "\x1b[0m";
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<RemoteArgs, clap::Error> {
        RemoteArgs::try_parse_from(std::iter::once("remote").chain(args.iter().copied()))
    }

    fn device(id: &str, name: &str, revoked: bool) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            platform: "ios".into(),
            scopes: Scopes::phone(),
            last_seen_at: None,
            revoked,
            fingerprint: String::new(),
            connections: 0,
        }
    }

    #[test]
    fn enable_parses_bind_port_and_yes() {
        let args = parse(&["enable", "--bind", "all", "--port", "28700", "--yes"]).unwrap();
        let RemoteCommand::Enable { bind, port, yes } = args.command else {
            panic!("not enable");
        };
        assert_eq!(bind, Some(BindMode::All));
        assert_eq!(port, Some(28700));
        assert!(yes);

        let args = parse(&["enable", "--bind", "100.64.1.2"]).unwrap();
        let RemoteCommand::Enable { bind, port, .. } = args.command else {
            panic!("not enable");
        };
        assert_eq!(bind, Some(BindMode::Ip("100.64.1.2".parse().unwrap())));
        assert_eq!(port, None);

        assert!(parse(&["enable", "--bind", "wifi"]).is_err());
        assert!(parse(&["enable", "--port", "0"]).is_err());
    }

    #[test]
    fn json_is_accepted_after_the_subcommand() {
        assert!(parse(&["list", "--json"]).unwrap().json);
        assert!(parse(&["--json", "status"]).unwrap().json);
        assert!(!parse(&["status"]).unwrap().json);
    }

    #[test]
    fn pair_parses_scopes() {
        let args = parse(&["pair", "--scopes", "observe, Drive,terminal", "--approve"]).unwrap();
        let RemoteCommand::Pair {
            scopes, approve, ..
        } = args.command
        else {
            panic!("not pair");
        };
        assert_eq!(
            scopes,
            Some(
                [Scope::Observe, Scope::Drive, Scope::Terminal]
                    .into_iter()
                    .collect()
            )
        );
        assert!(approve);
        assert!(parse(&["pair", "--scopes", "root"]).is_err());
        let key = "A".repeat(43);
        let RemoteCommand::Pair { approve_key, .. } =
            parse(&["pair", "--approve-key", &key]).unwrap().command
        else {
            panic!("not pair");
        };
        assert_eq!(approve_key, Some([0; 32]));
        assert!(parse(&["pair", "--approve-key", "short"]).is_err());
        assert!(parse(&["pair", "--scopes", ","]).is_err());
    }

    #[test]
    fn default_grant_drops_terminal_and_admin() {
        let mut pending = Pending {
            request_id: "r".into(),
            via: "qr".into(),
            name: "Mac".into(),
            platform: "macos".into(),
            app_version: "0.2.0".into(),
            client_fingerprint: "a-b-c-d".into(),
            suggested_scopes: Scopes::computer().with(Scope::Terminal).with(Scope::Admin),
            confirm_fingerprint: false,
            expires_at: 0,
        };
        assert_eq!(default_grant(&pending), Scopes::computer());
        pending.suggested_scopes = Scopes::NONE.with(Scope::Admin);
        pending.platform = "ios".into();
        assert_eq!(default_grant(&pending), Scopes::phone());
    }

    #[test]
    fn devices_resolve_by_id_prefix_or_name() {
        let devices = vec![
            device("abc123", "iPhone", false),
            device("abd456", "iPad", false),
            device("ffe789", "Old phone", true),
        ];
        assert_eq!(resolve_device(&devices, "abc123").unwrap().id, "abc123");
        assert_eq!(resolve_device(&devices, "abd").unwrap().id, "abd456");
        assert_eq!(resolve_device(&devices, "iphone").unwrap().id, "abc123");
        assert!(resolve_device(&devices, "ab").is_err());
        assert!(resolve_device(&devices, "").is_err());
        // Revoked devices only by full id.
        assert!(resolve_device(&devices, "Old phone").is_err());
        assert_eq!(resolve_device(&devices, "ffe789").unwrap().id, "ffe789");
    }

    #[test]
    fn status_formats() {
        let status: Status = serde_json::from_value(json!({
            "enabled": true, "bind": "tailnet", "port": 28655, "listening": true,
            "addresses": ["100.64.1.2:28655"], "fingerprint": "amber-bolt-cedar-dune",
        }))
        .unwrap();
        assert_eq!(
            format_status(&status),
            "Remote access: on, listening\n\
             Bind:          tailnet (port 28655)\n\
             Addresses:     100.64.1.2:28655\n\
             This network:  not advertised (no local-network address)\n\
             Fingerprint:   amber-bolt-cedar-dune\n"
        );
        let status: Status = serde_json::from_value(json!({
            "enabled": false, "bind": "lan", "port": 28655, "listening": false,
            "addresses": [], "fingerprint": null,
        }))
        .unwrap();
        assert_eq!(
            format_status(&status),
            "Remote access: off\nBind:          lan (port 28655)\nFingerprint:   none yet\n"
        );
        let status: Status = serde_json::from_value(json!({
            "enabled": true, "bind": "all", "port": 28655, "listening": true,
            "addresses": [], "fingerprint": null,
        }))
        .unwrap();
        assert!(
            format_status(&status).contains("Warning:       listening on every network"),
            "{}",
            format_status(&status)
        );
    }

    #[test]
    fn devices_format() {
        let rows: Vec<Device> = serde_json::from_value(json!([
            { "id": "0123456789", "name": "iPhone", "platform": "ios",
              "publicKey": "x", "scopes": ["observe", "drive", "review"],
              "createdAt": 1, "lastSeenAt": 1_000, "fingerprint": "a-b-c-d", "connections": 0 },
            { "id": "fedcba9876", "name": "Studio Mac", "platform": "macos",
              "publicKey": "x", "scopes": ["observe"], "createdAt": 1,
              "fingerprint": "e-f-g-h", "connections": 2 },
            { "id": "5555555555", "name": "Gone", "platform": "android",
              "publicKey": "x", "scopes": ["observe"], "createdAt": 1, "revoked": true,
              "fingerprint": "i-j-k-l", "connections": 0 },
        ]))
        .unwrap();
        let text = format_devices(&rows, 1_000 + 7_200);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6, "{text}");
        assert!(lines[0].starts_with("01234567  iPhone      ios       observe,drive,review"));
        assert!(lines[0].ends_with("seen 2h ago"), "{text}");
        assert_eq!(lines[1], "          key a-b-c-d");
        assert!(lines[2].ends_with("connected (2)"), "{text}");
        assert!(lines[4].ends_with("revoked"), "{text}");
        assert!(format_devices(&[], 0).contains("halterio remote pair"));
    }

    #[test]
    fn audit_formats_with_device_names() {
        let entries: Vec<AuditEntry> = serde_json::from_value(json!([
            { "at": 0, "deviceId": "abc123", "method": "QueueCommand",
              "chatId": "chat-1234567890", "outcome": "ok" },
            { "at": 0, "deviceId": "zzz999999", "method": "OpenTerminal", "outcome": "denied" },
        ]))
        .unwrap();
        let text = format_audit(&entries, &[device("abc123", "iPhone", false)]);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].ends_with("iPhone  QueueCommand  ok  chat chat-123"),
            "{text}"
        );
        assert!(
            lines[1].ends_with("zzz99999  OpenTerminal  denied"),
            "{text}"
        );
        assert_eq!(format_audit(&[], &[]), "No remote activity recorded.\n");

        let events: Vec<AuditEntry> = serde_json::from_value(json!([
            { "at": 0, "deviceId": "abc123", "outcome": "ok", "event": "connected",
              "address": "192.168.1.9" },
            { "at": 0, "deviceId": "", "outcome": "denied", "event": "blocked",
              "address": "10.0.0.7" },
        ]))
        .unwrap();
        let text = format_audit(&events, &[device("abc123", "iPhone", false)]);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].ends_with("iPhone  connected from 192.168.1.9  ok"),
            "{text}"
        );
        assert!(
            lines[1].ends_with("-  blocked from 10.0.0.7 after failed handshakes  denied"),
            "{text}"
        );
    }

    #[test]
    fn connect_parses_an_offer_and_an_address() {
        let args = parse(&["connect", "ABCD-EFGH-JKMN", "--address", "10.0.0.2"]).unwrap();
        let RemoteCommand::Connect { offer, address } = args.command else {
            panic!("not connect");
        };
        assert_eq!(offer, "ABCD-EFGH-JKMN");
        assert_eq!(address.as_deref(), Some("10.0.0.2"));
        assert!(parse(&["connect"]).is_err());
    }

    #[test]
    fn a_code_alone_uses_the_one_unpaired_computer_nearby() {
        let row = |id: &str, name: &str, addr: &str, paired: bool| Nearby {
            id: id.into(),
            name: name.into(),
            fingerprint: "1a2b-3c4d-5e6f-7a8b".into(),
            addresses: vec![addr.into()],
            paired,
        };
        let studio = row("host-1", "Studio", "10.0.0.2:28655", false);
        let attic = row("host-2", "Attic", "10.0.0.3:28655", true);
        assert_eq!(pick_nearby(&[studio, attic]).unwrap(), "10.0.0.2:28655");
        let err = pick_nearby(&[row("host-2", "Attic", "10.0.0.3:28655", true)]).unwrap_err();
        assert!(err.to_string().contains("--address"), "{err}");
        let err = pick_nearby(&[
            row("host-1", "Studio", "10.0.0.2:28655", false),
            row("host-3", "Den", "10.0.0.4:28655", false),
        ])
        .unwrap_err();
        assert!(err.to_string().contains("Studio (10.0.0.2:28655)"), "{err}");
        assert!(parse(&["connect", "ABCD-EFGH-JKMN"]).is_ok());
        let args = parse(&["nearby", "--wait", "5"]).unwrap();
        assert!(matches!(args.command, RemoteCommand::Nearby { wait: 5 }));
        assert_eq!(
            format_nearby(&[row("host-2abcdefgh", "Attic", "10.0.0.3:28655", true)]),
            "host-2ab  Attic  10.0.0.3:28655  (paired)\n          key 1a2b-3c4d-5e6f-7a8b\n"
        );
    }

    #[test]
    fn hosts_format_and_resolve() {
        let hosts: Vec<Host> = serde_json::from_value(json!([
            { "id": "0123456789", "name": "Studio", "fingerprint": "a-b-c-d",
              "addresses": ["10.0.0.2:28655"], "scopes": ["observe", "drive"],
              "pairedAt": 1, "state": "connected", "address": "10.0.0.2:28655" },
            { "id": "fedcba9876", "name": "VPS", "fingerprint": "e-f-g-h",
              "addresses": [], "scopes": ["observe"], "pairedAt": 1,
              "lastConnectedAt": 1_000, "state": "offline", "error": "timed out" },
        ]))
        .unwrap();
        let text = format_hosts(&hosts, 1_000 + 120);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].ends_with("connected via 10.0.0.2:28655"), "{text}");
        assert_eq!(lines[1], "          key a-b-c-d  at 10.0.0.2:28655");
        assert!(
            lines[2].ends_with("offline, last connected 2m ago"),
            "{text}"
        );
        assert_eq!(lines[4], "          timed out");
        assert_eq!(resolve_host(&hosts, "vps").unwrap().id, "fedcba9876");
        assert_eq!(resolve_host(&hosts, "0123").unwrap().id, "0123456789");
        assert!(resolve_host(&hosts, "nope").is_err());
        assert!(format_hosts(&[], 0).contains("halterio remote connect"));
    }

    #[test]
    fn small_formatters() {
        assert_eq!(countdown(400, 100), "5:00");
        assert_eq!(countdown(100, 400), "0:00");
        assert_eq!(
            scope_list(Scopes::computer()),
            "observe,drive,review,workspace"
        );
        assert!(is_yes(" Y\n") && is_yes("yes") && !is_yes("") && !is_yes("no"));
    }

    #[test]
    fn qr_is_square_with_a_quiet_zone() {
        let text = render_qr("halterio://pair?v=1&d=dev-1", false).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let size = lines[0].chars().count();
        assert!(lines.iter().all(|l| l.chars().count() == size));
        assert_eq!(lines.len(), size.div_ceil(2));
        // Two blank columns and one blank row pair around the code.
        assert!(lines[0].chars().all(|c| c == ' '));
        assert!(lines[1].starts_with("  ") && lines[1].ends_with("  "));
        // A finder pattern's top edge.
        assert!(lines[1].contains("█▀▀▀▀▀█"), "{text}");

        let ansi = render_qr("halterio://pair?v=1&d=dev-1", true).unwrap();
        assert!(ansi.contains("\x1b[38;5;16m"));
        assert_eq!(ansi.lines().count(), lines.len());
    }
}
