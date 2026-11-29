//! Transport-layer error type. Every variant maps to a Python `ProtocolError`
//! / `ssl.SSLError` / `socket.timeout` path in `transport.py`.

use std::io;

/// Errors from the UDP/DTLS link layer. All are fatal to the link — matching
/// dimpl's contract — so callers should drop the `Link` and reconnect.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("socket i/o: {0}")]
    Io(#[from] io::Error),

    #[error("dtls engine: {0}")]
    Dtls(#[from] dimpl::Error),

    #[error("frame decode: {0}")]
    Decode(#[from] postcard::Error),

    #[error("identity/certificate: {0}")]
    Certificate(String),

    /// Client must pin the server's SHA-256 fingerprint — refuses to connect
    /// without one (Python `connect_tls` raised `ValueError` for this).
    #[error("a SHA-256 certificate fingerprint is required")]
    FingerprintRequired,

    #[error("server certificate fingerprint mismatch")]
    FingerprintMismatch,

    /// Pairing token policy, enforced before any wire traffic
    /// (Python required `len(token) >= 32`).
    #[error("pairing token must contain at least 32 characters")]
    WeakToken,

    /// Peer sent a wrong (or malformed) auth frame.
    #[error("peer rejected: bad pairing token")]
    AuthRejected,

    /// Peer never finished the handshake/auth exchange in time.
    #[error("timed out during handshake or auth")]
    HandshakeTimeout,

    /// Encoded frame exceeds what fits in a DTLS record.
    #[error("frame too large ({0} bytes)")]
    FrameTooLarge(usize),

    /// Unexpected frame ordering (`Ready` before `ClientReady`, etc.).
    #[error("protocol violation: {0}")]
    Protocol(&'static str),

    /// The link is closed — cleanly or by drop of the driver task.
    #[error("link closed")]
    Closed,
}
