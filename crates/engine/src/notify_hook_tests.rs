use super::*;

use std::path::Path;
use std::time::{Duration, Instant};

fn event(title: &str) -> Event {
    Event::new(
        Kind::Request,
        title,
        "Waiting on your input",
        Some("chat-1"),
    )
}

fn runner(command_timeout: Duration) -> Runner {
    Runner::new(command_timeout, Duration::from_secs(5))
}

/// A hook script that records what it got into `out`.
#[cfg(unix)]
fn recorder(dir: &Path) -> String {
    let script = dir.join("hook.sh");
    std::fs::write(
        &script,
        r#"out="$1"
cat > "$out/stdin.json"
printf '%s' "$HALTERIO_NOTIFY_KIND" > "$out/kind"
printf '%s' "$HALTERIO_NOTIFY_TITLE" > "$out/title"
printf '%s' "$HALTERIO_NOTIFY_BODY" > "$out/body"
printf '%s' "$HALTERIO_NOTIFY_CHAT_ID" > "$out/chat"
printf '%s' "$HALTERIO_NOTIFY_LINK" > "$out/link"
printf '%s\n' "$#" "$@" > "$out/argv"
echo "hook ran"
"#,
    )
    .unwrap();
    format!("/bin/sh '{}' '{}'", script.display(), dir.display())
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[cfg(unix)]
#[tokio::test]
async fn the_command_gets_the_notification_as_variables_and_json_on_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let event = event("Fix the build");
    let outcome = runner(COMMAND_TIMEOUT)
        .command(&recorder(dir.path()), &event)
        .await;
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(outcome.code, Some(0));
    assert_eq!(outcome.output, "hook ran");
    assert_eq!(read(dir.path(), "kind"), "request");
    assert_eq!(read(dir.path(), "title"), "Fix the build");
    assert_eq!(read(dir.path(), "body"), "Waiting on your input");
    assert_eq!(read(dir.path(), "chat"), "chat-1");
    assert_eq!(read(dir.path(), "link"), "halterio://notification/chat-1");
    let json: serde_json::Value = serde_json::from_str(&read(dir.path(), "stdin.json")).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "kind": "request",
            "title": "Fix the build",
            "body": "Waiting on your input",
            "chatId": "chat-1",
            "link": "halterio://notification/chat-1",
            "test": false,
        })
    );
    // Only what the person typed is on the command line.
    assert_eq!(
        read(dir.path(), "argv"),
        format!("1\n{}\n", dir.path().display())
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_title_full_of_shell_syntax_is_only_ever_data() {
    let dir = tempfile::tempdir().unwrap();
    let pwned = dir.path().join("pwned");
    let p = pwned.display();
    let title = format!(
        "$(touch {p}) `touch {p}` \"; touch {p}; echo \" '; touch {p}; ' && touch {p} | touch {p} $HOME %PATH%"
    );
    let outcome = runner(COMMAND_TIMEOUT)
        .command(&recorder(dir.path()), &event(&title))
        .await;
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(read(dir.path(), "title"), title, "passed through verbatim");
    let json: serde_json::Value = serde_json::from_str(&read(dir.path(), "stdin.json")).unwrap();
    assert_eq!(json["title"], title);
    assert!(!pwned.exists(), "nothing in the title ran");

    // The same title through a command whose own text uses the variable,
    // as `sh -c` would: still data, because only the person's text is code.
    let out = dir.path().join("echoed");
    let command = format!(
        "/bin/sh -c 'printf \"%s\" \"$HALTERIO_NOTIFY_TITLE\" > \"$0\"' '{}'",
        out.display()
    );
    let outcome = runner(COMMAND_TIMEOUT)
        .command(&command, &event(&title))
        .await;
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), title);
    assert!(!pwned.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_past_its_time_is_killed_with_what_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let late = dir.path().join("late");
    let orphan = dir.path().join("orphan");
    let command = format!(
        "/bin/sh -c '(sleep 2; touch \"{}\") & sleep 2; touch \"{}\"'",
        orphan.display(),
        late.display()
    );
    let started = Instant::now();
    let outcome = runner(Duration::from_millis(400))
        .command(&command, &event("Slow"))
        .await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(outcome.timed_out && !outcome.ok, "{outcome:?}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!late.exists(), "the command was stopped");
    assert!(!orphan.exists(), "and the process it started");
}

#[tokio::test]
async fn a_missing_program_or_a_failing_one_is_reported() {
    let outcome = runner(COMMAND_TIMEOUT)
        .command("/nonexistent/halterio-hook --flag", &event("x"))
        .await;
    assert!(!outcome.ok);
    assert!(outcome.error.unwrap().starts_with("Couldn’t start"));
    #[cfg(unix)]
    {
        let outcome = runner(COMMAND_TIMEOUT)
            .command("/bin/sh -c 'echo oops >&2; exit 3'", &event("x"))
            .await;
        assert!(!outcome.ok);
        assert_eq!(outcome.code, Some(3));
        assert_eq!(outcome.output, "oops");
    }
}

#[test]
fn commands_split_like_a_shell_quotes_but_nothing_more() {
    let unix = |s: &str| split_command(s, false);
    assert_eq!(unix("say done").unwrap(), ["say", "done"]);
    assert_eq!(
        unix(r#"  /usr/bin/osascript   -e 'display "x"' "a b" c\ d "q\"t" "$HOME" "#).unwrap(),
        [
            "/usr/bin/osascript",
            "-e",
            r#"display "x""#,
            "a b",
            "c d",
            r#"q"t"#,
            "$HOME"
        ]
    );
    // Shell syntax is just characters: no pipes, no `;`, no expansion.
    assert_eq!(
        unix("notify-send a;b | tee $(x) &&").unwrap(),
        ["notify-send", "a;b", "|", "tee", "$(x)", "&&"]
    );
    assert_eq!(unix("''").unwrap_err(), "Name a program to run.");
    assert!(unix("   ").is_err());
    assert!(unix("say 'open").is_err());
    assert!(unix("say \"open").is_err());
    assert!(unix("say a\0b").is_err());

    // Windows: backslashes are path separators, double quotes group.
    let windows = |s: &str| split_command(s, true);
    assert_eq!(
        windows(r#""C:\Program Files\Hook\hook.exe" --kind C:\tmp\x 'single'"#).unwrap(),
        [
            r"C:\Program Files\Hook\hook.exe",
            "--kind",
            r"C:\tmp\x",
            "'single'"
        ]
    );
    assert_eq!(
        windows("powershell -File C:\\hooks\\ping.ps1").unwrap(),
        ["powershell", "-File", r"C:\hooks\ping.ps1"]
    );
}

#[test]
fn urls_are_https_or_this_computer() {
    let ok = |url: &str| checked_url(url).map(|(_, loopback)| loopback);
    assert_eq!(ok("https://hooks.example.com/x?y=1"), Ok(false));
    assert_eq!(ok("http://127.0.0.1:8123/hook"), Ok(true));
    assert_eq!(ok("http://127.1:8123/"), Ok(true));
    assert_eq!(ok("http://[::1]:8123/"), Ok(true));
    assert_eq!(ok("http://localhost:8123/"), Ok(true));
    assert_eq!(ok("http://LOCALHOST/"), Ok(true));
    for refused in [
        "http://example.com/hook",
        "http://192.168.1.20:8123/",
        "http://10.0.0.1/",
        "http://localhost.example.com/",
        "http://127.0.0.1.nip.io/",
        "http://0.0.0.0/",
        "ftp://127.0.0.1/",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "not a url",
    ] {
        assert!(checked_url(refused).is_err(), "{refused}");
    }
}

/// One HTTP request on a loopback listener: (request line and headers, body).
async fn one_request(listener: tokio::net::TcpListener, status: &'static str) -> (String, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head, length) = loop {
        let n = socket.read(&mut chunk).await.unwrap();
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            buf.drain(..end + 4);
            break (head, length);
        }
        assert!(n > 0, "closed early");
    };
    while buf.len() < length {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "closed early");
        buf.extend_from_slice(&chunk[..n]);
    }
    let reply = format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
    socket.write_all(reply.as_bytes()).await.unwrap();
    (head, String::from_utf8(buf).unwrap())
}

#[tokio::test]
async fn the_url_gets_the_same_json_in_a_post() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let server = tokio::spawn(one_request(listener, "200 OK"));
    let event = event("$(nothing) \"quoted\"");
    let outcome = runner(COMMAND_TIMEOUT).url(&url, &event).await;
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(outcome.code, Some(200));
    let (head, body) = server.await.unwrap();
    assert!(head.starts_with("POST /hook HTTP/1.1"), "{head}");
    assert!(
        head.to_ascii_lowercase()
            .contains("content-type: application/json"),
        "{head}"
    );
    assert!(
        !head.to_ascii_lowercase().contains("authorization"),
        "{head}"
    );
    let json: Event = serde_json::from_str(&body).unwrap();
    assert_eq!(json, event);

    // A refusal is reported, not retried.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let server = tokio::spawn(one_request(listener, "500 Internal Server Error"));
    let outcome = runner(COMMAND_TIMEOUT).url(&url, &event).await;
    server.await.unwrap();
    assert!(!outcome.ok);
    assert_eq!(outcome.code, Some(500));
}

#[tokio::test]
async fn a_failed_call_never_reports_the_secret_part_of_the_url() {
    // Nothing listens on a port we just freed: the connection is refused.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let url = format!("http://user:pass-secret@127.0.0.1:{port}/services/T0/path-secret?token=query-secret");
    let outcome = runner(COMMAND_TIMEOUT).url(&url, &event("x")).await;
    assert!(!outcome.ok);
    let error = outcome.error.unwrap();
    assert!(error.contains(&format!("127.0.0.1:{port}")), "{error}");
    for secret in ["pass-secret", "path-secret", "query-secret", "T0"] {
        assert!(!error.contains(secret), "URL secret leaked: {error}");
    }
}

#[tokio::test]
async fn plain_http_to_another_computer_is_never_called() {
    // Port 9 on a documentation address: refused before any connection.
    let outcome = runner(COMMAND_TIMEOUT)
        .url("http://192.0.2.1:9/hook", &event("x"))
        .await;
    assert!(!outcome.ok);
    assert!(outcome.error.unwrap().contains("https"));
}

#[test]
fn the_setting_is_saved_for_this_user_only_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    assert!(load(dir.path()).unwrap().is_off(), "off by default");
    let saved = save(
        dir.path(),
        NotifyHookSettings {
            command: "  say done  ".into(),
            url: "https://hooks.example.com/x ".into(),
        },
    )
    .unwrap();
    assert_eq!(saved.command, "say done");
    assert_eq!(saved.url, "https://hooks.example.com/x");
    assert_eq!(load(dir.path()).unwrap(), saved);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path().join(FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Someone loosened it: not run until saved again.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(load(dir.path()).is_err());
        assert!(status(dir.path()).settings.is_off(), "reads as off");
        save(dir.path(), saved.clone()).unwrap();
        assert_eq!(load(dir.path()).unwrap(), saved);
    }

    for bad in [
        NotifyHookSettings {
            // Double quotes group arguments on both Unix and Windows.
            command: "say \"unclosed".into(),
            url: String::new(),
        },
        NotifyHookSettings {
            command: String::new(),
            url: "http://example.com/".into(),
        },
        NotifyHookSettings {
            command: "x".repeat(MAX_SETTING_LEN + 1),
            url: String::new(),
        },
    ] {
        assert!(save(dir.path(), bad).is_err());
    }
    assert_eq!(
        load(dir.path()).unwrap(),
        saved,
        "a refused save keeps the old one"
    );

    // Off again.
    save(dir.path(), NotifyHookSettings::default()).unwrap();
    assert!(load(dir.path()).unwrap().is_off());
    std::fs::write(dir.path().join(FILE), b"{not json").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            dir.path().join(FILE),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    assert!(load(dir.path()).is_err(), "corrupt: nothing runs");
}

#[test]
fn the_rpcs_never_leave_this_computer() {
    for method in [GET_METHOD, SET_METHOD, TEST_METHOD] {
        assert!(handles(method));
        assert!(
            halterio_rpc::methods::ALL.contains(&method),
            "{method} is listed"
        );
        assert_eq!(
            halterio_remote::policy::rule(method),
            halterio_remote::Rule::LocalOnly,
            "{method}: denied over Direct Link"
        );
        assert!(
            !crate::rpc::forwardable(method),
            "{method}: never forwarded"
        );
    }
}

#[tokio::test]
async fn the_relay_refuses_every_hook_method() {
    struct Inner;
    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for Inner {
        async fn handle(&self, _: &str, _: Json) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(serde_json::json!("served")))
        }
    }
    let service = refuse_over_relay(Arc::new(Inner));
    for method in [GET_METHOD, SET_METHOD, TEST_METHOD] {
        let params = serde_json::json!({ "command": "touch /tmp/x" });
        assert!(service.handle(method, params).await.is_err(), "{method}");
    }
    assert!(
        service
            .handle(halterio_rpc::methods::GET_KEEP_AWAKE, serde_json::json!({}))
            .await
            .is_ok()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn firing_runs_the_saved_hook_in_the_background_two_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    // Each run appends its title, then waits so the runs overlap.
    let command = format!(
        "/bin/sh -c 'printf \"%s\\n\" \"$HALTERIO_NOTIFY_TITLE\" >> \"$0/fired\"; sleep 1' '{}'",
        out.display()
    );
    save(
        dir.path(),
        NotifyHookSettings {
            command,
            url: String::new(),
        },
    )
    .unwrap();
    let runner = runner(COMMAND_TIMEOUT);
    for title in ["one", "two", "three"] {
        runner.fire(dir.path(), event(title));
    }
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let fired = std::fs::read_to_string(out.join("fired")).unwrap();
    let mut lines: Vec<&str> = fired.lines().collect();
    lines.sort();
    assert_eq!(lines, ["one", "two"], "the third found two running");
    // Both finished: the next one runs.
    runner.fire(dir.path(), event("four"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        std::fs::read_to_string(out.join("fired"))
            .unwrap()
            .contains("four")
    );

    // "Send test" runs it once, with the test flag.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let reply = runner.test(dir.path()).await.unwrap();
    assert!(reply.command.unwrap().ok);
    assert!(reply.url.is_none());
    assert!(
        std::fs::read_to_string(out.join("fired"))
            .unwrap()
            .lines()
            .any(|line| line == "Halterio")
    );
}

#[tokio::test]
async fn nothing_is_saved_nothing_runs() {
    let dir = tempfile::tempdir().unwrap();
    runner(COMMAND_TIMEOUT).fire(dir.path(), event("x"));
    assert!(runner(COMMAND_TIMEOUT).test(dir.path()).await.is_err());
}

#[test]
fn agent_update_banners_have_a_link_but_no_session() {
    let event = Event::new(
        Kind::Notice,
        "2 agent updates available",
        "Coding agent updates are ready",
        Some(halterio_notify::AGENT_UPDATES_TARGET),
    );
    assert_eq!(event.chat_id, None);
    assert_eq!(
        event.link.as_deref(),
        Some("halterio://notification/__halterio_agent_updates__")
    );
    let env = Event::new(Kind::Done, "a\0b", "c", None).env();
    assert!(env.contains(&("HALTERIO_NOTIFY_TITLE", "ab".into())));
    assert!(env.contains(&("HALTERIO_NOTIFY_KIND", "done".into())));
    assert!(env.contains(&("HALTERIO_NOTIFY_CHAT_ID", String::new())));
}

#[test]
fn a_program_in_the_home_folder_can_start_with_a_tilde() {
    let home = Path::new("/home/me");
    assert_eq!(
        Path::new(&expand_home("~/bin/hook", Some(home))),
        Path::new("/home/me/bin/hook")
    );
    assert_eq!(expand_home("~other/hook", Some(home)), "~other/hook");
    assert_eq!(expand_home("/bin/~/x", Some(home)), "/bin/~/x");
    assert_eq!(expand_home("~/bin/hook", None), "~/bin/hook");
}
