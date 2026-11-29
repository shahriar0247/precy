//! Datagram plumbing: one abstraction for "send/recv UDP packets to a single
//! peer", and the `UdpHub` that demultiplexes one bound socket into per-peer
//! channels — required because a host serves many clients over a single UDP
//! socket (unlike TCP where `accept()` hands each peer its own fd).

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::net::UdpSocket;
use tokio::sync::mpsc;

/// Async datagram endpoint for the Sans-IO DTLS driver.
///
/// `recv` returns `None` when the endpoint is closed — the driver treats
/// that as link death (dimpl itself has no notion of "the wire is gone").
pub trait DatagramIo: Send + 'static {
    fn send(&self, data: &[u8]) -> impl Future<Output = io::Result<()>> + Send;
    fn recv(&mut self) -> impl Future<Output = Option<Vec<u8>>> + Send;
}

/// Client side: one socket `connect()`ed to one peer.
pub struct SocketIo(pub UdpSocket);

impl DatagramIo for SocketIo {
    async fn send(&self, data: &[u8]) -> io::Result<()> {
        self.0.send(data).await.map(|_| ())
    }

    async fn recv(&mut self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 64 * 1024];
        match self.0.recv(&mut buf).await {
            Ok(n) => {
                buf.truncate(n);
                Some(buf)
            }
            Err(_) => None,
        }
    }
}

type Routes = Arc<Mutex<HashMap<SocketAddr, mpsc::Sender<Vec<u8>>>>>;

/// Server side: one peer's slice of a `UdpHub`. Reads come from the hub's
/// demux channel; writes go straight back through the shared socket.
/// Dropping removes the route so the same address can reconnect fresh.
pub struct PeerDatagrams {
    peer: SocketAddr,
    socket: Arc<UdpSocket>,
    rx: mpsc::Receiver<Vec<u8>>,
    routes: Routes,
}

impl PeerDatagrams {
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }
}

impl DatagramIo for PeerDatagrams {
    async fn send(&self, data: &[u8]) -> io::Result<()> {
        self.socket.send_to(data, self.peer).await.map(|_| ())
    }

    async fn recv(&mut self) -> Option<Vec<u8>> {
        self.rx.recv().await
    }
}

impl Drop for PeerDatagrams {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.peer);
    }
}

/// One UDP socket fanning out to per-peer `PeerDatagrams` by source address.
/// First datagram of a new address is preserved — it's the ClientHello that
/// kicks off that peer's handshake.
pub struct UdpHub {
    local: SocketAddr,
    incoming: mpsc::Receiver<PeerDatagrams>,
}

impl UdpHub {
    pub async fn bind(addr: SocketAddr) -> io::Result<Self> {
        let socket = Arc::new(UdpSocket::bind(addr).await?);
        let local = socket.local_addr()?;
        let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
        let (incoming_tx, incoming) = mpsc::channel(64);

        let recv_socket = socket.clone();
        let recv_routes = routes.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let (n, peer) = match recv_socket.recv_from(&mut buf).await {
                    Ok(v) => v,
                    Err(_) => break,
                };
                let data = buf[..n].to_vec();
                let mut routes = recv_routes.lock().unwrap();
                if let Some(ch) = routes.get(&peer) {
                    // Channel full = peer is flooding or dead; the DTLS layer
                    // is unreliable-by-design so dropping is correct here.
                    let _ = ch.try_send(data);
                    continue;
                }
                let (tx, rx) = mpsc::channel(128);
                let _ = tx.try_send(data);
                routes.insert(peer, tx);
                let pd = PeerDatagrams {
                    peer,
                    socket: recv_socket.clone(),
                    rx,
                    routes: recv_routes.clone(),
                };
                if incoming_tx.try_send(pd).is_err() {
                    // Nobody is accepting peers — drop the route so a later
                    // packet can still form a session.
                    routes.remove(&peer);
                }
            }
        });

        Ok(Self { local, incoming })
    }

    /// Next new peer's datagram endpoint. `None` only once the hub's socket
    /// dies — treat like `accept()` returning `None`.
    pub async fn accept(&mut self) -> Option<PeerDatagrams> {
        self.incoming.recv().await
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }
}
