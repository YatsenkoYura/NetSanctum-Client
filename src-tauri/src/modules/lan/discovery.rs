//! Finding other devices that have the exchange window open.
//!
//! Each device broadcasts a small announcement. Whoever hears one answers the
//! sender directly, so one side hearing the other is enough for both. Android
//! drops incoming broadcasts unless the app holds a multicast lock, so two
//! phones hear nothing without it: see `set_multicast_lock` in `mobile_node.rs`.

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
        crate::i18n::tr("Устройство", "Device").into()
    } else {
        cleaned.into()
    }
}

#[cfg(test)]
fn receive(
    datagram: &[u8],
    from: SocketAddr,
    own: &(String, String, u16),
    peers: &Peers,
) -> Option<Vec<u8>> {
    receive_for(APP, datagram, from, own, peers)
}

/// Learn a peer from one datagram of the service `app`; returns the answer to
/// send back, if any.
fn receive_for(
    app: &str,
    datagram: &[u8],
    from: SocketAddr,
    own: &(String, String, u16),
    peers: &Peers,
) -> Option<Vec<u8>> {
    let heard: Announcement = serde_json::from_slice(datagram).ok()?;
    let (id, name, port) = own;
    if heard.app != app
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
    (!heard.reply).then(|| announcement_for(app, id, name, *port, true))
}

#[cfg(test)]
fn announcement(id: &str, name: &str, port: u16, reply: bool) -> Vec<u8> {
    announcement_for(APP, id, name, port, reply)
}

fn announcement_for(app: &str, id: &str, name: &str, port: u16, reply: bool) -> Vec<u8> {
    serde_json::to_vec(&Announcement {
        app: app.into(),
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

/// The address every device of one network listens to, if there is one.
fn broadcast_of(ip: Ipv4Addr, netmask: Ipv4Addr) -> Option<Ipv4Addr> {
    // A /31 or /32 (a tunnel, usually) has no broadcast address.
    let usable = u32::from(netmask).count_ones() <= 30;
    (usable && !ip.is_loopback() && is_local(IpAddr::V4(ip)))
        .then(|| Ipv4Addr::from(u32::from(ip) | !u32::from(netmask)))
}

/// Where to announce. 255.255.255.255 leaves by one interface only, the one
/// with the default route: on a phone that shares its connection that is the
/// mobile network and not its own Wi-Fi. So every local network is addressed
/// as well. Read each time, because networks come and go.
fn announce_to() -> Vec<SocketAddr> {
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(address) = interface.addr
            && let Some(broadcast) = broadcast_of(address.ip, address.netmask)
            && !targets.contains(&broadcast)
        {
            targets.push(broadcast);
        }
    }
    targets
        .into_iter()
        .map(|ip| SocketAddr::from((ip, DISCOVERY_PORT)))
        .collect()
}

/// Announce and listen until the task is aborted.
pub fn start(
    id: String,
    name: String,
    port: u16,
    peers: Arc<Peers>,
) -> AppResult<tokio::task::JoinHandle<()>> {
    start_for(APP.into(), id, name, port, peers)
}

/// The same for another service on the same port: `app` keeps them apart, so
/// each hears only its own kind. An installed module with `lan` is one.
pub fn start_for(
    app: String,
    id: String,
    name: String,
    port: u16,
    peers: Arc<Peers>,
) -> AppResult<tokio::task::JoinHandle<()>> {
    let socket = bind()
        .map_err(|error| AppError::Internal(format!("Поиск устройств недоступен: {error}")))?;
    Ok(tokio::spawn(async move {
        let own = (id, name, port);
        let hello = announcement_for(&app, &own.0, &own.1, own.2, false);
        let mut ticker = tokio::time::interval(ANNOUNCE_EVERY);
        let mut buffer = [0_u8; 1024];
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    for target in announce_to() {
                        // No network yet is not an error: try again next tick.
                        let _ = socket.send_to(&hello, target).await;
                    }
                }
                received = socket.recv_from(&mut buffer) => {
                    let Ok((length, from)) = received else { continue };
                    if let Some(answer) = receive_for(&app, &buffer[..length], from, &own, &peers) {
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

    #[test]
    fn each_local_network_has_its_own_broadcast_address() {
        let of = |ip: [u8; 4], mask: [u8; 4]| broadcast_of(ip.into(), mask.into());
        assert_eq!(
            of([192, 168, 43, 1], [255, 255, 255, 0]),
            Some([192, 168, 43, 255].into())
        );
        assert_eq!(
            of([10, 1, 2, 3], [255, 255, 240, 0]),
            Some([10, 1, 15, 255].into())
        );
        // Loopback, a public address and a point-to-point tunnel.
        assert_eq!(of([127, 0, 0, 1], [255, 0, 0, 0]), None);
        assert_eq!(of([8, 8, 8, 8], [255, 255, 255, 0]), None);
        assert_eq!(of([10, 8, 0, 2], [255, 255, 255, 255]), None);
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
