//! DAN-119: model discovery asks as the account it is for, and each account
//! keeps its own catalog.
#![cfg(unix)]
use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc};

use halterio_harness::{ClaudeHarness, CodexHarness, Harness};

/// Both CLIs in one script: it offers the models named in `models.json` of
/// the config home it runs with, and counts its runs there.
const AGENT: &str = r#"#!/usr/bin/python3
import json, os, pathlib, sys
if '--version' in sys.argv:
    print('agent 1.2.3')
    sys.exit(0)
home = pathlib.Path(os.environ.get('CODEX_HOME') or os.environ['CLAUDE_CONFIG_DIR'])
with (home / 'runs').open('a') as runs: runs.write('run\n')
ids = json.loads((home / 'models.json').read_text())
for line in sys.stdin:
    request = json.loads(line)
    if request.get('type') == 'control_request':
        print(json.dumps({'type':'control_response','response':{'subtype':'success','request_id':request['request_id'],
            'response':{'commands':[],'models':[{'value':id,'displayName':id} for id in ids]}}}), flush=True)
        continue
    if 'id' not in request: continue
    result = {}
    if request['method'] == 'model/list':
        result = {'data':[{'model':id,'hidden':False} for id in ids],'nextCursor':None}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"#;

fn home(root: &Path, name: &str, models: &[&str]) -> std::path::PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("models.json"), serde_json::to_vec(models).unwrap()).unwrap();
    dir
}

fn runs(home: &Path) -> usize {
    std::fs::read_to_string(home.join("runs")).map_or(0, |runs| runs.lines().count())
}

#[tokio::test]
async fn each_account_lists_its_own_models_and_keeps_its_own_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("agent");
    std::fs::write(&binary, AGENT).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let agents: [Arc<dyn Harness>; 2] = [
        Arc::new(CodexHarness::new().with_executable(&binary)),
        Arc::new(ClaudeHarness::new().with_executable(&binary)),
    ];
    for agent in agents {
        let root = dir.path().join(agent.id().as_str());
        let work = home(&root, "work", &["team-model"]);
        let own = home(&root, "own", &["team-model", "plus-model"]);
        let account = |home: &Path| agent.for_account_home(home).expect("accounts side by side");
        let offers = |models: &[halterio_proto::Model], id: &str| models.iter().any(|m| m.id == id);

        let listed = account(&work).model_catalog(false).await.unwrap();
        assert_eq!(listed.source, "live", "{:?}", agent.id());
        assert!(offers(&listed.models, "team-model"));
        assert!(!offers(&listed.models, "plus-model"), "{:?}", agent.id());
        let listed = account(&own).model_catalog(false).await.unwrap();
        assert!(offers(&listed.models, "plus-model"), "{:?}", agent.id());

        // Going back and forth asks nobody again.
        let listed = account(&work).model_catalog(false).await.unwrap();
        assert_eq!(listed.source, "cache");
        assert!(!offers(&listed.models, "plus-model"));
        assert_eq!((runs(&work), runs(&own)), (1, 1), "{:?}", agent.id());

        // Two homes with the same contents are still two accounts on disk.
        let hash = |home: &Path| account(home).model_context().unwrap().unwrap().hash;
        assert_ne!(hash(&work), hash(&own));
        assert_ne!(hash(&work), agent.model_context().unwrap().unwrap().hash);
    }
}

#[test]
fn agents_with_one_login_per_device_have_no_account_view() {
    let grok = halterio_harness::AcpHarness::grok();
    assert!(grok.for_account_home(Path::new("/tmp/x")).is_none());
}
