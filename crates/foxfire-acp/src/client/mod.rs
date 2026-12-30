#[cfg(feature = "client")]
mod error;
mod event;
#[cfg(feature = "client")]
pub(crate) mod platform;
#[cfg(feature = "client")]
mod session;

#[cfg(feature = "client")]
pub use error::AcpClientError;
pub use event::AcpEvent;
#[cfg(feature = "client")]
pub use session::{AcpClient, AcpClientHandle, connect_acp_client, initialize_request, replay_complete};
