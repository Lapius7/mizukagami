//! 待ち受けるネットワークを選び、受信と LAN への知らせを始める。

use crate::util::log;
use receiver_core::airplay::Profile;
use receiver_core::mdns::Mdns;
use receiver_core::pairing::Identity;
use receiver_core::server::{Host, Server};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, RwLock};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    pub id: String,
    pub name: String,
    pub wired: bool,
    pub ip: Ipv4Addr,
    pub metric: u32,
    pub gateway: bool,
    /// 仮想のもの。iPhone からは届かない。
    pub fake: bool,
}

/// 動いているアダプターを、使うのに向いた順に並べる。
pub fn adapters() -> Vec<Adapter> {
    let mut v = vec![];
    unsafe {
        let mut n = 32 * 1024u32;
        let mut b: Vec<u64> = vec![];
        for _ in 0..4 {
            b.resize(n as usize / 8 + 1, 0);
            let r = GetAdaptersAddresses(AF_INET.0 as u32, GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST, None, Some(b.as_mut_ptr() as *mut _), &mut n);
            match r {
                0 => break,
                111 => continue,
                _ => return v,
            }
        }
        let mut p = b.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while let Some(a) = p.as_ref() {
            p = a.Next;
            if a.OperStatus.0 != 1 || !matches!(a.IfType, 6 | 71) {
                continue;
            }
            let mut u = a.FirstUnicastAddress;
            while let Some(x) = u.as_ref() {
                u = x.Next;
                let s = x.Address.lpSockaddr as *const SOCKADDR_IN;
                let Some(s) = s.as_ref().filter(|s| s.sin_family == AF_INET) else { continue };
                let ip = Ipv4Addr::from(s.sin_addr.S_un.S_addr.to_ne_bytes());
                if ip.is_loopback() || ip.is_unspecified() {
                    continue;
                }
                let desc = a.Description.to_string().unwrap_or_default();
                let low = desc.to_lowercase();
                let fake = ["hyper-v", "virtual", "vmware", "tailscale", "wireguard", "tap-", "vpn", "npcap", "loopback", "bluetooth"].iter().any(|k| low.contains(k));
                v.push(Adapter {
                    id: a.AdapterName.to_string().unwrap_or_default(),
                    name: a.FriendlyName.to_string().unwrap_or_default(),
                    wired: a.IfType == 6,
                    ip,
                    metric: a.Ipv4Metric,
                    gateway: !a.FirstGatewayAddress.is_null(),
                    fake,
                });
                break;
            }
        }
    }
    v.sort_by_key(|a| (a.fake, !a.gateway, a.ip.is_link_local(), a.metric));
    v
}

pub fn choose(all: &[Adapter], id: &str) -> Option<Adapter> {
    let chosen = all.iter().find(|a| !id.is_empty() && a.id == id);
    chosen.or_else(|| all.iter().find(|a| !a.fake && !a.ip.is_link_local())).cloned()
}

pub struct Net {
    pub server: Server,
    pub mdns: Option<Mdns>,
    pub adapter: Option<Adapter>,
}

pub enum Fail {
    NoNetwork,
    Port,
}

impl Net {
    pub fn start(id: &str, port: u16, profile: &Arc<RwLock<Profile>>, key: &Identity, host: Arc<dyn Host>) -> Result<Net, Fail> {
        let all = adapters();
        for a in &all {
            log(format!("adapter wired={} gateway={} virtual={} metric={}", a.wired, a.gateway, a.fake, a.metric));
        }
        let a = choose(&all, id).ok_or(Fail::NoNetwork)?;
        log(format!("using adapter wired={} gateway={} virtual={}", a.wired, a.gateway, a.fake));
        let h2 = host.clone();
        let server = Server::start(&[IpAddr::V4(a.ip)], if port == 0 { 7000 } else { port }, profile.clone(), key.clone(), host).map_err(|e| {
            log(format!("listen failed: {:?}", e.kind()));
            Fail::Port
        })?;
        let mdns = Mdns::start(&[a.ip], server.port(), profile.clone(), Arc::new(move |l: &str| h2.log(l)));
        if let Err(e) = &mdns {
            log(format!("mdns failed: {:?}", e.kind()));
        }
        log(format!("listening on port {}", server.port()));
        Ok(Net { server, mdns: mdns.ok(), adapter: Some(a) })
    }

    /// 自分の PC の中だけで待つ。試験用。
    pub fn local(port: u16, mdns: bool, profile: &Arc<RwLock<Profile>>, key: &Identity, host: Arc<dyn Host>) -> Result<Net, Fail> {
        let h2 = host.clone();
        let server = Server::start(&[IpAddr::V4(Ipv4Addr::LOCALHOST)], port, profile.clone(), key.clone(), host).map_err(|_| Fail::Port)?;
        let mdns = mdns.then(|| Mdns::start(&[Ipv4Addr::LOCALHOST], port, profile.clone(), Arc::new(move |l: &str| h2.log(l))).ok()).flatten();
        Ok(Net { server, mdns, adapter: None })
    }
}

/// 待ち受けも送信もせずに、LAN へ知らせる内容だけを組み立てて記録する。
pub fn describe(id: &str, p: &Profile) {
    for a in adapters() {
        log(format!("adapter wired={} gateway={} virtual={} metric={}", a.wired, a.gateway, a.fake, a.metric));
    }
    match choose(&adapters(), id) {
        Some(a) => log(format!("would use wired={} gateway={} virtual={}", a.wired, a.gateway, a.fake)),
        None => log("no usable adapter"),
    }
    for (k, v) in p.txt_airplay() {
        log(format!("_airplay._tcp {k}={}", if matches!(k, "deviceid" | "pk" | "pi" | "psi" | "gid") { "…" } else { &v }));
    }
    for (k, v) in p.txt_raop() {
        log(format!("_raop._tcp {k}={}", if k == "pk" { "…" } else { &v }));
    }
}
