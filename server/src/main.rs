//! `magicbar-server`: run the server.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use magicbar_protocol::fingerprint;
use magicbar_server::{Server, hex};

#[derive(Parser)]
#[command(name = "magicbar-server", version, about = "The magicbar server")]
struct Args {
    /// Address to listen on.
    #[arg(long, default_value = "0.0.0.0:7700")]
    listen: String,
    /// Where the key and logins are kept.
    #[arg(long, default_value = "server-data")]
    data: PathBuf,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let server = Arc::new(Server::open(&args.data)?);
    let key = server.public_key();
    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    println!("magicbar server on {}", listener.local_addr()?);
    println!("key {}  {}", fingerprint(&key), hex(&key));
    println!(
        "point a board at it: magicbar usb server set HOST:{} {}",
        listener.local_addr()?.port(),
        hex(&key)
    );
    tokio::select! {
        result = server.serve(listener) => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}
