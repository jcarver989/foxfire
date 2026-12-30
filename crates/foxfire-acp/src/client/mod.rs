#[cfg(feature = "client")]
mod error;
mod event;
#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
mod session;

#[cfg(feature = "client")]
pub use error::{AcpClientError, LoadError};
pub use event::AcpEvent;
#[cfg(all(feature = "client", not(target_arch = "wasm32")))]
pub use session::{AcpClient, AcpClientHandle, connect_acp_client, initialize_request, replay_complete};
