//! The engine's Computer Use view, streamed once for the whole app: the
//! session side pane's Computer surface (`shell/computer_pane.rs`) reads it
//! to show the app an agent is using. Settings → Computer Use keeps its own
//! stream.
//!
//! The stream starts only once Computer Use is used from this app ([`start`]:
//! the Settings switch, `/computer-use`, or opening the surface), so an app
//! that never uses it never asks the engine about it.

use std::sync::Arc;

use base64::Engine as _;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};

use halterio_engine::computer_use::ComputerUseView;
use halterio_rpc::{RpcError, methods};

use crate::state::AppState;

/// The one feed every window's side pane shares.
pub struct GlobalComputerUseFeed(pub Entity<ComputerUseFeed>);

impl Global for GlobalComputerUseFeed {}

/// The app's feed, created on first use.
pub fn feed(state: &Entity<AppState>, cx: &mut App) -> Entity<ComputerUseFeed> {
    if let Some(global) = cx.try_global::<GlobalComputerUseFeed>() {
        return global.0.clone();
    }
    let state = state.clone();
    let feed = cx.new(|cx| ComputerUseFeed::new(state, cx));
    cx.set_global(GlobalComputerUseFeed(feed.clone()));
    feed
}

/// Start streaming: Computer Use is being used from this app.
pub fn start(cx: &mut App) {
    if let Some(global) = cx.try_global::<GlobalComputerUseFeed>() {
        let feed = global.0.clone();
        feed.update(cx, |feed, cx| feed.begin(cx));
    }
}

pub struct ComputerUseFeed {
    state: Entity<AppState>,
    /// Streaming was asked for; until then nothing is sent to the engine.
    active: bool,
    view: Option<ComputerUseView>,
    /// The decoded latest frame, keyed by frame id.
    image: Option<(u64, Arc<gpui::Image>)>,
    /// The connection `watch_task` streams from.
    watched: Option<crate::state::EngineHandle>,
    watch_task: Option<Task<()>>,
    toggle_task: Option<Task<()>>,
    _state_sub: gpui::Subscription,
}

impl ComputerUseFeed {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&state, |feed: &mut Self, _, cx| feed.watch(cx));
        Self {
            state,
            active: false,
            view: None,
            image: None,
            watched: None,
            watch_task: None,
            toggle_task: None,
            _state_sub: sub,
        }
    }

    pub fn begin(&mut self, cx: &mut Context<Self>) {
        self.active = true;
        self.watch(cx);
    }

    pub fn view(&self) -> Option<&ComputerUseView> {
        self.view.as_ref()
    }

    pub fn image(&self) -> Option<Arc<gpui::Image>> {
        self.image.as_ref().map(|(_, image)| image.clone())
    }

    /// Turn Computer Use on or off (the pane's Stop button). A failure is
    /// toasted: Stop is a safety control, so it must never fail quietly.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.toggle_task = Some(cx.spawn(async move |_, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_COMPUTER_USE_ENABLED,
                    serde_json::json!({ "enabled": enabled }),
                )
                .await;
            if let Err(error) = result {
                tracing::warn!(%error, enabled, "computer use: turning it on or off failed");
                cx.update(|cx| {
                    crate::toast::error(
                        cx,
                        if enabled {
                            "Couldn’t turn on Computer Use. Try again."
                        } else {
                            "Couldn’t stop Computer Use. Try again."
                        },
                    )
                });
            }
        }));
    }

    /// Stream the engine's view once an engine is attached, reconnecting
    /// with backoff; an engine without Computer Use is left alone. A
    /// replaced engine (an update restarts it) is watched afresh: the old
    /// connection is closed for good.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let engine = self.state.read(cx).engine().cloned();
        let Some(engine) = engine else {
            return;
        };
        if self
            .watched
            .as_ref()
            .is_some_and(|watched| engine.same_connection(watched))
        {
            return;
        }
        self.watched = Some(engine.clone());
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_COMPUTER_USE, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let Ok(view) = serde_json::from_value::<ComputerUseView>(value) else {
                                continue;
                            };
                            if this.update(cx, |feed, cx| feed.apply(view, cx)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => return,
                    Err(_) => {}
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    fn apply(&mut self, view: ComputerUseView, cx: &mut Context<Self>) {
        let frame_id = view.frame.as_ref().map(|f| f.id);
        if self.image.as_ref().map(|(id, _)| *id) != frame_id {
            let decoded = view.frame.as_ref().and_then(|frame| {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&frame.png)
                    .ok()?;
                Some((
                    frame.id,
                    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)),
                ))
            });
            if let Some((_, old)) = std::mem::replace(&mut self.image, decoded) {
                // Frames replace each other every action: free the old tiles.
                cx.defer(move |cx| gpui::ImageSource::Image(old).evict(None, cx));
            }
        }
        self.view = Some(view);
        cx.notify();
    }

    /// A view without an engine (fixtures).
    pub fn show(&mut self, view: ComputerUseView, cx: &mut Context<Self>) {
        self.apply(view, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull_request_test_support::{self as fixture, ScriptedRpc};

    #[gpui::test]
    fn a_failed_stop_says_so(cx: &mut gpui::TestAppContext) {
        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let rpc = ScriptedRpc::new(|method, params| async move {
            assert_eq!(method, methods::SET_COMPUTER_USE_ENABLED);
            assert_eq!(params["enabled"], false);
            Err(RpcError::Failed("engine is shutting down".into()))
        });
        let client = rpc.client();
        let feed = cx.update(|cx| {
            let state = fixture::state(cx, Some(client));
            feed(&state, cx)
        });
        feed.update(cx, |feed, cx| feed.set_enabled(false, cx));
        rpc.settle(cx, &runtime, |cx| {
            cx.update(|cx| !crate::toast::messages(cx).is_empty())
        });
        let toasts: Vec<String> =
            cx.update(|cx| crate::toast::messages(cx).iter().map(|m| m.to_string()).collect());
        assert_eq!(toasts, ["Couldn’t stop Computer Use. Try again."]);
    }

    /// An update restarts the engine: the app gets a new connection, and the
    /// feed must stream from it rather than retry the closed one forever.
    #[gpui::test]
    fn a_replaced_engine_is_watched_afresh(cx: &mut gpui::TestAppContext) {
        use futures::StreamExt as _;
        use halterio_rpc::RpcReply;

        let runtime = fixture::runtime();
        let _guard = runtime.enter();
        fixture::init(cx);
        let old = ScriptedRpc::new(|method, _| async move {
            assert_eq!(method, methods::WATCH_COMPUTER_USE);
            Err(RpcError::Failed("connection closed".into()))
        });
        let new = ScriptedRpc::new(|method, _| async move {
            assert_eq!(method, methods::WATCH_COMPUTER_USE);
            let view = serde_json::to_value(ComputerUseView {
                supported: true,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
            Ok(RpcReply::Stream(
                futures::stream::iter([view])
                    .chain(futures::stream::pending())
                    .boxed(),
            ))
        });
        let (state, feed) = cx.update(|cx| {
            let state = fixture::state(cx, Some(old.client()));
            let feed = feed(&state, cx);
            (state, feed)
        });
        feed.update(cx, |feed, cx| feed.begin(cx));
        old.settle(cx, &runtime, |_| old.completed() > 0);
        assert!(feed.read_with(cx, |feed, _| feed.view().is_none()));

        let client = new.client();
        state.update(cx, |state, cx| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(client));
            cx.notify();
        });
        new.settle(cx, &runtime, |cx| {
            feed.read_with(cx, |feed, _| feed.view().is_some_and(|view| view.enabled))
        });
    }
}
