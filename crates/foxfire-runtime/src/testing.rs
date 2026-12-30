use crate::{FrameTransport, Grants, RpcServer};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Connect an in-memory peer, exposing the task and grant policy for test control.
pub fn link(server: &RpcServer, principal: &str) -> (FrameTransport, JoinHandle<()>, watch::Sender<Grants>) {
    let (peer, transport) = FrameTransport::pair();
    let (policy, grants) = watch::channel(Grants::all());
    let server = server.clone();
    let principal = principal.to_owned();
    let task = tokio::spawn(async move { server.serve(transport, principal, grants).await });
    (peer, task, policy)
}

/// Native runtime test servers listening on ephemeral loopback ports.
#[cfg(feature = "websocket")]
pub mod websocket {
    use crate::{FrameTransport, Grants, RpcServer};
    use std::io;
    use tokio::net::TcpListener;
    use tokio::sync::watch;
    use tokio_tungstenite::accept_async;

    /// Bind a loopback listener and return the runtime URL.
    pub async fn bind() -> io::Result<(TcpListener, String)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("ws://{}/blocks/v1", listener.local_addr()?);
        Ok((listener, url))
    }

    /// Accept one runtime transport.
    pub async fn accept(listener: &TcpListener) -> io::Result<FrameTransport> {
        let (stream, _) = listener.accept().await?;
        let socket = accept_async(stream).await.map_err(io::Error::other)?;
        Ok(FrameTransport::from_websocket(socket))
    }

    /// Serve a test workspace with all grants.
    pub async fn serve(server: &RpcServer, transport: FrameTransport) {
        server.serve(transport, "workspace".into(), watch::channel(Grants::all()).1).await;
    }
}
