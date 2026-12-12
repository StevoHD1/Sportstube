//! Finding nodes on the network with Bonjour (mDNS): nodes advertise
//! `_sportstube._tcp`, the operator app browses for it.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;

use crate::protocol::{PROTOCOL_VERSION, SERVICE_TYPE};

/// Advertises a node. Stops when dropped.
pub struct Advertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Advertiser {
    pub fn start(name: &str, port: u16) -> Result<Advertiser, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let host = format!("{}.local.", host_label(name));
        let version = env!("CARGO_PKG_VERSION");
        let protocol = PROTOCOL_VERSION.to_string();
        let props = [("version", version), ("protocol", protocol.as_str())];
        let info = ServiceInfo::new(SERVICE_TYPE, name, &host, "", port, &props[..])
            .map_err(|e| e.to_string())?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info).map_err(|e| e.to_string())?;
        Ok(Advertiser { daemon, fullname })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// A DNS label from a node name (letters, digits and hyphens).
fn host_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() {
        "sportstube-node".into()
    } else {
        format!("stv-{label}")
    }
}

/// A node seen on the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Discovered {
    pub name: String,
    /// "host:port".
    pub address: String,
    pub version: Option<String>,
}

/// Watches the network for nodes. Stops when dropped.
pub struct Browser {
    found: Arc<Mutex<BTreeMap<String, Discovered>>>,
    daemon: Option<ServiceDaemon>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Browser {
    /// Starts browsing. If the network can't be browsed, the browser
    /// simply finds nothing (nodes can still be added by address).
    pub fn start() -> Browser {
        let found = Arc::new(Mutex::new(BTreeMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let mut browser = Browser {
            found: Arc::clone(&found),
            daemon: None,
            stop: Arc::clone(&stop),
            thread: None,
        };
        let Ok(daemon) = ServiceDaemon::new() else {
            return browser;
        };
        let Ok(events) = daemon.browse(SERVICE_TYPE) else {
            return browser;
        };
        browser.daemon = Some(daemon);
        browser.thread = std::thread::Builder::new()
            .name("stv-discovery".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let Ok(event) = events.recv_timeout(Duration::from_millis(250)) else {
                        continue;
                    };
                    let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let name = mdns_sd::instance_name_unescaped(&info.fullname);
                            let name = name
                                .strip_suffix(&format!(".{SERVICE_TYPE}"))
                                .unwrap_or(&name)
                                .to_string();
                            let mut ips: Vec<IpAddr> = info
                                .get_addresses()
                                .iter()
                                .map(|a| a.to_ip_addr())
                                .collect();
                            // IPv4 first: simplest to connect to.
                            ips.sort_by_key(|ip| (!ip.is_ipv4(), *ip));
                            let Some(ip) =
                                ips.into_iter().find(|ip| !ip.is_loopback() || cfg!(test))
                            else {
                                continue;
                            };
                            let address = match ip {
                                IpAddr::V4(v4) => format!("{v4}:{}", info.get_port()),
                                IpAddr::V6(v6) => format!("[{v6}]:{}", info.get_port()),
                            };
                            let version = info.get_property_val_str("version").map(str::to_string);
                            found.insert(
                                name.clone(),
                                Discovered {
                                    name,
                                    address,
                                    version,
                                },
                            );
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            let name = mdns_sd::instance_name_unescaped(&fullname);
                            let name = name
                                .strip_suffix(&format!(".{SERVICE_TYPE}"))
                                .unwrap_or(&name)
                                .to_string();
                            found.remove(&name);
                        }
                        _ => {}
                    }
                }
            })
            .ok();
        browser
    }

    /// Nodes seen so far, by name.
    pub fn found(&self) -> Vec<Discovered> {
        self.found
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(d) = self.daemon.take() {
            let _ = d.shutdown();
        }
    }
}
