//! Links clicked in a terminal (IM19): the shell's half. The terminal
//! ([`crate::terminal::panel`]) finds the link under a modifier-click and
//! dispatches [`OpenTerminalLink`]; it opens here the way a transcript link
//! of the same session opens. A web link goes through the session's link
//! routing (the in-app browser or the default browser, per Settings); a file
//! opens in the session's file preview, editable inside its checkout and
//! read-only outside it.

use super::*;
use crate::markdown::render::{LinkAction, LinkActivation, LinkOutcome, LinkTarget};
use crate::terminal::links::open_target;
use crate::terminal::panel::{OpenTerminalLink, TerminalLinkTarget};

impl Shell {
    pub(super) fn on_open_terminal_link(
        &mut self,
        action: &OpenTerminalLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &action.target {
            TerminalLinkTarget::Url(url) => {
                let activation = LinkActivation {
                    target: LinkTarget::new(url, url),
                    action: LinkAction::Primary,
                    source_session: Some(action.session.clone()),
                };
                match self.activate_session_link(&activation, window, cx) {
                    LinkOutcome::External(url) => cx.open_url(&url),
                    LinkOutcome::Internal => {}
                    // A terminal whose session is not the one on screen
                    // still opens a valid web link, in the browser.
                    LinkOutcome::Rejected => {
                        if let Ok(url) = &activation.target.navigation {
                            cx.open_url(url);
                        }
                    }
                }
            }
            TerminalLinkTarget::File { path, line, column } => {
                let state = self
                    .link_owner(&action.session, cx)
                    .map(|(_, state)| state)
                    .unwrap_or_else(|| self.state.clone());
                let roots = state.read(cx).file_link_roots(&action.session);
                let roots: Vec<&str> = roots.iter().map(|root| root.root.as_str()).collect();
                let opened = open_target(path, *line, *column, &roots).is_some_and(|target| {
                    self.open_workspace_file_link(&action.session, &target, window, cx)
                });
                if !opened {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                    crate::toast::error(cx, format!("Couldn\u{2019}t open {name} here."));
                }
            }
        }
    }
}
