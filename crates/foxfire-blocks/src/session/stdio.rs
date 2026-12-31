use foxfire_runtime::{FrameTransport, MAX_FRAME_BYTES, TransportError};
use futures::{SinkExt, TryStreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};

/// Stdio carries one runtime JSON frame per line.
pub fn stdio_transport<T, U>(reader: T, writer: U) -> FrameTransport
where
    T: AsyncRead + Send + 'static,
    U: AsyncWrite + Send + 'static,
{
    let incoming =
        FramedRead::new(reader, LinesCodec::new_with_max_length(MAX_FRAME_BYTES)).map_err(|_| TransportError);
    let outgoing = SinkExt::<String>::sink_map_err(FramedWrite::new(writer, LinesCodec::new()), |_| TransportError);
    FrameTransport::new(incoming, outgoing)
}
