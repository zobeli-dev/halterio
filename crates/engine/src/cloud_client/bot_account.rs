//! The Halterio bot's routes for the person's apps (docs/design/halterio-bot.md
//! §11.5): Settings → Integrations asks this engine, which calls the edge's
//! `/bot/*` with the account bearer, as Billing does. These routes carry no
//! organization in their path; the bearer names the account.
//!
//! The edge answers every `/bot/*` route with 404 while `BOT_INTAKE` is off.
//! A read then means "not available yet" (`intake: false`, no tasks), never
//! an error to show.

use halterio_proto::bot_account::{
    BotAccountSettings, BotGithubLink, BotGithubLinked, BotInstallLink, BotTaskList,
};
use serde::Deserialize;

use super::*;

/// The methods this module answers.
pub(super) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::BOT_ACCOUNT_SETTINGS
            | methods::BOT_SET_TARGET
            | methods::BOT_TASKS
            | methods::BOT_LINEAR_INSTALL
            | methods::BOT_LINK_GITHUB
            | methods::BOT_UNLINK
    )
}

impl Target {
    /// `{edge}/bot/{rest…}`: every segment percent-encoded, no organization.
    fn bot_url(&self, rest: &[&str]) -> Result<reqwest::Url, EngineError> {
        let mut url = reqwest::Url::parse(&self.edge_url)
            .map_err(|e| EngineError::Other(format!("invalid edge url: {e}")))?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| EngineError::Other("invalid edge url".into()))?;
            path.pop_if_empty();
            path.push("bot");
            path.extend(rest);
        }
        Ok(url)
    }

    async fn bot<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        rest: &[&str],
        body: Option<serde_json::Value>,
        what: &str,
    ) -> Result<T, Failure> {
        let bytes = self.send(method, self.bot_url(rest)?, body, what).await?;
        serde_json::from_slice::<T>(&bytes).map_err(|e| {
            Failure::Error(EngineError::Other(format!(
                "{what}: unexpected reply from Halterio's servers ({e})"
            )))
        })
    }
}

/// What a mutation says when the edge has the bot off (its plain 404).
const NOT_AVAILABLE: &str = "Linear and GitHub tasks aren't available on Halterio's servers yet.";

/// A mutation's failure: the bot switched off reads as [`NOT_AVAILABLE`].
fn change_failure(failure: Failure) -> EngineError {
    match failure {
        Failure::Error(error) if is_not_found(&error.to_string()) => {
            EngineError::Other(NOT_AVAILABLE.into())
        }
        other => other.into_error(),
    }
}

/// The edge's plain 404 ("Not found.", or our own fallback for it).
fn is_not_found(text: &str) -> bool {
    text == "Not found." || text.ends_with(": not found.")
}

#[derive(Deserialize)]
struct LinkedReply {
    github: BotGithubLink,
}

impl CloudClient {
    /// `GET /bot/settings`. Signed out, or an edge with the bot off, reads
    /// as `intake: false`.
    pub async fn bot_settings(&self) -> Result<BotAccountSettings, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(BotAccountSettings::default());
        };
        match target
            .bot::<BotAccountSettings>(reqwest::Method::GET, &["settings"], None, "Integrations")
            .await
        {
            Ok(settings) => Ok(settings),
            Err(Failure::Missing(..)) => Ok(BotAccountSettings::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `PUT /bot/settings {target}`.
    pub async fn bot_set_target(&self, target_id: &str) -> Result<BotAccountSettings, EngineError> {
        if target_id != halterio_proto::bot_account::CLOUD_TARGET {
            require_id(target_id, "computer id")?;
        }
        self.target()?
            .bot::<serde_json::Value>(
                reqwest::Method::PUT,
                &["settings"],
                Some(serde_json::json!({ "target": target_id })),
                "Choose where tasks run",
            )
            .await
            .map_err(change_failure)?;
        // The PUT answers the target only; the page wants the whole view.
        self.bot_settings().await
    }

    /// `GET /bot/tasks`: none when the bot is off or signed out.
    pub async fn bot_tasks(&self) -> Result<BotTaskList, EngineError> {
        let Some(target) = self.target.as_deref() else {
            return Ok(BotTaskList::default());
        };
        match target
            .bot::<BotTaskList>(reqwest::Method::GET, &["tasks"], None, "Recent tasks")
            .await
        {
            Ok(list) => Ok(list),
            Err(Failure::Missing(..)) => Ok(BotTaskList::default()),
            Err(failure) => Err(failure.into_error()),
        }
    }

    /// `GET /bot/linear/install` → Linear's consent page (installs the app,
    /// then links the person's own Linear user).
    pub async fn bot_linear_install(&self) -> Result<BotInstallLink, EngineError> {
        let link = self
            .target()?
            .bot::<BotInstallLink>(
                reqwest::Method::GET,
                &["linear", "install"],
                None,
                "Connect Linear",
            )
            .await
            .map_err(|failure| match failure {
                Failure::Missing(404, _) => EngineError::Other(NOT_AVAILABLE.into()),
                other => other.into_error(),
            })?;
        // Only ever Linear's own page.
        match reqwest::Url::parse(&link.url) {
            Ok(url)
                if url.scheme() == "https"
                    && url
                        .host_str()
                        .is_some_and(|h| h == "linear.app" || h.ends_with(".linear.app")) =>
            {
                Ok(link)
            }
            _ => Err(EngineError::Other(
                "Connect Linear: unexpected reply from Halterio's servers".into(),
            )),
        }
    }

    /// `POST /bot/links/github`. The vault without a GitHub sign-in answers
    /// 404: the person signs in to GitHub first.
    pub async fn bot_link_github(&self) -> Result<BotGithubLinked, EngineError> {
        match self
            .target()?
            .bot::<LinkedReply>(
                reqwest::Method::POST,
                &["links", "github"],
                Some(serde_json::json!({})),
                "Link GitHub",
            )
            .await
        {
            Ok(reply) => Ok(BotGithubLinked {
                linked: Some(reply.github),
                needs_github_sign_in: false,
            }),
            Err(Failure::Error(error)) if error.to_string() == GITHUB_SIGN_IN_FIRST => {
                Ok(BotGithubLinked {
                    linked: None,
                    needs_github_sign_in: true,
                })
            }
            Err(failure) => Err(change_failure(failure)),
        }
    }

    /// `DELETE /bot/links/{linear|github}`.
    pub async fn bot_unlink(&self, source: &str) -> Result<serde_json::Value, EngineError> {
        if !matches!(source, "linear" | "github") {
            return Err(EngineError::Other("source is linear or github".into()));
        }
        self.target()?
            .bot::<serde_json::Value>(
                reqwest::Method::DELETE,
                &["links", source],
                None,
                "Disconnect",
            )
            .await
            .map_err(|failure| match failure {
                Failure::Missing(..) => EngineError::Other(NOT_AVAILABLE.into()),
                other => other.into_error(),
            })
    }
}

/// The edge's sentence for a vault without a GitHub identity
/// (`edge/src/bot/routes.ts`, `POST /bot/links/github`).
const GITHUB_SIGN_IN_FIRST: &str = "Sign in to GitHub in Halterio first.";

#[derive(Deserialize)]
struct TargetParams {
    target: String,
}

#[derive(Deserialize)]
struct SourceParams {
    source: String,
}

pub(super) async fn dispatch(
    cloud: &CloudClient,
    method: &str,
    raw: serde_json::Value,
) -> Result<RpcReply, RpcError> {
    match method {
        methods::BOT_ACCOUNT_SETTINGS => {
            RpcReply::value(&cloud.bot_settings().await.map_err(failed)?)
        }
        methods::BOT_SET_TARGET => {
            let p: TargetParams = params(raw)?;
            RpcReply::value(&cloud.bot_set_target(&p.target).await.map_err(failed)?)
        }
        methods::BOT_TASKS => RpcReply::value(&cloud.bot_tasks().await.map_err(failed)?),
        methods::BOT_LINEAR_INSTALL => {
            RpcReply::value(&cloud.bot_linear_install().await.map_err(failed)?)
        }
        methods::BOT_LINK_GITHUB => {
            RpcReply::value(&cloud.bot_link_github().await.map_err(failed)?)
        }
        methods::BOT_UNLINK => {
            let p: SourceParams = params(raw)?;
            RpcReply::value(&cloud.bot_unlink(&p.source).await.map_err(failed)?)
        }
        _ => Err(RpcError::UnknownMethod(method.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::MockEdge;
    use super::*;
    use halterio_proto::bot_account::BotTaskState;

    fn bot_edge(method: &str, target: &str, _body: &serde_json::Value) -> (u16, serde_json::Value) {
        match (method, target) {
            ("GET", "/bot/settings") => (
                200,
                serde_json::json!({
                    "intake": true, "target": "dev-1",
                    "linear": { "available": true, "links": [] },
                    "github": { "linked": null }
                }),
            ),
            ("PUT", "/bot/settings") => (200, serde_json::json!({ "target": "dev-1" })),
            ("GET", "/bot/tasks") => (
                200,
                serde_json::json!({ "tasks": [{
                    "id": "tsk_1", "source": "linear", "conversation": "linear:s", "kind": "new",
                    "title": "DAN-1 Fix", "state": "running", "computer": "cloud",
                    "computerId": "cc-1", "createdAt": 1, "updatedAt": 2, "chatId": "chat-1"
                }]}),
            ),
            ("GET", "/bot/linear/install") => (
                200,
                serde_json::json!({ "url": "https://linear.app/oauth/authorize?client_id=x" }),
            ),
            ("POST", "/bot/links/github") => (
                404,
                serde_json::json!({ "error": "not_found", "message": GITHUB_SIGN_IN_FIRST }),
            ),
            ("DELETE", "/bot/links/linear") => (200, serde_json::json!({ "removed": 1 })),
            _ => (
                404,
                serde_json::json!({ "error": "not_found", "message": "Not found." }),
            ),
        }
    }

    fn off_edge(_: &str, _: &str, _: &serde_json::Value) -> (u16, serde_json::Value) {
        (
            404,
            serde_json::json!({ "error": "not_found", "message": "Not found." }),
        )
    }

    #[tokio::test]
    async fn the_bot_routes_carry_the_bearer_and_no_organization() {
        let edge = MockEdge::start(bot_edge).await;
        let client = edge.client("org_1");
        let settings = client.bot_settings().await.unwrap();
        assert!(settings.intake);
        assert_eq!(settings.target, "dev-1");
        let after = client.bot_set_target("dev-1").await.unwrap();
        assert_eq!(after.target, "dev-1");
        let tasks = client.bot_tasks().await.unwrap();
        assert_eq!(tasks.tasks[0].state, BotTaskState::Running);
        let link = client.bot_linear_install().await.unwrap();
        assert!(link.url.starts_with("https://linear.app/"));
        let github = client.bot_link_github().await.unwrap();
        assert!(github.needs_github_sign_in && github.linked.is_none());
        client.bot_unlink("linear").await.unwrap();
        let requests = edge.requests();
        assert!(requests.iter().all(|r| r.target.starts_with("/bot/")));
        assert!(
            requests
                .iter()
                .all(|r| r.authorization.as_deref() == Some("Bearer user-bearer"))
        );
        let put = requests.iter().find(|r| r.method == "PUT").unwrap();
        assert_eq!(put.body, serde_json::json!({ "target": "dev-1" }));
    }

    #[tokio::test]
    async fn the_bot_switched_off_is_not_available_not_an_error() {
        let edge = MockEdge::start(off_edge).await;
        let client = edge.client("org_1");
        assert!(!client.bot_settings().await.unwrap().intake);
        assert!(client.bot_tasks().await.unwrap().tasks.is_empty());
        let error = client.bot_set_target("cloud").await.unwrap_err();
        assert_eq!(error.to_string(), NOT_AVAILABLE);
        let error = client.bot_linear_install().await.unwrap_err();
        assert_eq!(error.to_string(), NOT_AVAILABLE);
    }

    #[tokio::test]
    async fn signed_out_reads_are_off_and_changes_ask_to_sign_in() {
        let client = CloudClient::unavailable();
        assert!(!client.bot_settings().await.unwrap().intake);
        assert!(client.bot_tasks().await.unwrap().tasks.is_empty());
        assert_eq!(
            client
                .bot_set_target("cloud")
                .await
                .unwrap_err()
                .to_string(),
            UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn a_bad_target_or_source_never_reaches_the_edge() {
        let client = CloudClient::unavailable();
        assert!(client.bot_set_target("../x").await.is_err());
        assert!(client.bot_unlink("slack").await.is_err());
    }
}
