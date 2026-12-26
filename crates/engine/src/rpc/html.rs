//! Inline page RPCs (docs/design/inline-html.md). Local only: not in
//! `forwardable`, and the device-room relay refuses them
//! (`design::refuse_over_relay`). The page is final by the time it gets here:
//! everything that needs the agent's disk runs in the MCP server.

use super::*;
use crate::design::{self, DesignError, MAX_PAGE_WIDTH, MIN_PAGE_WIDTH};
use crate::uploads::Uploads;
use halterio_proto::{HTML_PAGE_MAX_BYTES, HTML_PAGE_MAX_TITLE_CHARS, html_page_too_large};

pub(super) use crate::design::is_page_method as handles;

const NO_TURN: &str =
    "This chat has no running turn on this device; show_html only works from inside a turn.";
const NO_UI: &str = "Open Halterio to preview pages";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishHtmlParams {
    chat_id: String,
    title: String,
    html: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewHtmlParams {
    chat_id: String,
    html: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    appearance: Option<String>,
}

fn check_page(html: &str) -> Result<(), RpcError> {
    if html.trim().is_empty() {
        return Err(RpcError::BadParams("The page is empty.".into()));
    }
    if html.len() > HTML_PAGE_MAX_BYTES {
        return Err(RpcError::BadParams(html_page_too_large(html.len())));
    }
    Ok(())
}

/// Store a page and hand its event to `inject`. A page that doesn't reach a
/// turn doesn't stay on disk.
async fn show_page(
    uploads: Uploads,
    html: String,
    title: String,
    inject: impl FnOnce(AgentEvent) -> bool,
) -> Result<serde_json::Value, RpcError> {
    let id = format!("h:{}", crate::new_id());
    let bytes = html.len();
    let writer = uploads.clone();
    let stored = id.clone();
    let path = tokio::task::spawn_blocking(move || writer.store_html_page(&stored, &html))
        .await
        .map_err(|e| RpcError::Failed(e.to_string()))?
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    let event = AgentEvent::HtmlPage {
        id: id.clone(),
        path,
        title: title.clone(),
    };
    if !inject(event) {
        uploads.remove_html_page(&id);
        return Err(RpcError::BadParams(NO_TURN.into()));
    }
    Ok(serde_json::json!({ "id": id, "title": title, "bytes": bytes }))
}

fn preview_failed(error: DesignError) -> RpcError {
    match error {
        DesignError::NoHost => RpcError::Failed(NO_UI.into()),
        DesignError::Invalid(message) => RpcError::BadParams(message),
        other => RpcError::Failed(other.to_string()),
    }
}

impl EngineRpc {
    pub(super) async fn html(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::PUBLISH_HTML => {
                let p: PublishHtmlParams = parse_params(params)?;
                let title: String = p
                    .title
                    .trim()
                    .chars()
                    .take(HTML_PAGE_MAX_TITLE_CHARS)
                    .collect();
                if title.is_empty() {
                    return Err(RpcError::BadParams("title is empty".into()));
                }
                check_page(&p.html)?;
                // Before storing anything. A session parked between turns
                // still has a run, but its loop drops the event: the agent
                // would hear "shown" and nobody would see the page.
                if !(self.sessions.has_run(&p.chat_id)
                    && self.sessions.turn_in_flight(&p.chat_id))
                {
                    return Err(RpcError::BadParams(NO_TURN.into()));
                }
                // And again after the write, which is long enough for a Stop
                // to land. `inject_event` can't tell: it sees only that a run
                // exists. A turn ending after this check still loses the page.
                let shown = show_page(self.uploads.clone(), p.html, title, |event| {
                    self.sessions.turn_in_flight(&p.chat_id)
                        && self.sessions.inject_event(&p.chat_id, event)
                })
                .await?;
                RpcReply::value(&shown)
            }
            methods::PREVIEW_HTML => {
                let p: PreviewHtmlParams = parse_params(params)?;
                check_page(&p.html)?;
                if p.width
                    .is_some_and(|width| !(MIN_PAGE_WIDTH..=MAX_PAGE_WIDTH).contains(&width))
                {
                    return Err(RpcError::BadParams(format!(
                        "width must be {MIN_PAGE_WIDTH} to {MAX_PAGE_WIDTH} CSS px"
                    )));
                }
                if p.appearance
                    .as_deref()
                    .is_some_and(|appearance| !matches!(appearance, "light" | "dark"))
                {
                    return Err(RpcError::BadParams(
                        "appearance must be light or dark".into(),
                    ));
                }
                let preview = design::service()
                    .preview_html(&p.chat_id, p.html, p.width, p.appearance)
                    .await
                    .map_err(preview_failed)?;
                RpcReply::value(&preview)
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The turn ended after `has_run` said yes and before the event got in.
    #[tokio::test]
    async fn a_page_that_misses_the_turn_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = Uploads::from_root(dir.path());
        let error = show_page(uploads.clone(), "<p>x</p>".into(), "x".into(), |event| {
            let AgentEvent::HtmlPage { path, .. } = event else {
                panic!("not a page");
            };
            assert_eq!(std::fs::read_to_string(path).unwrap(), "<p>x</p>");
            false
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains(NO_TURN), "{error}");
        assert_eq!(std::fs::read_dir(uploads.dir()).unwrap().count(), 0);
    }

    #[test]
    fn the_page_is_bounded_on_its_final_bytes() {
        assert!(check_page(&"x".repeat(HTML_PAGE_MAX_BYTES)).is_ok());
        let error = check_page(&"x".repeat(HTML_PAGE_MAX_BYTES + 1))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("This page is 4.1 MiB with its assets inlined; the limit is 4 MiB."),
            "{error}"
        );
        assert!(check_page(" \n ").is_err());
    }

    #[test]
    fn no_ui_reads_as_a_page_problem() {
        assert_eq!(
            preview_failed(DesignError::NoHost).to_string(),
            RpcError::Failed(NO_UI.into()).to_string()
        );
    }
}
