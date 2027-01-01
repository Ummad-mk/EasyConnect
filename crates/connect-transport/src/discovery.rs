//! mDNS / DNS-SD local discovery (`_easyconnect._udp.local.`) with minimal opaque metadata
//! and TTL-based candidate tracking.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use connect_core::{ConnectError, Result, Visibility};
use connect_protocol::PROTOCOL_VERSION;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::sync::mpsc;

pub const SERVICE_TYPE: &str = "_easyconnect._udp.local.";

/// Default TTL before an unrefreshed mDNS candidate expires.
pub const DEFAULT_CANDIDATE_TTL: Duration = Duration::from_secs(90);

/// Minimal information discovered over mDNS (never trusted without mTLS verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub instance_hint: String,
    pub proto: u32,
    pub visibility: String,
    pub addrs: Vec<IpAddr>,
    pub port: u16,
}

/// Event emitted by [`DiscoveryService`] when peers appear, update, or leave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryEvent {
    Resolved(DiscoveredPeer),
    Removed { instance_hint: String },
}

#[derive(Clone, Debug)]
struct CandidateEntry {
    peer: DiscoveredPeer,
    seen_at: Instant,
}

/// Tracks unverified discovery candidates with TTL expiry and deterministic address ordering.
///
/// Candidates are dialing hints only — a peer is never trusted until mTLS 1.3 verifies its
/// pinned certificate fingerprint.
pub struct CandidateTracker {
    ttl: Duration,
    entries: HashMap<String, CandidateEntry>,
}

impl Default for CandidateTracker {
    fn default() -> Self {
        Self::new(DEFAULT_CANDIDATE_TTL)
    }
}

impl CandidateTracker {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: HashMap::new(),
        }
    }

    /// Apply a discovery event and prune stale candidates.
    pub fn apply(&mut self, event: DiscoveryEvent, now: Instant) {
        self.prune(now);
        match event {
            DiscoveryEvent::Resolved(peer) => {
                self.entries.insert(
                    peer.instance_hint.clone(),
                    CandidateEntry { peer, seen_at: now },
                );
            }
            DiscoveryEvent::Removed { instance_hint } => {
                self.entries.remove(&instance_hint);
            }
        }
    }

    /// Drop entries older than `self.ttl`.
    pub fn prune(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| now.duration_since(entry.seen_at) <= self.ttl);
    }

    /// Return current candidate socket addresses matching a peer's `device_id` prefix hint
    /// (IPv4 preferred before IPv6 for reliable LAN dialing).
    pub fn candidates_for_device(&mut self, device_id: &str, now: Instant) -> Vec<SocketAddr> {
        self.prune(now);
        let hint = &device_id[..device_id.len().min(12)];
        let Some(entry) = self.entries.get(hint) else {
            return Vec::new();
        };
        let mut addrs: Vec<IpAddr> = entry.peer.addrs.clone();
        addrs.sort_by_key(|ip| if ip.is_ipv4() { 0 } else { 1 });
        addrs
            .into_iter()
            .map(|ip| SocketAddr::new(ip, entry.peer.port))
            .collect()
    }

    /// Number of non-expired candidate hints currently tracked.
    pub fn len(&mut self, now: Instant) -> usize {
        self.prune(now);
        self.entries.len()
    }

    pub fn is_empty(&mut self, now: Instant) -> bool {
        self.len(now) == 0
    }
}

pub struct DiscoveryService {
    daemon: ServiceDaemon,
    registered: Option<String>,
}

impl DiscoveryService {
    pub fn start() -> Result<(Self, mpsc::Receiver<DiscoveryEvent>)> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| ConnectError::Transport(format!("start mDNS daemon: {e}")))?;
        let rx = daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| ConnectError::Transport(format!("browse mDNS: {e}")))?;
        let (tx, mpsc_rx) = mpsc::channel(128);
        std::thread::Builder::new()
            .name("easyconnect-mdns".into())
            .spawn(move || {
                while let Ok(event) = rx.recv() {
                    let mapped = match event {
                        ServiceEvent::ServiceResolved(info) => {
                            parse_info(&info).map(DiscoveryEvent::Resolved)
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            let hint = fullname.split('.').next().unwrap_or_default().to_string();
                            if hint.is_empty() {
                                None
                            } else {
                                Some(DiscoveryEvent::Removed {
                                    instance_hint: hint,
                                })
                            }
                        }
                        _ => None,
                    };
                    if let Some(ev) = mapped
                        && tx.try_send(ev).is_err()
                        && tx.is_closed()
                    {
                        break;
                    }
                }
            })
            .map_err(|e| ConnectError::Transport(format!("spawn mDNS thread: {e}")))?;
        Ok((
            Self {
                daemon,
                registered: None,
            },
            mpsc_rx,
        ))
    }

    /// Advertise minimal opaque metadata. Personal device names are omitted in `Trusted` mode.
    pub fn advertise(&mut self, hint: &str, port: u16, visibility: Visibility) -> Result<()> {
        if visibility == Visibility::Off {
            self.stop_advertising();
            return Ok(());
        }
        let vis_str = match visibility {
            Visibility::Off => return Ok(()),
            Visibility::Trusted => "trusted",
            Visibility::Pairing => "pairing",
        };
        let mut props = HashMap::new();
        props.insert("proto".to_string(), PROTOCOL_VERSION.to_string());
        props.insert("vis".to_string(), vis_str.to_string());
        let host = format!("{hint}.local.");
        let info = ServiceInfo::new(SERVICE_TYPE, hint, &host, "", port, props)
            .map_err(|e| ConnectError::Transport(format!("build mDNS info: {e}")))?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        self.daemon
            .register(info)
            .map_err(|e| ConnectError::Transport(format!("register mDNS: {e}")))?;
        self.registered = Some(fullname);
        Ok(())
    }

    pub fn stop_advertising(&mut self) {
        if let Some(full) = self.registered.take() {
            let _ = self.daemon.unregister(&full);
        }
    }

    pub fn shutdown(mut self) {
        self.stop_advertising();
        let _ = self.daemon.shutdown();
    }
}

fn parse_info(info: &ServiceInfo) -> Option<DiscoveredPeer> {
    let proto: u32 = info.get_property_val_str("proto")?.parse().ok()?;
    if proto != PROTOCOL_VERSION {
        return None;
    }
    let visibility = info
        .get_property_val_str("vis")
        .unwrap_or("trusted")
        .to_string();
    let instance_hint = info
        .get_fullname()
        .split('.')
        .next()
        .unwrap_or_default()
        .to_string();
    let addrs: Vec<IpAddr> = info.get_addresses().iter().copied().collect();
    if addrs.is_empty() {
        return None;
    }
    Some(DiscoveredPeer {
        instance_hint,
        proto,
        visibility,
        addrs,
        port: info.get_port(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn candidate_tracker_prefers_ipv4_and_expires_stale_entries() {
        let mut tracker = CandidateTracker::new(Duration::from_secs(10));
        let t0 = Instant::now();
        tracker.apply(
            DiscoveryEvent::Resolved(DiscoveredPeer {
                instance_hint: "abcdef012345".into(),
                proto: PROTOCOL_VERSION,
                visibility: "trusted".into(),
                addrs: vec![
                    IpAddr::V6(Ipv6Addr::LOCALHOST),
                    IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50)),
                ],
                port: 44551,
            }),
            t0,
        );

        let cands = tracker.candidates_for_device("abcdef01234567890123", t0);
        assert_eq!(cands.len(), 2);
        assert!(cands[0].is_ipv4());
        assert_eq!(cands[0].port(), 44551);

        // Stale entry expires cleanly.
        assert!(
            tracker
                .candidates_for_device("abcdef01234567890123", t0 + Duration::from_secs(11))
                .is_empty()
        );
    }

    #[test]
    fn candidate_tracker_removes_departed_peer() {
        let mut tracker = CandidateTracker::new(Duration::from_secs(60));
        let t0 = Instant::now();
        tracker.apply(
            DiscoveryEvent::Resolved(DiscoveredPeer {
                instance_hint: "112233445566".into(),
                proto: PROTOCOL_VERSION,
                visibility: "trusted".into(),
                addrs: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
                port: 9000,
            }),
            t0,
        );
        assert_eq!(tracker.len(t0), 1);
        tracker.apply(
            DiscoveryEvent::Removed {
                instance_hint: "112233445566".into(),
            },
            t0,
        );
        assert!(tracker.is_empty(t0));
    }
}
