//! lp-net — TCP transport for the LocalPocket core.
//!
//! - [`framing`]: length-prefixed frames (u32 big-endian length + body) over a TCP stream,
//!   exposed as [`TcpFrameSender`] / [`TcpFrameReceiver`] which implement lp-model's
//!   [`FrameSender`](lp_model::FrameSender) / [`FrameReceiver`](lp_model::FrameReceiver).
//! - [`Listener`] (bind, accept, `Stream` of connections) and [`dial`] (connect with timeout).
//! - [`Endpoint`]: `host:port` parsing and resolution (Bonjour results and manual entry).
//! - [`Backoff`]: exponential back-off with jitter.
//! - [`NetworkGate`]: the "sync allowed on this network" flag from the platform (architecture §7.4).
//!   [`ListenerService`] and [`PeerDialer`] obey it: when it turns `false` they close their
//!   listening socket and stop dialing.
//!
//! The transport carries raw frames. Encryption (Noise) and the sync protocol are layered on top
//! by `lp-crypto` and `lp-sync`. Nothing here logs payloads.

pub mod backoff;
pub mod dialer;
pub mod endpoint;
pub mod framing;
pub mod gate;
pub mod listener;
mod socket;

pub use backoff::Backoff;
pub use dialer::{DialerConfig, DialerStatus, PeerDialer};
pub use endpoint::Endpoint;
pub use framing::{
    FrameReader, FrameWriter, TcpFrameReceiver, TcpFrameSender, FRAME_OVERHEAD_BYTES,
    MAX_WIRE_FRAME_BYTES,
};
pub use gate::NetworkGate;
pub use listener::{dial, dial_endpoint, dial_with, Connection, Listener, ListenerService};
pub use socket::SocketOptions;
