//! Browser state shared by the chrome and platform host. No native handles.
use std::net::IpAddr;

/// NSEvent supplies characters, while GPUI bindings name non-printing keys.
/// Shift+Tab can arrive as NSBackTabCharacter rather than a literal tab.
#[cfg(any(target_os = "macos", test))]
pub(super) fn native_shortcut_key(characters: &str) -> &str {
    match characters {
        "\t" | "\u{19}" => "tab",
        other => other,
    }
}

#[cfg(test)]
mod native_shortcut_tests {
    use super::*;

    #[test]
    fn native_tabs_match_the_configured_navigation_keystrokes() {
        for (characters, modifiers, binding) in [
            ("\t", "ctrl-", "ctrl-tab"),
            ("\t", "ctrl-shift-", "ctrl-shift-tab"),
            ("\u{19}", "ctrl-shift-", "ctrl-shift-tab"),
            ("\t", "alt-", "alt-tab"),
            ("l", "cmd-", "cmd-l"),
        ] {
            let native = format!("{modifiers}{}", native_shortcut_key(characters));
            assert_eq!(
                gpui::Keystroke::parse(&native).unwrap(),
                gpui::Keystroke::parse(binding).unwrap(),
            );
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct PageState {
    pub url: Option<String>,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub error: Option<String>,
}

impl PageState {
    pub fn label(&self) -> String {
        if !self.title.trim().is_empty() {
            self.title.clone()
        } else {
            self.url
                .as_deref()
                .and_then(|s| url::Url::parse(s).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_else(|| "Browser".into())
        }
    }
}

pub fn loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

fn unspecified(url: &url::Url) -> bool {
    matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_unspecified())
}

/// The port of a page on whichever computer runs the browser: `localhost`, a
/// loopback address, or the `0.0.0.0` dev servers print. Not one of
/// Halterio's own preview addresses, which already reach another computer.
pub fn own_localhost(url: &str) -> Option<u16> {
    let url = url::Url::parse(url).ok()?;
    if !loopback(&url) && !unspecified(&url) {
        return None;
    }
    let preview = url.port() == Some(halterio_proto::PREVIEW_PROXY_PORT)
        && url
            .host_str()
            .is_some_and(|host| host.ends_with(".localhost"));
    (!preview).then(|| url.port_or_known_default()).flatten()
}

/// The addresses a page may go to and keep its browser context, in a session
/// on another computer (`there.rs`).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Area {
    #[default]
    Anywhere,
    /// The other computer's loopback.
    Computer,
    /// Everything but that.
    Elsewhere,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Area {
    pub fn holds(self, url: &str) -> bool {
        match self {
            Self::Anywhere => true,
            Self::Computer => own_localhost(url).is_some(),
            Self::Elsewhere => own_localhost(url).is_none(),
        }
    }
}

/// Where `url`, a `localhost` address as the computer in `previews` means
/// it, opens on this one: the preview address of the server on that port,
/// with the same path, query and fragment. None when no such server is
/// listed, while previews have a problem (another program may have their
/// port), for `https` (previews are plain HTTP) and for a name under
/// `.localhost`, which its server tells apart.
pub fn preview_address(url: &str, previews: &halterio_proto::PreviewSnapshot) -> Option<String> {
    let port = own_localhost(url).filter(|_| previews.error.is_none())?;
    let from = url::Url::parse(url).ok()?;
    let named = matches!(from.host(), Some(url::Host::Domain(host)) if host != "localhost");
    if from.scheme() != "http" || named {
        return None;
    }
    let service = previews.services.iter().find(|s| s.port == port)?;
    let mut to = url::Url::parse(&service.url(previews.proxy_port)).ok()?;
    to.set_path(from.path());
    to.set_query(from.query());
    to.set_fragment(from.fragment());
    Some(to.into())
}

pub fn normalize_address(input: &str) -> Result<String, &'static str> {
    let text = input.trim();
    if text.is_empty() {
        return Err("Enter a website or localhost address.");
    }
    if text.chars().any(|c| c.is_control()) {
        return Err("This address contains invalid characters.");
    }
    // A port alone ("3000", ":3000") is a local server's.
    let digits = text.strip_prefix(':').unwrap_or(text);
    if digits.chars().all(|c| c.is_ascii_digit()) {
        return match digits.parse::<u16>() {
            Ok(port) if port > 0 => Ok(format!("http://localhost:{port}/")),
            _ => Err("Ports go from 1 to 65535."),
        };
    }
    // A bare host:port looks like a URI scheme to a URL parser. Only accept
    // that ambiguity when the suffix is an actual numeric port.
    let authority = text.split(['/', '?', '#']).next().unwrap_or(text);
    let host_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    let explicit =
        text.contains("://") || (text.contains(':') && !host_port && !text.starts_with('['));
    let mut parsed = url::Url::parse(&if explicit {
        text.to_owned()
    } else {
        format!("https://{text}")
    })
    .map_err(|_| "Enter a valid website or localhost address.")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http and https addresses are supported.");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Use an address without an embedded username or password.");
    }
    if !explicit && (loopback(&parsed) || unspecified(&parsed)) {
        let _ = parsed.set_scheme("http");
    }
    Ok(parsed.into())
}

/// Chat links require an explicit web authority; never infer a scheme or
/// silently strip controls, credentials, malformed escapes or backslashes.
pub fn transcript_address(input: &str) -> Result<String, &'static str> {
    let lower = input.to_ascii_lowercase();
    let authority = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or("Only explicit http and https links are supported.")?;
    if input.chars().any(|c| c.is_control() || c.is_whitespace())
        || input.contains('\\')
        || authority.is_empty()
        || authority.starts_with(['/', '?', '#'])
    {
        return Err("This link contains an invalid address.");
    }
    for (i, byte) in input.bytes().enumerate() {
        if byte == b'%'
            && !input
                .as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            return Err("This link contains an invalid escape.");
        }
    }
    normalize_address(input)
}

pub fn allowed_navigation(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// Subframe navigations: web content, including a frame's own documents
/// (`about:blank`, `about:srcdoc`, `data:`, `blob:`) — never a scheme that
/// leaves the page (`file:`, `javascript:`, app links).
pub fn allowed_frame_navigation(address: &str) -> bool {
    allowed_navigation(address)
        || url::Url::parse(address).is_ok_and(|u| matches!(u.scheme(), "about" | "data" | "blob"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presentation {
    #[default]
    Hidden,
    Live,
    /// Keep rendering while GPUI owns drag input.
    Passthrough,
}

pub fn presentation(active: bool, dragging: bool) -> Presentation {
    if !active {
        Presentation::Hidden
    } else if dragging {
        Presentation::Passthrough
    } else {
        Presentation::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn another_computers_localhost_becomes_its_preview_address() {
        let previews = halterio_proto::PreviewSnapshot {
            services: vec![
                serde_json::from_value(serde_json::json!({
                    "id": "web", "projectId": "p", "projectName": "site", "projectCwd": "/site",
                    "deviceId": "cloud", "deviceName": "Cloud computer",
                    "hostname": "cloud.site.localhost", "name": "Vite", "port": 5173, "pid": 1,
                    "cwd": "/site", "startedAt": 0, "halterioOwned": true,
                }))
                .unwrap(),
            ],
            proxy_port: 7331,
            ..Default::default()
        };
        let to = |url: &str| preview_address(url, &previews);
        for host in ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"] {
            assert_eq!(
                to(&format!("http://{host}:5173/a/b?c=1#d")).as_deref(),
                Some("http://cloud.site.localhost:7331/a/b?c=1#d"),
                "{host}"
            );
        }
        // Not listed, not plain HTTP, a name its server tells apart, and
        // addresses that are no computer's own.
        for url in [
            "http://localhost:3000/",
            "https://localhost:5173/",
            "http://admin.localhost:5173/",
            "http://example.com:5173/",
            "http://cloud.site.localhost:7331/a",
        ] {
            assert_eq!(to(url), None, "{url}");
        }
        // Whatever answers on the previews' port isn't Halterio.
        let taken = halterio_proto::PreviewSnapshot {
            error: Some("Local previews could not listen on port 7331".into()),
            ..previews.clone()
        };
        assert_eq!(preview_address("http://localhost:5173/", &taken), None);
        assert_eq!(own_localhost("http://localhost/"), Some(80));
        assert_eq!(own_localhost("http://cloud.site.localhost:7331/a"), None);
        assert_eq!(own_localhost("https://example.com/"), None);
    }

    #[test]
    fn a_page_changes_contexts_only_between_a_computer_and_the_internet() {
        let there = [
            "http://localhost:5173/a",
            "https://127.0.0.1:8443/",
            "http://app.localhost:3000/",
        ];
        // A preview address leads to its computer from here.
        let elsewhere = ["https://example.com/", "http://cloud.site.localhost:7331/"];
        for url in there {
            assert!(Area::Computer.holds(url) && !Area::Elsewhere.holds(url), "{url}");
        }
        for url in elsewhere {
            assert!(!Area::Computer.holds(url) && Area::Elsewhere.holds(url), "{url}");
        }
        assert!(there.iter().chain(&elsewhere).all(|url| Area::Anywhere.holds(url)));
    }

    #[test]
    fn normalizes_web_addresses_and_loopback_ports() {
        for (input, expected) in [
            ("localhost:3000", "http://localhost:3000/"),
            ("127.0.0.1:5173/a?x=1", "http://127.0.0.1:5173/a?x=1"),
            ("[::1]:8080", "http://[::1]:8080/"),
            ("[::1]", "http://[::1]/"),
            (" app.localhost:3000 ", "http://app.localhost:3000/"),
            ("example.com/path", "https://example.com/path"),
            ("https://localhost:3000", "https://localhost:3000/"),
            ("http://example.com", "http://example.com/"),
            ("0.0.0.0:8000", "http://0.0.0.0:8000/"),
            ("3000", "http://localhost:3000/"),
            (":5173", "http://localhost:5173/"),
        ] {
            assert_eq!(normalize_address(input), Ok(expected.into()), "{input}");
        }
    }
    #[test]
    fn rejects_non_web_schemes_credentials_and_bad_input() {
        for input in [
            "",
            "javascript:alert(1)",
            "file:///tmp/a",
            "data:text/html,hi",
            "halterio://open/chat/a",
            "https://user:pass@example.com",
            "https://",
            "two words",
            "https://example.com/\nsecret",
            "0",
            "70000",
            ":",
        ] {
            assert!(normalize_address(input).is_err(), "{input}");
        }
        assert!(!allowed_navigation("javascript:alert(1)"));
        assert!(!allowed_navigation("https://user@example.com/"));
    }
    #[test]
    fn frames_load_web_content_but_never_leave_the_page() {
        for ok in [
            "https://example.com/embed",
            "about:blank",
            "about:srcdoc",
            "data:text/html,hi",
            "blob:https://example.com/0f3e",
        ] {
            assert!(allowed_frame_navigation(ok), "{ok}");
        }
        for blocked in [
            "halterio://open/chat/a",
            "ms-settings:privacy",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "mailto:a@example.com",
            "",
        ] {
            assert!(!allowed_frame_navigation(blocked), "{blocked}");
        }
    }
    #[test]
    fn native_visibility_never_outlives_its_surface() {
        assert_eq!(presentation(false, false), Presentation::Hidden);
        assert_eq!(presentation(false, true), Presentation::Hidden);
        assert_eq!(presentation(true, true), Presentation::Passthrough);
        assert_eq!(presentation(true, false), Presentation::Live);
    }
    #[test]
    fn tab_labels_fall_back_to_host_then_browser() {
        let mut page = PageState::default();
        assert_eq!(page.label(), "Browser");
        page.url = Some("http://localhost:3000/path".into());
        assert_eq!(page.label(), "localhost");
        page.title = "Local preview".into();
        assert_eq!(page.label(), "Local preview");
    }
}
