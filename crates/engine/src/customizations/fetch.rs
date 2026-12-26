//! `halterio.fetch` for a customization's service, held to its network
//! rules ([`halterio_customize::guard::net`]): the host must be one it may
//! ask, every address the name resolves to must be one it may reach
//! (never link-local space such as `169.254.169.254`, and this device or
//! your network only when named exactly), the connection goes to an address
//! that was checked (no second lookup, no proxy), and each redirect is
//! checked the same way before it's followed.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use halterio_customize::guard::net::Policy;
use serde_json::{Value as Json, json};

const MAX_REDIRECTS: usize = 5;
const MAX_BODY: usize = 4 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Where `url` may be reached, checked: the addresses to connect to.
pub(super) async fn check(policy: &Policy, url: &reqwest::Url) -> Result<Vec<SocketAddr>, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("Only http and https: not {}", url.scheme()));
    }
    let host = url.host_str().ok_or("The URL has no host")?.to_owned();
    let port = url.port_or_known_default().ok_or("The URL has no port")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("A URL can't carry a user or password: send credentials in a header".into());
    }
    policy.host(&host, port)?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((bare, port))
            .await
            .map_err(|e| format!("{host} didn't resolve: {e}"))?
            .collect(),
    };
    if addresses.is_empty() {
        return Err(format!("{host} didn't resolve"));
    }
    // Every address it resolves to, not only the first: a name that also
    // resolves somewhere private is refused outright.
    for address in &addresses {
        policy.address(&host, port, address.ip())?;
    }
    Ok(addresses)
}

pub(super) async fn fetch(policy: &Policy, asked: Json) -> Result<Json, String> {
    let mut url = reqwest::Url::parse(asked["url"].as_str().unwrap_or_default())
        .map_err(|e| format!("Not a URL: {e}"))?;
    let mut method = reqwest::Method::from_bytes(
        asked["method"].as_str().unwrap_or("GET").to_ascii_uppercase().as_bytes(),
    )
    .map_err(|_| "Not an HTTP method")?;
    let timeout = asked["timeout"]
        .as_f64()
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| Duration::from_secs_f64(s.min(120.0)))
        .unwrap_or(DEFAULT_TIMEOUT);
    let headers: Vec<(String, String)> = asked["headers"]
        .as_object()
        .map(|h| {
            h.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                .collect()
        })
        .unwrap_or_default();
    let mut body = asked["body"].as_str().map(str::to_owned);
    for _ in 0..=MAX_REDIRECTS {
        let addresses = check(policy, &url).await?;
        let host = url.host_str().unwrap_or_default().to_owned();
        let port = url.port_or_known_default().unwrap_or(443);
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(timeout);
        // Connect to the addresses just checked, never a fresh lookup.
        let bare = host.trim_start_matches('[').trim_end_matches(']').to_owned();
        if bare.parse::<IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(&bare, &addresses);
        }
        let client = builder.build().map_err(|e| e.to_string())?;
        let mut request = client.request(method.clone(), url.clone());
        for (name, value) in &headers {
            policy.header(&host, port, name)?;
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(body) = &body {
            request = request.body(body.clone());
        }
        let response = request.send().await.map_err(|e| format!("The request failed: {e}"))?;
        let status = response.status();
        if status.is_redirection()
            && let Some(location) = response.headers().get(reqwest::header::LOCATION)
        {
            let location = location.to_str().map_err(|_| "A redirect to a garbled place")?;
            url = url.join(location).map_err(|e| format!("A redirect to a bad URL: {e}"))?;
            if status == reqwest::StatusCode::SEE_OTHER
                || ((status == reqwest::StatusCode::MOVED_PERMANENTLY
                    || status == reqwest::StatusCode::FOUND)
                    && method == reqwest::Method::POST)
            {
                method = reqwest::Method::GET;
                body = None;
            }
            continue;
        }
        let headers: serde_json::Map<String, Json> = response
            .headers()
            .iter()
            .filter(|(name, _)| name.as_str() != "set-cookie")
            .filter_map(|(name, value)| Some((name.to_string(), json!(value.to_str().ok()?))))
            .collect();
        let mut bytes = Vec::new();
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if bytes.len() + chunk.len() > MAX_BODY {
                return Err(format!("The answer is over {} MB", MAX_BODY >> 20));
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(json!({
            "status": status.as_u16(),
            "headers": headers,
            "body": String::from_utf8_lossy(&bytes),
        }));
    }
    Err(format!("More than {MAX_REDIRECTS} redirects"))
}
