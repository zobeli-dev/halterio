//! Localhost IPC bearer — who may drive the engine over `ws://127.0.0.1:{port}`.
//!
//! The Origin check in [`crate::serve_ws_listener`] keeps browser pages out, but
//! any local process can open a TCP socket to the port. Every engine start that
//! binds the port therefore mints a fresh 32-byte token, writes it to
//! `{data_dir}/ipc/ipc-token` (owner-only file in an owner-only folder, atomic
//! replace), and the server refuses a WebSocket handshake without
//! `Authorization: Bearer <token>`. Clients read the file at dial time, so they
//! keep working across engine restarts.
//!
//! Halterio: the full token lives in its own folder, apart from everything an
//! agent's processes are handed (security audit 2026-12-05, AG-3 / LO-3). An
//! agent's MCP server gets the agent-scoped token (`{data_dir}/ipc-token-agent`,
//! [`crate::agent_scope`]), and a sandboxed run's `denyRead` covers `ipc/`.
//! Engines up to 0.9.2 wrote `{data_dir}/ipc-token`; a client still reads it
//! when the new file is missing, and a new engine removes it.
//!
//! Client resolution order ([`client_tokens`]): `$HALTERIO_IPC_TOKEN` (explicit
//! value), then the file named by `$HALTERIO_IPC_TOKEN_FILE` (what the engine hands
//! the `halterio mcp` servers it injects into agents), then `{data_dir}/ipc/ipc-token`
//! (then the legacy `{data_dir}/ipc-token`).
//! In-process (in-memory) transports never see any of this.

use std::io;
use std::path::{Path, PathBuf};

/// File name of the token inside [`TOKEN_DIR_NAME`].
pub const TOKEN_FILE_NAME: &str = "ipc-token";
/// The owner-only folder inside the engine's data dir that holds the full
/// token, and nothing an agent is handed.
pub const TOKEN_DIR_NAME: &str = "ipc";
/// Explicit token value for a client (wins over every file).
pub const TOKEN_ENV: &str = "HALTERIO_IPC_TOKEN";
/// Path of a token file for a client (the engine injects this into `halterio mcp`).
pub const TOKEN_FILE_ENV: &str = "HALTERIO_IPC_TOKEN_FILE";

/// `{data_dir}/ipc/ipc-token`.
pub fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TOKEN_DIR_NAME).join(TOKEN_FILE_NAME)
}

/// `{data_dir}/ipc-token`: where engines up to 0.9.2 published the token.
pub fn legacy_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TOKEN_FILE_NAME)
}

/// File name of the agent-scoped token (Halterio): the one the engine hands
/// the `halterio mcp` servers it injects into agents' runs. A connection
/// that presents it is served as [`crate::Caller::Agent`], which may never
/// allow what only the person may (a customization's capabilities).
pub const AGENT_TOKEN_FILE_NAME: &str = "ipc-token-agent";

/// `{data_dir}/ipc-token-agent`.
pub fn agent_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AGENT_TOKEN_FILE_NAME)
}

/// Mint a fresh agent-scoped token at `{data_dir}/ipc-token-agent`, beside
/// [`issue_token`]'s.
pub fn issue_agent_token(data_dir: &Path) -> io::Result<String> {
    let token = generate_proving_token()?;
    write_token(&agent_token_path(data_dir), &token)?;
    Ok(token)
}

/// 32 bytes from the OS CSPRNG, lowercase hex (64 chars).
pub fn generate_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| io::Error::other(format!("no OS randomness for the IPC token: {e}")))?;
    Ok(hex(&bytes))
}

// ── The engine proves itself (LO-9) ───────────────────────────────────────
//
// Loopback is first come, first served: another OS user can bind 28654 while
// the engine is down (at boot, during an update's restart) and receive
// whatever a viewport sends. So a client never shows the token to a server
// that hasn't proved it holds it:
//
// 1. The client sends a fresh 32-byte nonce (`x-halterio-ipc-nonce`) and, in
//    place of the bearer, `Authorization: HalterioProof <hex>` =
//    HMAC-SHA256(token, "halterio-ipc-client-v1" ‖ nonce).
// 2. The engine checks that against its full and agent tokens (refusing a
//    nonce it has seen) and answers the 101 with `x-halterio-ipc-proof` =
//    HMAC-SHA256(token, "halterio-ipc-engine-v1" ‖ nonce).
// 3. The client checks the proof before it sends a single frame. A server
//    that accepts but can't prove is an impostor: the dial fails.
//
// Which engines can prove is written in the token itself: engines that do
// mint `hp1-<hex>` tokens. The token file is the real engine's owner-only
// file, so an impostor can't talk a client down to the bearer. A token
// without the prefix comes from an engine that predates this (an old engine
// with a new app): the client sends the bearer as before and logs a warning.
// Old clients send any token, `hp1-` included, as a bearer, which engines
// still accept.

/// Prefix of tokens minted by an engine that proves itself (LO-9).
pub const PROOF_TOKEN_PREFIX: &str = "hp1-";
/// The client's nonce, 64 hex characters.
pub const NONCE_HEADER: &str = "x-halterio-ipc-nonce";
/// The engine's answer to the nonce, 64 hex characters.
pub const PROOF_HEADER: &str = "x-halterio-ipc-proof";
/// The `Authorization` scheme a client proves the token with.
pub const PROOF_SCHEME: &str = "HalterioProof";
const CLIENT_LABEL: &[u8] = b"halterio-ipc-client-v1";
const ENGINE_LABEL: &[u8] = b"halterio-ipc-engine-v1";

/// A token from an engine that proves it holds it ([`PROOF_TOKEN_PREFIX`]).
pub fn token_proves(token: &str) -> bool {
    token.starts_with(PROOF_TOKEN_PREFIX)
}

/// A fresh token in the proving format: `hp1-` + 64 hex.
pub fn generate_proving_token() -> io::Result<String> {
    Ok(format!("{PROOF_TOKEN_PREFIX}{}", generate_token()?))
}

/// A fresh client nonce, 64 hex.
pub fn generate_nonce() -> io::Result<String> {
    generate_token()
}

fn mac(token: &str, label: &[u8], nonce: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(token.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(label);
    mac.update(&[0]);
    mac.update(nonce.as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// What the client sends for `nonce` in place of the bearer.
pub fn client_proof(token: &str, nonce: &str) -> String {
    mac(token, CLIENT_LABEL, nonce)
}

/// What the engine answers `nonce` with.
pub fn engine_proof(token: &str, nonce: &str) -> String {
    mac(token, ENGINE_LABEL, nonce)
}

/// Does `presented` (the engine's proof header) answer `nonce` for `token`?
/// Constant-time.
pub fn engine_proof_matches(token: &str, nonce: &str, presented: Option<&[u8]>) -> bool {
    presented.is_some_and(|presented| {
        constant_time_eq(presented.trim_ascii(), engine_proof(token, nonce).as_bytes())
    })
}

/// Does an `Authorization: HalterioProof <hex>` value prove `token` for
/// `nonce`? Constant-time over the proof.
pub(crate) fn client_proof_matches(token: &str, nonce: &str, header: Option<&[u8]>) -> bool {
    let Some(header) = header else {
        return false;
    };
    let scheme = PROOF_SCHEME.as_bytes();
    if header.len() <= scheme.len()
        || !header[..scheme.len()].eq_ignore_ascii_case(scheme)
        || header[scheme.len()] != b' '
    {
        return false;
    }
    let presented = header[scheme.len() + 1..].trim_ascii();
    constant_time_eq(presented, client_proof(token, nonce).as_bytes())
}

/// A well-formed client nonce: 64 hex characters.
pub(crate) fn valid_nonce(nonce: &[u8]) -> bool {
    nonce.len() == 64 && nonce.iter().all(u8::is_ascii_hexdigit)
}

/// Mint a fresh token and publish it at `{data_dir}/ipc-token`. Called by the
/// engine on every start that serves the IPC port; the previous token (and
/// every client still holding it) stops working.
pub fn issue_token(data_dir: &Path) -> io::Result<String> {
    let token = generate_proving_token()?;
    let path = token_path(data_dir);
    create_private_dir(path.parent().unwrap_or(data_dir))?;
    write_token(&path, &token)?;
    // An older engine's copy, stale now: nothing should read it any more.
    match std::fs::remove_file(legacy_token_path(data_dir)) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    Ok(token)
}

/// `dir`, made owner-only (0700) on Unix, also when it already existed.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                dir.display()
            )));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Atomically replace `path` with `token`: a uniquely named sibling created
/// exclusively (never follows a planted symlink) with mode 0600, fsynced,
/// renamed over the target, then the folder fsynced on Unix so the rename is
/// durable. A reader sees the old token or the new one, never a torn write.
/// See [`crate::private_fs::write_private_atomic`].
///
/// Windows has no mode bits: the file inherits the access list of the data
/// folder (the user, SYSTEM and the administrators; `private_fs/windows.rs`),
/// as `session.json` does.
pub fn write_token(path: &Path, token: &str) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(token.len() + 1);
    bytes.extend_from_slice(token.as_bytes());
    bytes.push(b'\n');
    crate::private_fs::write_private_atomic(path, &bytes)
}

/// The token stored at `path`; `None` when the file is missing or empty.
pub fn read_token(path: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw.trim().to_owned()).filter(|t| !t.is_empty())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Every token a client should try, best first, deduplicated: the
/// `$HALTERIO_IPC_TOKEN` value, the `$HALTERIO_IPC_TOKEN_FILE` file, then
/// `{data_dir}/ipc/ipc-token` (or an older engine's `{data_dir}/ipc-token`).
/// Read at call time — after an engine restart the
/// file already holds the new token. Empty when nothing is configured (an
/// older engine that predates IPC auth still accepts a bare dial).
pub fn client_tokens(data_dir: Option<&Path>) -> Vec<String> {
    client_tokens_from(
        std::env::var(TOKEN_ENV).ok(),
        std::env::var_os(TOKEN_FILE_ENV).filter(|f| !f.is_empty()),
        data_dir,
    )
}

/// [`client_tokens`] from explicit inputs (tests can't share the process
/// environment).
pub fn client_tokens_from(
    token: Option<String>,
    token_file: Option<std::ffi::OsString>,
    data_dir: Option<&Path>,
) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut push = |token: Option<String>| {
        if let Some(token) = token.map(|t| t.trim().to_owned())
            && !token.is_empty()
            && !tokens.contains(&token)
        {
            tokens.push(token);
        }
    };
    push(token);
    if let Some(file) = token_file {
        push(read_logged(Path::new(&file)));
        // Halterio: the file it was handed is its authority (an agent's MCP
        // server gets the agent-scoped token), never the data dir's full one.
        return tokens;
    }
    if let Some(dir) = data_dir {
        match read_logged(&token_path(dir)) {
            Some(token) => push(Some(token)),
            None => push(read_logged(&legacy_token_path(dir))),
        }
    }
    tokens
}

fn read_logged(path: &Path) -> Option<String> {
    read_token(path).unwrap_or_else(|err| {
        tracing::warn!(path = %path.display(), error = %err, "rpc: cannot read the IPC token");
        None
    })
}

/// Does an `Authorization` header value carry exactly `expected` as its bearer?
/// Constant-time over the token bytes (the length is not secret: every token
/// is 64 hex chars).
pub(crate) fn bearer_matches(expected: &str, header: Option<&[u8]>) -> bool {
    let Some(header) = header else {
        return false;
    };
    let Some(presented) = strip_bearer(header) else {
        return false;
    };
    constant_time_eq(presented, expected.as_bytes())
}

fn strip_bearer(header: &[u8]) -> Option<&[u8]> {
    const SCHEME: &[u8] = b"bearer ";
    if header.len() < SCHEME.len() || !header[..SCHEME.len()].eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    Some(header[SCHEME.len()..].trim_ascii())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_fresh_32_byte_hex() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn engines_mint_proving_tokens_and_proofs_bind_token_nonce_and_side() {
        let dir = tempfile::tempdir().unwrap();
        let token = issue_token(dir.path()).unwrap();
        assert!(token_proves(&token), "{token}");
        assert!(token_proves(&issue_agent_token(dir.path()).unwrap()));
        assert!(!token_proves(&generate_token().unwrap()), "legacy tokens are plain hex");

        let nonce = generate_nonce().unwrap();
        let other = generate_nonce().unwrap();
        let header = format!("{PROOF_SCHEME} {}", client_proof(&token, &nonce));
        assert!(client_proof_matches(&token, &nonce, Some(header.as_bytes())));
        assert!(!client_proof_matches(&token, &other, Some(header.as_bytes())));
        assert!(!client_proof_matches("hp1-other", &nonce, Some(header.as_bytes())));
        let bearer = format!("Bearer {token}");
        assert!(!client_proof_matches(&token, &nonce, Some(bearer.as_bytes())));

        let proof = engine_proof(&token, &nonce);
        assert_ne!(proof, client_proof(&token, &nonce), "the two sides use different labels");
        assert!(engine_proof_matches(&token, &nonce, Some(proof.as_bytes())));
        assert!(!engine_proof_matches(&token, &other, Some(proof.as_bytes())));
        assert!(!engine_proof_matches(&token, &nonce, None));
        assert!(valid_nonce(nonce.as_bytes()));
        assert!(!valid_nonce(b"short"));
    }

    #[test]
    fn issue_replaces_the_file_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let first = issue_token(dir.path()).unwrap();
        assert_eq!(
            read_token(&token_path(dir.path())).unwrap(),
            Some(first.clone())
        );
        let second = issue_token(dir.path()).unwrap();
        assert_ne!(first, second, "every engine start rotates the token");
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), Some(second));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "token file must be owner-only");
            let mode = std::fs::metadata(dir.path().join(TOKEN_DIR_NAME))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700, "token folder must be owner-only");
        }
        // No temp files left behind.
        let names: Vec<_> = std::fs::read_dir(dir.path().join(TOKEN_DIR_NAME))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![TOKEN_FILE_NAME.to_string()]);
    }

    /// Security audit 2026-12-05 (AG-3): the full token leaves the data
    /// dir's top level, where the agent's token sits, for its own folder;
    /// an older engine's copy goes, and clients still read it from an
    /// older engine.
    #[test]
    fn the_full_token_lives_apart_from_the_agents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(legacy_token_path(dir.path()), "old\n").unwrap();
        assert_eq!(client_tokens_from(None, None, Some(dir.path())), vec!["old".to_string()]);
        let full = issue_token(dir.path()).unwrap();
        issue_agent_token(dir.path()).unwrap();
        assert!(!legacy_token_path(dir.path()).exists());
        assert_eq!(token_path(dir.path()).parent().unwrap(), dir.path().join("ipc"));
        assert_eq!(client_tokens_from(None, None, Some(dir.path())), vec![full]);
        let mut top: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        top.sort();
        assert_eq!(top, vec![TOKEN_DIR_NAME.to_string(), AGENT_TOKEN_FILE_NAME.to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn issue_replaces_a_planted_symlink_instead_of_writing_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "untouched").unwrap();
        std::fs::create_dir(dir.path().join(TOKEN_DIR_NAME)).unwrap();
        std::os::unix::fs::symlink(&victim, token_path(dir.path())).unwrap();
        issue_token(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(
            !std::fs::symlink_metadata(token_path(dir.path()))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn missing_or_empty_token_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), None);
        std::fs::create_dir(dir.path().join(TOKEN_DIR_NAME)).unwrap();
        std::fs::write(token_path(dir.path()), "\n").unwrap();
        assert_eq!(read_token(&token_path(dir.path())).unwrap(), None);
    }

    #[test]
    fn bearer_matching_is_exact() {
        let token = "ab".repeat(32);
        let header = format!("Bearer {token}");
        assert!(bearer_matches(&token, Some(header.as_bytes())));
        assert!(bearer_matches(
            &token,
            Some(format!("bearer  {token} ").as_bytes())
        ));
        assert!(!bearer_matches(&token, None));
        assert!(!bearer_matches(&token, Some(token.as_bytes())));
        assert!(!bearer_matches(&token, Some(b"Bearer ")));
        assert!(!bearer_matches(
            &token,
            Some(format!("Bearer {}", "ab".repeat(31)).as_bytes())
        ));
        assert!(!bearer_matches(
            &token,
            Some(format!("Bearer {}cd", "ab".repeat(31)).as_bytes())
        ));
        assert!(!bearer_matches(
            &token,
            Some(format!("Basic {token}").as_bytes())
        ));
    }
}
