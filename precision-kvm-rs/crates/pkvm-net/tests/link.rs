//! End-to-end DTLS-over-UDP tests on loopback: handshake, cert pinning,
//! token auth, frame exchange, liveness. These replace `test_transport.py`'s
//! pairing/framing cases with real encrypted sessions.

use std::net::SocketAddr;
use std::time::Duration;

use pkvm_net::{Identity, Link, LinkConfig, NetError, PeerHello, UdpHub};
use pkvm_protocol::{Event, Frame};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn cfg(token: &str) -> LinkConfig {
    LinkConfig::new(token)
}

/// Spawn a hub + server accept task; returns (hub_addr, join handle).
async fn spawn_server(
    server_id: Identity,
    token: &str,
) -> (
    SocketAddr,
    tokio::task::JoinHandle<Result<(Link, PeerHello), NetError>>,
) {
    let mut hub = UdpHub::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let addr = hub.local_addr();
    let token = token.to_string();
    let server = tokio::spawn(async move {
        let io = hub.accept().await.unwrap();
        let peer = io.peer();
        Link::accept(io, peer, &server_id, LinkConfig::new(token)).await
    });
    (addr, server)
}

async fn connected_pair() -> (Link, Link, PeerHello) {
    let server_id = Identity::generate().unwrap();
    let server_fp = server_id.fingerprint();
    let (addr, server) = spawn_server(server_id, TOKEN).await;
    let client = Link::connect(
        addr,
        &Identity::generate().unwrap(),
        &server_fp,
        "test-client",
        cfg(TOKEN),
    )
    .await
    .unwrap();
    let (server_link, hello) = server.await.unwrap().unwrap();
    (client, server_link, hello)
}

#[tokio::test]
async fn connects_auths_and_exchanges_frames() {
    let (client, server_link, hello) = connected_pair().await;

    // Server learned the client's claimed name and its real fingerprint.
    assert_eq!(hello.name, "test-client");
    assert_eq!(hello.fingerprint.len(), 64);

    // Both directions carry frames.
    client
        .send_frame(&Frame::Events {
            seq: 0,
            events: vec![Event::Key {
                vk: 30,
                scan: 30,
                extended: false,
                down: true,
            }],
        })
        .await
        .unwrap();
    server_link.send_frame(&Frame::Deactivate).await.unwrap();

    match server_link.recv_frame().await {
        Some(Frame::Events { seq, events }) => {
            assert_eq!(seq, 0);
            assert_eq!(
                events,
                vec![Event::Key {
                    vk: 30,
                    scan: 30,
                    extended: false,
                    down: true
                }]
            );
        }
        other => panic!("expected events frame, got {other:?}"),
    }
    assert_eq!(client.recv_frame().await, Some(Frame::Deactivate));
}

#[tokio::test]
async fn wrong_token_is_rejected() {
    let server_id = Identity::generate().unwrap();
    let server_fp = server_id.fingerprint();
    let (addr, server) = spawn_server(server_id, TOKEN).await;

    let mut fast_cfg = cfg("ffffffffffffffffffffffffffffffff");
    fast_cfg.handshake_timeout = Duration::from_millis(1500);
    let result = Link::connect(
        addr,
        &Identity::generate().unwrap(),
        &server_fp,
        "x",
        fast_cfg,
    )
    .await;

    // Server reports auth failure; client just sees the link stall out
    // (same as Python — a rejected peer hears nothing back).
    assert!(matches!(server.await.unwrap(), Err(NetError::AuthRejected)));
    assert!(result.is_err());
}

#[tokio::test]
async fn wrong_fingerprint_pin_aborts_client() {
    let server_id = Identity::generate().unwrap();
    let (addr, server) = spawn_server(server_id, TOKEN).await;

    let wrong_fp = "00".repeat(32);
    let result = Link::connect(
        addr,
        &Identity::generate().unwrap(),
        &wrong_fp,
        "x",
        cfg(TOKEN),
    )
    .await;
    assert!(matches!(result, Err(NetError::FingerprintMismatch)));
    drop(server); // server may still be mid-handshake; that's fine
}

#[tokio::test]
async fn empty_pin_refused_before_any_io() {
    let result = Link::connect(
        SocketAddr::from(([127, 0, 0, 1], 1)),
        &Identity::generate().unwrap(),
        "",
        "x",
        cfg(TOKEN),
    )
    .await;
    assert!(matches!(result, Err(NetError::FingerprintRequired)));
}

#[tokio::test]
async fn short_token_refused() {
    let result = Link::connect(
        SocketAddr::from(([127, 0, 0, 1], 1)),
        &Identity::generate().unwrap(),
        &"ab".repeat(16),
        "x",
        cfg("too-short"),
    )
    .await;
    assert!(matches!(result, Err(NetError::WeakToken)));
}

#[tokio::test]
async fn ping_pong_produces_rtt_and_fresh_last_seen() {
    let (client, _server_link, _hello) = connected_pair().await;

    // Ping interval is 1s — after ~1.5s an RTT must exist.
    tokio::time::sleep(Duration::from_millis(1600)).await;
    let rtt = client.rtt();
    assert!(rtt.is_some(), "expected an RTT after ping interval");
    assert!(rtt.unwrap() < Duration::from_millis(500));
    assert!(client.last_seen().elapsed() < Duration::from_millis(1200));
}

#[tokio::test]
async fn peer_close_ends_recv() {
    let (client, server_link, _hello) = connected_pair().await;
    client.close().await;
    // The server side sees the inbound stream end once close_notify lands.
    let dead = tokio::time::timeout(Duration::from_secs(3), async {
        while server_link.recv_frame().await.is_some() {}
    })
    .await;
    assert!(dead.is_ok(), "server never noticed the client close");
}
