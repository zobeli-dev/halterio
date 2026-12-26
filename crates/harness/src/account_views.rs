//! One harness per agent account, for model discovery (DAN-119).
//!
//! Claude Code and Codex keep each account in a config home of its own, and
//! a run gets its home through [`RunRequest::env`](halterio_proto::RunRequest).
//! Discovery has no request, so an account gets a harness of its own that
//! asks from that home: what a plan or a workspace offers differs between
//! accounts, and so must the caches ([`crate::Harness::for_account_home`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The views handed out so far. Kept, so each account's catalog outlives the
/// request that asked for it and overlapping requests share one probe.
pub(crate) struct AccountViews<H> {
    views: Mutex<HashMap<PathBuf, Arc<H>>>,
}

impl<H> Default for AccountViews<H> {
    fn default() -> Self {
        Self {
            views: Mutex::new(HashMap::new()),
        }
    }
}

impl<H> AccountViews<H> {
    pub(crate) fn get(&self, home: &Path, view: impl FnOnce(PathBuf) -> H) -> Arc<H> {
        self.views
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(home.to_owned())
            .or_insert_with(|| Arc::new(view(home.to_owned())))
            .clone()
    }
}
