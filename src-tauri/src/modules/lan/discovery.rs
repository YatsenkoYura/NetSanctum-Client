//! Finding other devices that have the exchange window open.
//!
//! Each device broadcasts a small announcement. Whoever hears one answers the
//! sender directly, so a device that can send broadcasts but not receive them
//! (Android without a multicast lock) still learns who is around.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

use crate::error::{AppError, AppResult};

pub const DISCOVERY_PORT: u16 = 47_873;
const APP: &str = "netsanctum-lan";
const ANNOUNCE_EVERY: Duration = Duration::from_secs(2);
const PEER_LIFETIME: Duration = Duration::from_secs(8);
const MAX_PEERS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Announcement {
    app: String,
    v: u8,
    id: String,
    name: String,
    port: u16,
    #[serde(default)]
    reply: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
}

#[derive(Default)]
pub struct Peers(Mutex<HashMap<String, (Peer, Instant)>>);

impl Peers {
    pub fn list(&self) -> Vec<Peer> {
        let mut peers = self.0.lock().expect("peer list lock");
        peers.retain(|_, (_, seen)| seen.elapsed() < PEER_LIFETIME);
        let mut list: Vec<Peer> = peers.values().map(|(peer, _)| peer.clone()).collect();
        list.sort_by(|left, right| (&left.name, &left.id).cmp(&(&right.name, &right.id)));
        list
    }

    fn remember(&self, peer: Peer) {
        let mut peers = self.0.lock().expect("peer list lock");
        if peers.len() < MAX_PEERS || peers.contains_key(&peer.id) {
            peers.insert(peer.id.clone(), (peer, Instant::now()));
        }
    }
}

/// Only addresses that cannot be on the far side of a router.
pub fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(mapped) => is_local(IpAddr::V4(mapped)),
            None => ip.is_loopback() || ip.is_unicast_link_local() || ip.is_unique_local(),
        },
    }
}

/// A name from the network is shown on screen: keep it short and printable.
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(40)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Устройство".into()
    } else {
        cleaned.into()
    }
}

/// Learn a peer from one datagram; returns the answer to send back, if any.
fn receive(
    datagram: &[u8],
    from: SocketAddr,
    own: &(String, String, u16),
    peers: &Peers,
) -> Option<Vec<u8>> {
    let heard: Announcement = serde_json::from_slice(datagram).ok()?;
    let (id, name, port) = own;
    if heard.app != APP
        || heard.v != 1
        || heard.id == *id
        || heard.id.len() > 64
        || heard.port == 0
        || !is_local(from.ip())
    {
        return None;
    }
    peers.remember(Peer {
        id: heard.id,
        name: clean_name(&heard.name),
        address: from.ip().to_string(),
        port: heard.port,
    });
    (!heard.reply).then(|| announcement(id, name, *port, true))
}

fn announcement(id: &str, name: &str, port: u16, reply: bool) -> Vec<u8> {
    serde_json::to_vec(&Announcement {
        app: APP.into(),
        v: 1,
        id: id.into(),
        name: name.into(),
        port,
        reply,
    })
    .unwrap_or_default()
}

fn bind() -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(all(unix, not(target_os = "solaris")))]
    socket.set_reuse_port(true)?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).into())?;
    UdpSocket::from_std(socket.into())
}

/// Announce and listen until the task is aborted.
pub fn start(
    id: String,
    name: String,
    port: u16,
    peers: Arc<Peers>,
) -> AppResult<tokio::task::JoinHandle<()>> {
    let socket = bind()
        .map_err(|error| AppError::Internal(format!("Поиск устройств недоступен: {error}")))?;
    Ok(tokio::spawn(async move {
        let own = (id, name, port);
        let hello = announcement(&own.0, &own.1, own.2, false);
        let everyone = SocketAddr::from((Ipv4Addr::BROADCAST, DISCOVERY_PORT));
        let mut ticker = tokio::time::interval(ANNOUNCE_EVERY);
        let mut buffer = [0_u8; 1024];
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    // No network yet is not an error: try again next tick.
                    let _ = socket.send_to(&hello, everyone).await;
                }
                received = socket.recv_from(&mut buffer) => {
                    let Ok((length, from)) = received else { continue };
                    if let Some(answer) = receive(&buffer[..length], from, &own, &peers) {
                        let _ = socket.send_to(&answer, from).await;
                    }
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> (String, String, u16) {
        ("me".into(), "Мой".into(), 4000)
    }

    #[test]
    fn a_broadcast_is_answered_and_an_answer_is_not() {
        let peers = Peers::default();
        let from: SocketAddr = "192.168.1.20:47873".parse().unwrap();
        let hello = announcement("other", "Ноут\u{202e}\n", 5000, false);
        let answer = receive(&hello, from, &own(), &peers).expect("answer");
        let listed = peers.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (
                listed[0].name.as_str(),
                listed[0].address.as_str(),
                listed[0].port
            ),
            ("Ноут", "192.168.1.20", 5000)
        );

        let theirs = Peers::default();
        let own_view = ("other".into(), "Ноут".into(), 5000);
        assert!(receive(&answer, from, &own_view, &theirs).is_none());
        assert_eq!(theirs.list().len(), 1);
    }

    /// Real sockets on the real network, so only on request:
    /// `cargo test -- --ignored broadcast`
    #[tokio::test]
    #[ignore = "sends broadcast datagrams on the local network"]
    async fn two_devices_find_each_other_by_broadcast() {
        let (a, b) = (Arc::new(Peers::default()), Arc::new(Peers::default()));
        let first = start("a".into(), "Первый".into(), 1111, a.clone()).unwrap();
        let second = start("b".into(), "Второй".into(), 2222, b.clone()).unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        first.abort();
        second.abort();
        assert_eq!(a.list().first().map(|peer| peer.port), Some(2222));
        assert_eq!(b.list().first().map(|peer| peer.port), Some(1111));
    }

    #[test]
    fn own_foreign_and_outside_announcements_are_ignored() {
        let peers = Peers::default();
        let local: SocketAddr = "10.0.0.2:47873".parse().unwrap();
        let outside: SocketAddr = "8.8.8.8:47873".parse().unwrap();
        assert!(receive(&announcement("me", "x", 1, false), local, &own(), &peers).is_none());
        assert!(receive(&announcement("a", "x", 1, false), outside, &own(), &peers).is_none());
        assert!(receive(&announcement("a", "x", 0, false), local, &own(), &peers).is_none());
        assert!(receive(b"{\"app\":\"other\"}", local, &own(), &peers).is_none());
        assert!(peers.list().is_empty());
    }
}
