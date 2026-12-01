use chacha20poly1305::{
    aead::{Aead, KeyInit},
    XChaCha20Poly1305,
};
use rdev::EventType;
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
};

pub type Session = [u8; 16];
pub type Position = (u32, u32);

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Transition {
    pub id: u64,
    pub event: EventType,
    pub position: Option<Position>,
}

pub const DISCOVERY: &str = "_precy-kvm._udp.local.";

#[derive(Debug, Serialize, Deserialize)]
pub enum Packet {
    Hello,
    Ready {
        host: Session,
        challenge: Session,
        width: u32,
        height: u32,
        ack: u64,
        can_inject: bool,
    },
    Input {
        challenge: Session,
        position: Option<Position>,
        events: Vec<Transition>,
    },
}

pub struct Wire {
    pub socket: UdpSocket,
    pub session: Session,
    cipher: XChaCha20Poly1305,
    seq: u64,
}

impl Wire {
    pub fn new(port: u16, secret: &str) -> Result<Self, String> {
        Self::bind(("0.0.0.0", port), secret)
    }

    pub fn bind(address: impl std::net::ToSocketAddrs, secret: &str) -> Result<Self, String> {
        let key = hex::decode(secret.trim()).map_err(|_| "Invalid pairing key")?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key)
            .map_err(|_| "The pairing key must contain 64 hexadecimal characters")?;
        let socket = UdpSocket::bind(address).map_err(|err| err.to_string())?;
        socket
            .set_nonblocking(true)
            .map_err(|err| err.to_string())?;
        Ok(Self {
            socket,
            cipher,
            session: rand::random(),
            seq: 0,
        })
    }

    pub fn send(&mut self, to: SocketAddr, packet: &Packet) {
        self.seq += 1;
        let mut nonce = [0; 24];
        nonce[..16].copy_from_slice(&self.session);
        nonce[16..].copy_from_slice(&self.seq.to_be_bytes());
        if let Ok(body) = postcard::to_allocvec(packet) {
            if let Ok(encrypted) = self.cipher.encrypt((&nonce).into(), body.as_ref()) {
                let mut datagram = Vec::with_capacity(24 + encrypted.len());
                datagram.extend_from_slice(&nonce);
                datagram.extend_from_slice(&encrypted);
                let _ = self.socket.send_to(&datagram, to);
            }
        }
    }

    pub fn receive(&self) -> io::Result<Option<(SocketAddr, Session, u64, Packet)>> {
        let mut bytes = [0; 1500];
        let (len, addr) = self.socket.recv_from(&mut bytes)?;
        if len < 40 {
            return Ok(None);
        }
        let nonce: [u8; 24] = bytes[..24].try_into().unwrap();
        let Ok(body) = self.cipher.decrypt((&nonce).into(), &bytes[24..len]) else {
            return Ok(None);
        };
        let Ok(packet) = postcard::from_bytes(&body) else {
            return Ok(None);
        };
        Ok(Some((
            addr,
            nonce[..16].try_into().unwrap(),
            u64::from_be_bytes(nonce[16..].try_into().unwrap()),
            packet,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagrams_require_the_pairing_key() {
        let key = hex::encode([17; 32]);
        let mut sender = Wire::new(0, &key).unwrap();
        let receiver = Wire::new(0, &key).unwrap();
        let outsider = Wire::new(0, &hex::encode([18; 32])).unwrap();
        let receive = |wire: &Wire| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while std::time::Instant::now() < deadline {
                match wire.receive() {
                    Ok(packet) => return packet,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::yield_now()
                    }
                    Err(error) => panic!("{error}"),
                }
            }
            panic!("UDP datagram did not arrive");
        };
        for peer in [&receiver, &outsider] {
            let addr = SocketAddr::from(([127, 0, 0, 1], peer.socket.local_addr().unwrap().port()));
            sender.send(addr, &Packet::Hello);
        }
        assert!(
            matches!(receive(&receiver), Some((_, session, 1, Packet::Hello)) if session == sender.session)
        );
        assert!(receive(&outsider).is_none());
    }
}
