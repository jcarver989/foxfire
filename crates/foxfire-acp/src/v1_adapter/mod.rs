//! Lets a client that speaks ACP v2 use an agent that speaks only v1.

mod translation;
mod updates;

use agent_client_protocol::{
    Agent, Channel, Client, ConnectTo, Error, RawJsonRpcId, RawJsonRpcMessage as Message, RawJsonRpcResponse,
    TransportFrame,
};
use futures::StreamExt;
use translation::V1Peer;

/// Relays v2 agents unchanged and adapts agents that select v1 at initialization.
pub struct V1Adapter<T>(T);

impl<T: ConnectTo<Client>> V1Adapter<T> {
    pub fn new(agent: T) -> Self {
        Self(agent)
    }
}

impl<T: ConnectTo<Client>> ConnectTo<Client> for V1Adapter<T> {
    async fn connect_to(self, client: impl ConnectTo<Agent>) -> Result<(), Error> {
        let (client_end, for_client) = Channel::duplex();
        let (agent_end, for_agent) = Channel::duplex();
        tokio::select! {
            result = ConnectTo::<Client>::connect_to(for_client, client) => result,
            result = ConnectTo::<Agent>::connect_to(for_agent, self.0) => result,
            result = relay(client_end, agent_end) => result,
        }
    }
}

#[derive(Clone, Copy)]
enum To {
    Client,
    Agent,
}

enum Mode {
    Negotiating,
    Initializing(RawJsonRpcId),
    Relaying,
    Translating(Box<V1Peer>),
}

async fn relay(mut client: Channel, mut agent: Channel) -> Result<(), Error> {
    let mut mode = Mode::Negotiating;
    loop {
        let (to, frame) = tokio::select! {
            frame = client.rx.next() => (To::Agent, frame),
            frame = agent.rx.next() => (To::Client, frame),
        };
        let Some(frame) = frame else { return Ok(()) };
        let send = |to, frame| {
            match to {
                To::Client => client.tx.unbounded_send(frame),
                To::Agent => agent.tx.unbounded_send(frame),
            }
            .map_err(Error::into_internal_error)
        };
        let TransportFrame::Single(mut message) = frame else {
            send(to, frame)?;
            continue;
        };
        match (&mut mode, to, &mut message) {
            (Mode::Negotiating, To::Agent, Message::Request(request)) if request.method.as_ref() == "initialize" => {
                mode = Mode::Initializing(request.id.clone());
            }
            (Mode::Initializing(id), To::Client, Message::Response(reply)) if reply.id() == id => {
                mode = match reply {
                    RawJsonRpcResponse::Result { result, .. } if result["protocolVersion"] == 1 => {
                        Mode::Translating(Box::new(V1Peer::introduce(result)))
                    }
                    _ => Mode::Relaying,
                };
            }
            (Mode::Translating(peer), to, _) => {
                for (to, message) in peer.route(to, message)? {
                    send(to, TransportFrame::Single(message))?;
                }
                continue;
            }
            _ => {}
        }
        send(to, TransportFrame::Single(message))?;
    }
}
