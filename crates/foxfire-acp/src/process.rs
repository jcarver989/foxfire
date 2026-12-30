use agent_client_protocol::{Agent, ByteStreams, Client, ConnectTo, Error};
use std::io;
use std::process::Stdio;
use tokio::process::{Child, Command};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// A stdio ACP agent killed when its transport is dropped.
pub struct AgentProcess {
    child: Child,
}

impl AgentProcess {
    /// Start the configured command with private ACP pipes and inherited stderr.
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let child =
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).kill_on_drop(true).spawn()?;
        Ok(Self { child })
    }
}

impl ConnectTo<Client> for AgentProcess {
    async fn connect_to(mut self, client: impl ConnectTo<Agent>) -> Result<(), Error> {
        let (Some(stdin), Some(stdout)) = (self.child.stdin.take(), self.child.stdout.take()) else {
            unreachable!("both pipes were requested at spawn");
        };
        let streams = ByteStreams::new(stdin.compat_write(), stdout.compat());
        // Descendants can keep stdout open after the agent exits.
        let status = tokio::select! {
            result = ConnectTo::<Client>::connect_to(streams, client) => return result,
            status = self.child.wait() => status.map_err(Error::into_internal_error)?,
        };
        if status.success() {
            Ok(())
        } else {
            Err(Error::into_internal_error(io::Error::other(format!("agent exited with {status}"))))
        }
    }
}
