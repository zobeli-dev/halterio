//! Design canvas RPCs (`crate::design`). `ReadDesignAsset`,
//! `WriteDesignExport` and `WriteDesignCanvas` are in `forwardable` so the
//! Design surface can load (export into, arrange) a remote checkout; the broker
//! methods are local only and the device-room relay refuses them
//! (`design::refuse_over_relay`).

use super::*;
use crate::design::{self, DesignError, DesignResponse, Report, Viewport};

pub(super) use crate::design::is_method as handles;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssetParams {
    chat_id: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportParams {
    chat_id: String,
    path: String,
    base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CanvasParams {
    chat_id: String,
    text: String,
    /// The hash of the file the caller read; absent or `null`: none.
    #[serde(default)]
    expected_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenParams {
    chat_id: String,
    #[serde(default)]
    path: Option<String>,
    /// Show the project canvas; `path` is then optional.
    #[serde(default)]
    canvas: bool,
    #[serde(default)]
    viewport: Option<Viewport>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreenshotParams {
    chat_id: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    viewport: Option<Viewport>,
    #[serde(default)]
    full_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConsoleParams {
    chat_id: String,
    #[serde(default)]
    clear: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatParams {
    chat_id: String,
}

fn failed(error: DesignError) -> RpcError {
    match error {
        DesignError::Invalid(message) => RpcError::BadParams(message),
        other => RpcError::Failed(other.to_string()),
    }
}

impl EngineRpc {
    pub(super) async fn design(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let broker = design::service();
        match method {
            methods::READ_DESIGN_ASSET => {
                let p: AssetParams = parse_params(params)?;
                let root = self.design_root(&p.chat_id).await?;
                let asset = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    tokio::task::spawn_blocking(move || design::read_asset(&root, &p.path)),
                )
                .await
                .map_err(|_| RpcError::Failed("design asset read timed out".into()))?
                .map_err(|e| RpcError::Failed(format!("design asset read failed: {e}")))?
                .map_err(failed)?;
                Ok(RpcReply::Value(serde_json::json!({
                    "mime": asset.mime,
                    "base64": base64::engine::general_purpose::STANDARD.encode(&asset.bytes),
                })))
            }
            methods::WRITE_DESIGN_EXPORT => {
                let p: ExportParams = parse_params(params)?;
                // Base64 of the 25 MiB cap, plus padding.
                if p.base64.len() as u64 > design::MAX_ASSET_BYTES / 3 * 4 + 8 {
                    return Err(RpcError::BadParams(format!(
                        "{} is larger than 25 MiB",
                        p.path
                    )));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(p.base64.as_bytes())
                    .map_err(|e| RpcError::BadParams(format!("invalid base64: {e}")))?;
                let root = self.design_root(&p.chat_id).await?;
                let path = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    tokio::task::spawn_blocking(move || {
                        design::write_export(&root, &p.path, &bytes)
                    }),
                )
                .await
                .map_err(|_| RpcError::Failed("design export write timed out".into()))?
                .map_err(|e| RpcError::Failed(format!("design export write failed: {e}")))?
                .map_err(failed)?;
                Ok(RpcReply::Value(serde_json::json!({ "path": path })))
            }
            methods::WRITE_DESIGN_CANVAS => {
                let p: CanvasParams = parse_params(params)?;
                if p.text.len() > design::MAX_CANVAS_BYTES {
                    return Err(RpcError::BadParams(format!(
                        "{} is larger than 1 MiB",
                        design::CANVAS_PATH
                    )));
                }
                let root = self.design_root(&p.chat_id).await?;
                let outcome = tokio::time::timeout(
                    crate::workspace_files::WORKSPACE_FILE_RPC_TIMEOUT,
                    tokio::task::spawn_blocking(move || {
                        design::write_canvas(&root, &p.text, p.expected_hash.as_deref())
                    }),
                )
                .await
                .map_err(|_| RpcError::Failed("design canvas write timed out".into()))?
                .map_err(|e| RpcError::Failed(format!("design canvas write failed: {e}")))?
                .map_err(failed)?;
                RpcReply::value(&outcome)
            }
            methods::DESIGN_OPEN => {
                let p: OpenParams = parse_params(params)?;
                let path = match p.path.as_deref().filter(|path| !path.trim().is_empty()) {
                    Some(path) => Some(self.design_path(&p.chat_id, path).await?),
                    None if p.canvas => None,
                    None => {
                        return Err(RpcError::BadParams(
                            "A design path is required (or canvas: true)".into(),
                        ));
                    }
                };
                match path {
                    Some(path) if !p.canvas => broker.open(&p.chat_id, path, p.viewport),
                    path => broker.open_canvas(&p.chat_id, path, p.viewport),
                }
                .map_err(failed)?;
                Ok(RpcReply::Value(serde_json::json!({})))
            }
            methods::DESIGN_SCREENSHOT => {
                let p: ScreenshotParams = parse_params(params)?;
                let path = match p.path.as_deref() {
                    Some(path) => Some(self.design_path(&p.chat_id, path).await?),
                    // The design the surface last loaded, so a UI that
                    // restarted (and has nothing open yet) still knows it;
                    // skipped if it's gone.
                    None => match broker.last_path(&p.chat_id) {
                        Some(last) => self.design_path(&p.chat_id, &last).await.ok(),
                        None => None,
                    },
                };
                let shot = broker
                    .screenshot(&p.chat_id, path, p.viewport, p.full_page)
                    .await
                    .map_err(failed)?;
                RpcReply::value(&shot)
            }
            methods::DESIGN_CONSOLE => {
                let p: ConsoleParams = parse_params(params)?;
                RpcReply::value(&broker.console(&p.chat_id, p.clear))
            }
            methods::DESIGN_SELECTION => {
                let p: ChatParams = parse_params(params)?;
                Ok(RpcReply::Value(match broker.selection(&p.chat_id) {
                    Some(selection) => serde_json::json!({ "selection": selection }),
                    None => serde_json::json!({}),
                }))
            }
            methods::WATCH_DESIGN_REQUESTS => {
                let stream = futures::stream::unfold(broker.subscribe(), |mut rx| async move {
                    loop {
                        match rx.recv().await {
                            Ok(request) => {
                                let value = serde_json::to_value(request).ok()?;
                                return Some((value, rx));
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::DESIGN_RESPOND => {
                let response: DesignResponse = parse_params(params)?;
                broker.respond(response);
                Ok(RpcReply::Value(serde_json::json!({})))
            }
            methods::DESIGN_REPORT => {
                let report: Report = parse_params(params)?;
                broker.report(report).map_err(failed)?;
                Ok(RpcReply::Value(serde_json::json!({})))
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }

    /// The chat's checkout root, resolved like the workspace file reads.
    async fn design_root(&self, chat_id: &str) -> Result<std::path::PathBuf, RpcError> {
        let target = halterio_proto::WorkspaceTarget {
            chat_id: Some(chat_id.to_string()),
            space_id: None,
            checkout_path: None,
        };
        Ok(self.workspace_files.resolve_target(&target).await?.root)
    }

    /// `path` normalised, once it names a file under `designs/` in the chat's
    /// checkout (the only files the Design view loads), so the agent hears
    /// about a wrong path rather than the user seeing it.
    async fn design_path(&self, chat_id: &str, path: &str) -> Result<String, RpcError> {
        let root = self.design_root(chat_id).await?;
        let path = path.to_string();
        tokio::task::spawn_blocking(move || design::resolve_design(&root, &path))
            .await
            .map_err(|e| RpcError::Failed(format!("design path check failed: {e}")))?
            .map(|(_, display)| display)
            .map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BROKER: [&str; 7] = [
        methods::DESIGN_OPEN,
        methods::DESIGN_SCREENSHOT,
        methods::DESIGN_CONSOLE,
        methods::DESIGN_SELECTION,
        methods::WATCH_DESIGN_REQUESTS,
        methods::DESIGN_RESPOND,
        methods::DESIGN_REPORT,
    ];

    #[test]
    fn only_design_assets_are_device_addressable() {
        for method in [
            methods::READ_DESIGN_ASSET,
            methods::WRITE_DESIGN_EXPORT,
            methods::WRITE_DESIGN_CANVAS,
        ] {
            assert!(handles(method));
            assert!(forwardable(method));
            assert!(!is_stream_method(method));
        }
        for method in BROKER {
            assert!(handles(method));
            assert!(!forwardable(method), "{method} must stay local");
        }
    }

    #[tokio::test]
    async fn the_relay_refuses_the_broker() {
        struct Echo;
        #[async_trait]
        impl RpcService for Echo {
            async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
                Ok(RpcReply::Value(serde_json::json!({ "ok": true })))
            }
        }
        let relay = design::refuse_over_relay(std::sync::Arc::new(Echo));
        for method in BROKER {
            assert!(relay.handle(method, serde_json::json!({})).await.is_err());
        }
        assert!(
            relay
                .handle(methods::READ_DESIGN_ASSET, serde_json::json!({}))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn the_relay_refuses_pages() {
        struct Echo;
        #[async_trait]
        impl RpcService for Echo {
            async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
                Ok(RpcReply::Value(serde_json::json!({ "ok": true })))
            }
        }
        let relay = design::refuse_over_relay(std::sync::Arc::new(Echo));
        for method in [methods::PUBLISH_HTML, methods::PREVIEW_HTML] {
            assert!(relay.handle(method, serde_json::json!({})).await.is_err());
            assert!(!forwardable(method), "{method} must stay local");
            assert!(!is_stream_method(method));
        }
    }
}
