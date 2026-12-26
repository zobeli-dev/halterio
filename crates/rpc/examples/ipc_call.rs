//! Call one method on a running engine over its local IPC, as the UI does,
//! and print the reply (live checks and debugging):
//!
//!   HALTERIO_IPC_PORT=27991 HALTERIO_DATA_DIR=/tmp/engine \
//!     cargo run -p halterio-rpc --example ipc_call -- CloudComputers '{}'
//!
//! `HALTERIO_DATA_DIR` locates the IPC token; the port defaults to 28654.

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let Some(method) = args.next() else {
        eprintln!("usage: ipc_call <Method> [json params]");
        std::process::exit(2);
    };
    let params: serde_json::Value = match args.next() {
        Some(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
            eprintln!("params aren't JSON: {e}");
            std::process::exit(2)
        }),
        None => serde_json::json!({}),
    };
    let port = std::env::var("HALTERIO_IPC_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(28654);
    let data_dir = std::env::var_os("HALTERIO_DATA_DIR").map(std::path::PathBuf::from);
    let client = match halterio_rpc::connect_ipc(port, data_dir.as_deref()).await {
        Ok(client) => client,
        Err(e) => {
            eprintln!("no engine on 127.0.0.1:{port}: {e}");
            std::process::exit(1);
        }
    };
    match client.call(&method, params).await {
        Ok(reply) => println!("{reply}"),
        Err(e) => {
            eprintln!("{method} failed: {e}");
            std::process::exit(1);
        }
    }
}
