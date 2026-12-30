//! Any loopback port of a computer, for a device that already has a shell
//! there (docs/design/cloud-computer.md, "Pages the session runs").
//!
//! Only a Direct Link tunnel gets this connector: it needs the `terminal`
//! scope, which reaches the same ports with `curl`. The account's preview
//! mesh has no such check and keeps to the servers discovery found. The
//! viewer names a port, never an address.
use crate::{
    login::CallbackRoutes,
    mux::{BoxIo, Connector},
};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex, PoisonError},
};
use tokio::net::TcpStream;

/// Mux service ids of a loopback port: the prefix, then the port.
const SERVICE_PREFIX: &str = "port:";

pub fn service_id(port: u16) -> String {
    format!("{SERVICE_PREFIX}{port}")
}

/// Halterio's own ports on this computer.
#[derive(Clone, Default)]
pub(crate) struct Reserved(Arc<Mutex<HashSet<u16>>>);
impl Reserved {
    pub fn add(&self, port: u16) {
        let mut ports = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        ports.insert(port);
    }
    fn has(&self, port: u16) -> bool {
        port == halterio_proto::PREVIEW_PROXY_PORT
            || self
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&port)
    }
}

/// `inner`'s services, and any loopback port that isn't kept back.
pub(crate) struct Ports {
    pub inner: Arc<dyn Connector>,
    pub callbacks: CallbackRoutes,
    pub reserved: Reserved,
}

#[async_trait::async_trait]
impl Connector for Ports {
    async fn connect(&self, service: &str) -> anyhow::Result<BoxIo> {
        let Some(port) = service.strip_prefix(SERVICE_PREFIX) else {
            return self.inner.connect(service).await;
        };
        let port: u16 = port.parse()?;
        // A sign-in's callback answers once, to the browser that started it.
        anyhow::ensure!(
            port != 0 && !self.reserved.has(port) && !self.callbacks.waits_on(port),
            "this port isn't opened for other computers"
        );
        // Servers bind either family, as `localhost` in a browser there tries.
        let socket = match TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await {
            Ok(socket) => socket,
            Err(v4) => TcpStream::connect((Ipv6Addr::LOCALHOST, port))
                .await
                .map_err(|_| v4)?,
        };
        let _ = socket.set_nodelay(true);
        Ok(Box::new(socket))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    struct Listed;
    #[async_trait::async_trait]
    impl Connector for Listed {
        async fn connect(&self, service: &str) -> anyhow::Result<BoxIo> {
            anyhow::bail!("listed service {service}")
        }
    }

    async fn says_hi(listener: tokio::net::TcpListener) {
        use tokio::io::AsyncWriteExt;
        while let Ok((mut socket, _)) = listener.accept().await {
            let _ = socket.write_all(b"hi").await;
        }
    }

    #[tokio::test]
    async fn a_port_opens_on_either_loopback_and_halterios_own_never_do() {
        let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let own = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sign_in = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = |l: &tokio::net::TcpListener| l.local_addr().unwrap().port();
        let (open_port, own_port, sign_in_port) = (port(&open), port(&own), port(&sign_in));
        let mut wanted = vec![open_port];
        tokio::spawn(says_hi(open));
        if let Ok(v6) = tokio::net::TcpListener::bind("[::1]:0").await {
            wanted.push(port(&v6));
            tokio::spawn(says_hi(v6));
        }
        let callbacks = CallbackRoutes::default();
        callbacks.register("login", sign_in_port, "a", std::time::Duration::from_secs(60));
        let reserved = Reserved::default();
        reserved.add(own_port);
        let ports = Ports {
            inner: Arc::new(Listed),
            callbacks: callbacks.clone(),
            reserved,
        };
        for port in wanted {
            let mut socket = ports.connect(&service_id(port)).await.unwrap();
            let mut hi = String::new();
            socket.read_to_string(&mut hi).await.unwrap();
            assert_eq!(hi, "hi");
        }
        for port in [own_port, sign_in_port, halterio_proto::PREVIEW_PROXY_PORT, 0] {
            let refused = ports.connect(&service_id(port)).await.err().unwrap();
            assert!(refused.to_string().contains("isn't opened"), "{refused}");
        }
        // The sign-in over, its port is like any other.
        callbacks.remove("login");
        assert!(ports.connect(&service_id(sign_in_port)).await.is_ok());
        // A name is never dialed, and the rest is the listed servers'.
        for service in ["port:example.com:80", "port:", "port:70000"] {
            assert!(ports.connect(service).await.is_err());
        }
        let listed = ports.connect("web").await.err().unwrap();
        assert_eq!(listed.to_string(), "listed service web");
    }
}
