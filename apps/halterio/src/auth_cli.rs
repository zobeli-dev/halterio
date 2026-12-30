//! `halterio login` / `halterio logout` / `halterio status` — the standalone auth surface.
//!
//! Sign-in used to live only inside `halterio headless`, coupling authentication to
//! the long-running daemon. These commands work on the persisted session
//! (`{data_dir}/session.json`) and exit, so a service-managed `halterio headless`
//! only ever *loads* credentials. While an engine is running it owns the session
//! (WorkOS refresh tokens are single-use and rotate on every refresh), so login
//! and logout take the same data-dir lock the engine holds and refuse politely
//! when it is busy.

use std::io::IsTerminal;

use halterio_engine::boot_hold::{self, BootAction, BootStatus, HoldReason};
use halterio_engine::{
    AuthState, Engine, EngineConfig, InstanceLock, WorkspaceScope, installation, workspace_choice,
};
use halterio_rpc::methods;

#[derive(Debug, PartialEq, Eq)]
struct AccountStatus {
    mode: &'static str,
    auth: String,
    healthy: bool,
}

/// `stays_local`: the person chose Local over the synced workspace their
/// sign-in opens ([`halterio_engine::workspace_choice`]).
fn account_status(scope: WorkspaceScope, auth: &AuthState, stays_local: bool) -> AccountStatus {
    match scope {
        WorkspaceScope::Local => match auth {
            AuthState::SignedOut => AccountStatus {
                mode: "local only",
                auth: "signed out (optional in local-only mode)".into(),
                healthy: true,
            },
            AuthState::NeedsOrganization { user } => AccountStatus {
                mode: "local only",
                auth: format!(
                    "signed in as {}; finish workspace setup to enable sync",
                    user.email
                ),
                healthy: true,
            },
            AuthState::SignedIn { user, .. } => AccountStatus {
                mode: "local only",
                auth: if stays_local {
                    format!(
                        "signed in as {}; staying in Local until you open the synced workspace",
                        user.email
                    )
                } else {
                    format!(
                        "signed in as {}; the next start opens the synced workspace, and \
                         Local sessions stay on this computer",
                        user.email
                    )
                },
                healthy: true,
            },
        },
        WorkspaceScope::Development => AccountStatus {
            mode: "development",
            auth: "dev mode (bearer = user id)".into(),
            healthy: true,
        },
        WorkspaceScope::Synced => match auth {
            AuthState::SignedIn { user, org_id } => AccountStatus {
                mode: "synced",
                auth: format!(
                    "signed in as {}{}",
                    user.email,
                    org_id
                        .as_ref()
                        .map(|org| format!(" (workspace {org})"))
                        .unwrap_or_default()
                ),
                healthy: true,
            },
            AuthState::NeedsOrganization { user } => AccountStatus {
                mode: "synced",
                auth: format!(
                    "signed in as {} but no workspace selected — run `halterio login`",
                    user.email
                ),
                healthy: false,
            },
            AuthState::SignedOut => AccountStatus {
                mode: "synced",
                auth: "saved session is no longer valid — run `halterio login`".into(),
                healthy: false,
            },
        },
    }
}

/// `halterio login`: authenticate via the paste-code flow (and workspace
/// onboarding), persist `session.json`, and exit.
pub async fn login(config: EngineConfig) -> anyhow::Result<()> {
    halterio_rpc::private_fs::secure_data_dir(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign in")?;
    let auth = Engine::build_auth(&config).await;
    if let Some(runner) = auth.runner_identity() {
        println!(
            "This is a Cloud device ({}) — it authenticates with its enrolled key; there is nothing to sign in to.",
            runner.device_id()
        );
        return Ok(());
    }
    if !auth.workos_enabled() {
        println!("Auth is in dev mode (no WorkOS client id) — there is nothing to sign in to.");
        return Ok(());
    }
    if let AuthState::SignedIn { user, org_id } = auth.state() {
        println!(
            "Already signed in as {}{}.",
            user.email,
            org_id
                .map(|org| format!(" (workspace {org})"))
                .unwrap_or_default()
        );
        println!("Run `halterio logout` first to switch accounts.");
        // Asking for sync is choosing it over Local.
        workspace_choice::forget(&config.data_dir)?;
        println!("The next engine start will use the synced workspace.");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        anyhow::bail!("halterio login needs an interactive terminal");
    }
    halterio_engine::terminal_sign_in(&auth).await?;
    match auth.state() {
        AuthState::SignedIn { user, org_id } => {
            println!(
                "\nSigned in as {}{}.",
                user.email,
                org_id
                    .map(|org| format!(" (workspace {org})"))
                    .unwrap_or_default()
            );
            workspace_choice::forget(&config.data_dir)?;
            println!(
                "Sync is ready. Start or restart Halterio to open the synced workspace; existing local sessions will stay local."
            );
        }
        // terminal_sign_in only returns Ok once signed in; keep an honest fallback.
        _ => println!("Sign-in did not complete."),
    }
    Ok(())
}

/// `halterio logout`: remove the persisted session.
pub async fn logout(config: EngineConfig) -> anyhow::Result<()> {
    halterio_rpc::private_fs::secure_data_dir(&config.data_dir)?;
    let _lock = engine_lock(&config, "sign out")?;
    let auth = Engine::build_auth(&config).await;
    if let Some(runner) = auth.runner_identity() {
        println!(
            "This is a Cloud device ({}) — it has no session to sign out of. Delete it from Settings → Cloud on another device instead.",
            runner.device_id()
        );
        return Ok(());
    }
    if !auth.workos_enabled() {
        // Dev mode has no live session, but clear any stale session.json from a
        // previous WorkOS-mode run so the next real run starts signed out.
        auth.sign_out();
        println!("Auth is in dev mode — cleared any stale saved session.");
        println!("The next engine start will remain in development mode.");
        return Ok(());
    }
    match auth.state() {
        AuthState::SignedOut => {
            // Also remove malformed or stale files that could not be loaded.
            auth.sign_out();
            println!("No valid saved session; cleared any stale session file.");
        }
        state => {
            let email = state
                .user()
                .map(|u| u.email.clone())
                .unwrap_or_else(|| "<unknown>".into());
            auth.sign_out();
            println!(
                "Signed out {email} — removed {}.",
                config.data_dir.join("session.json").display()
            );
        }
    }
    println!("The next engine start will use the local-only workspace.");
    Ok(())
}

/// `halterio status`: report the fixed scope a new engine would select, optional
/// auth, and engine liveness. Local-only is a healthy signed-out state.
pub async fn status(config: EngineConfig) -> anyhow::Result<()> {
    let auth = Engine::build_auth(&config).await;
    let next_scope = Engine::initial_workspace_scope(&auth);
    let scope = live_engine_scope(config.ipc_port, &config.data_dir)
        .await
        .unwrap_or(next_scope);
    let stays_local = workspace_choice::stays_local(&config.data_dir);
    let account = account_status(scope, &auth.state(), stays_local);
    println!("Data dir: {}", config.data_dir.display());
    println!("Edge:     {}", config.edge_url);
    if let Some(runner) = auth.runner_identity() {
        println!(
            "Runner:   Cloud device {} (org {}, user {})",
            runner.device_id(),
            runner.org_id(),
            runner.user_id()
        );
    }
    println!("Mode:     {}", account.mode);
    println!("Auth:     {}", account.auth);
    let held = match live_boot_status(config.ipc_port, &config.data_dir).await {
        Some(live) => live.held,
        None => boot_hold::kept_for(&config.data_dir, next_scope),
    };
    if let Some(reason) = held {
        println!("Work:     {}", held_line(reason));
    }
    match InstanceLock::holder(&config.data_dir) {
        Some(pid) => println!("Engine:   running (pid {pid})"),
        None => println!("Engine:   not running"),
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], config.ipc_port));
    let ipc = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500));
    println!(
        "IPC:      {} 127.0.0.1:{}",
        if ipc.is_ok() {
            "listening on"
        } else {
            "not listening on"
        },
        config.ipc_port
    );
    if !account.healthy {
        std::process::exit(1);
    }
    Ok(())
}

/// Prefer the immutable scope of a live runtime. Falling back to the next-boot
/// derivation is correct when no engine is listening and tolerant of old
/// daemons that predate EngineInfo.
async fn live_engine_scope(ipc_port: u16, data_dir: &std::path::Path) -> Option<WorkspaceScope> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .ok()?;
    let value = client
        .call(halterio_rpc::methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .ok()?;
    serde_json::from_value::<halterio_engine::EngineInfo>(value)
        .ok()
        .map(|info| info.workspace_scope)
}

/// What the running engine left alone at its start; `None` without one, or
/// from an engine that doesn't know.
async fn live_boot_status(ipc_port: u16, data_dir: &std::path::Path) -> Option<BootStatus> {
    let client = halterio_rpc::connect_ipc(ipc_port, Some(data_dir))
        .await
        .ok()?;
    let value = client
        .call(methods::BOOT_STATUS, serde_json::json!({}))
        .await
        .ok()?;
    serde_json::from_value(value).ok()
}

fn held_line(reason: HoldReason) -> &'static str {
    match reason {
        HoldReason::Copy => {
            "waiting; this data folder was copied or moved. `halterio resume` makes it this \
             computer’s own and starts what waits"
        }
        HoldReason::Asked => {
            "waiting; Halterio opened without resuming. `halterio resume` starts what waits"
        }
        HoldReason::Local => {
            "waiting; Local was opened from the synced workspace. `halterio resume` starts what \
             waits"
        }
    }
}

/// `halterio resume`: what the app's “Start waiting work” and “This is my
/// Halterio now” do, for a computer without the app.
pub async fn resume(config: EngineConfig) -> anyhow::Result<()> {
    let data_dir = &config.data_dir;
    if let Ok(client) = halterio_rpc::connect_ipc(config.ipc_port, Some(data_dir)).await {
        client
            .call(
                methods::BOOT_ACT,
                serde_json::json!({ "action": BootAction::Release }),
            )
            .await
            .map_err(|e| anyhow::anyhow!("the running engine couldn’t start waiting work: {e}"))?;
        println!("Scheduled messages, goals, automations and retries run again.");
        return Ok(());
    }
    halterio_rpc::private_fs::secure_data_dir(data_dir)?;
    let _lock = engine_lock(&config, "change this")?;
    installation::adopt(data_dir)?;
    boot_hold::let_go(data_dir)?;
    println!("The next start of Halterio picks its work back up.");
    Ok(())
}

/// The same exclusive data-dir lock the engine holds for its lifetime: taken for
/// the whole login/logout mutation so we never rotate or delete a session out
/// from under a running engine (whose in-memory copy would fight back — the next
/// token refresh re-persists it).
fn engine_lock(config: &EngineConfig, verb: &str) -> anyhow::Result<InstanceLock> {
    InstanceLock::acquire(&config.data_dir).map_err(|err| {
        anyhow::anyhow!(
            "{err}\nCannot {verb} while an engine is running — stop it first \
             (`halterio daemon stop`, or quit the Halterio app), or use the running UI instead."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_engine::{AuthUser, HarnessId};

    fn config(data_dir: &std::path::Path) -> EngineConfig {
        EngineConfig {
            data_dir: data_dir.to_path_buf(),
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            ipc_port: 0,
            default_harness: HarnessId::Mock,
            org_id: None,
            workos_client_id: Some("client_test".into()),
        }
    }

    #[test]
    fn signed_out_local_status_is_healthy() {
        let status = account_status(WorkspaceScope::Local, &AuthState::SignedOut, false);
        assert_eq!(status.mode, "local only");
        assert_eq!(status.auth, "signed out (optional in local-only mode)");
        assert!(status.healthy);
    }

    #[test]
    fn synced_status_still_requires_a_complete_account() {
        let user = AuthUser {
            id: "user-1".into(),
            email: "user@example.com".into(),
            name: None,
        };
        assert!(
            !account_status(
                WorkspaceScope::Synced,
                &AuthState::NeedsOrganization { user: user.clone() },
                false,
            )
            .healthy
        );
        assert!(
            account_status(
                WorkspaceScope::Synced,
                &AuthState::SignedIn {
                    user,
                    org_id: Some("org-1".into()),
                },
                false,
            )
            .healthy
        );
    }

    const SESSION: &str = r#"{"refreshToken":"refresh-1","user":{"id":"user-1","email":"user@example.com"},"orgId":"org-1"}"#;

    #[tokio::test]
    async fn status_tells_a_pending_switch_from_staying_in_local() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        std::fs::write(dir.path().join("session.json"), SESSION).unwrap();
        let auth = Engine::build_auth(&config).await;
        let line = |stays| account_status(WorkspaceScope::Local, &auth.state(), stays).auth;
        assert!(line(false).contains("the next start opens the synced workspace"));
        assert!(line(false).contains("Local sessions stay on this computer"));
        assert!(line(true).contains("staying in Local"));

        // The choice decides the next start, until a login or logout.
        workspace_choice::open_local(dir.path()).unwrap();
        assert_eq!(Engine::initial_workspace_scope(&auth), WorkspaceScope::Local);
        login(config.clone()).await.unwrap();
        assert_eq!(
            Engine::initial_workspace_scope(&auth),
            WorkspaceScope::Synced
        );
        workspace_choice::open_local(dir.path()).unwrap();
        logout(config.clone()).await.unwrap();
        assert!(!workspace_choice::stays_local(dir.path()));
    }

    #[tokio::test]
    async fn resume_without_an_engine_lets_the_next_start_resume() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens there.
        let config = EngineConfig {
            ipc_port: 1,
            ..config(dir.path())
        };
        boot_hold::keep(dir.path(), HoldReason::Asked).unwrap();
        resume(config).await.unwrap();
        assert_eq!(boot_hold::kept(dir.path()), None);
        assert_eq!(
            installation::check(dir.path()),
            installation::Standing::Ours
        );
    }

    #[cfg(unix)]
    #[test]
    fn login_and_logout_lock_out_a_running_engine() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let _engine = InstanceLock::acquire(dir.path()).unwrap();

        for verb in ["sign in", "sign out"] {
            let error = engine_lock(&config, verb).unwrap_err().to_string();
            assert!(error.contains("while an engine is running"));
            assert!(error.contains("stop it first"));
        }
    }

    #[tokio::test]
    async fn logout_makes_the_next_engine_start_local() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let session = dir.path().join("session.json");
        std::fs::write(
            &session,
            r#"{"refreshToken":"refresh-1","user":{"id":"user-1","email":"user@example.com"},"orgId":"org-1"}"#,
        )
        .unwrap();
        let before = Engine::build_auth(&config).await;
        assert_eq!(
            Engine::initial_workspace_scope(&before),
            WorkspaceScope::Synced
        );

        logout(config.clone()).await.unwrap();

        assert!(!session.exists());
        let after = Engine::build_auth(&config).await;
        assert_eq!(
            Engine::initial_workspace_scope(&after),
            WorkspaceScope::Local
        );
    }
}
