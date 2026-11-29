//! Send-side event buffering: coalesces relative moves, rate-limits output,
//! and drops stale moves — never stale discrete events.
//!
//! Ported from `precision_kvm/transport.py` (`EventBuffer`). The ordering
//! guarantees matter more than the code: discrete events (keys, buttons)
//! must be delivered or the link dies; moves are expendable.

mod buffer;
mod datagram;
mod error;
mod identity;
mod link;

pub use buffer::{BackpressureError, Buffered, EventBuffer, Metrics};
pub use datagram::{DatagramIo, PeerDatagrams, SocketIo, UdpHub};
pub use error::NetError;
pub use identity::{Identity, fingerprint_hex, fingerprints_match};
pub use link::{Link, LinkConfig, PeerHello};
