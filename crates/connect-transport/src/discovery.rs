//! mDNS / DNS-SD local discovery (`_easyconnect._udp.local.`) with minimal opaque metadata.

use std::collections::HashMap;
use std::net::IpAddr;

use connect_core::{ConnectError, Result, Visibility};
use connect_protocol::PROTOCOL_VERSION;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::sync::mpsc;

pub const SERVICE_TYPE: &str = "_easyconnect._udp.local.";

/// Minimal information discovered over mDNS (never trusted without mTLS verification).
#[derive(Clone, Debug)]
pub struct DiscoveredPeer {
    pub instance_hint: String,
    pub proto: u32,
    pub visibility: String,
    pub addrs: Vec<IpAddr>,
    pub port: u16,
}

pub struct DiscoveryService {
    daemon: ServiceDaemon,
    registered: Option<String>,
}

impl DiscoveryService {
    pub fn start() -> Result<(Self, mpsc::Receiver<DiscoveredPeer>)> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| ConnectError::Transport(format!("start mDNS daemon: {e}")))?;
        let rx = daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| ConnectError::Transport(format!("browse mDNS: {e}")))?;
        let (tx, mpsc_rx) = mpsc::channel(64);
        std::thread::Builder::new()
            .name("easyconnect-mdns".into())
            .spawn(move || {
                while let Ok(event) = rx.recv() {
                    if let ServiceEvent::ServiceResolved(info) = event {
                        if let Some(peer) = parse_info(&info) {
                            if tx.try_send(peer).is_err() && tx.is_closed() {
                                break;
                            }
                        }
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
