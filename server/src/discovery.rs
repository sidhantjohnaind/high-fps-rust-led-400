use std::collections::{HashMap, HashSet};
use std::net::UdpSocket;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket as AsyncUdpSocket;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::automation::{save_atomic, EngineConfig, OutputConfig};
use crate::color::ColorOrder;

pub const PICO_MAC_PREFIX: &str = "02:00:00:28:11:";
pub const DISCOVERY_BEACON_PORT: u16 = 4049;

fn status_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn matches_pico_node_name(name: &str, node_id: u8) -> bool {
    let target = node_id.to_string();
    for prefix in ["Pico-", "Pico "] {
        if let Some(rest) = name.strip_prefix(prefix) {
            if let Some(after) = rest.strip_prefix(&target) {
                if after.is_empty() || !after.as_bytes()[0].is_ascii_digit() {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PicoNodeStatus {
    pub idx: usize,
    pub name: String,
    pub addr: String,
    pub ip: String,
    pub online: bool,
    pub rtt_ms: Option<f32>,
    pub mac: Option<String>,
    pub is_hfrl_pico: bool,
    pub ip_conflict: bool,
    pub node_id: Option<u8>,
    /// "online" | "conflict" | "offline"
    pub status: String,
    pub last_seen_epoch_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiscoveredPico {
    pub ip: String,
    pub mac: String,
    pub node_id: u8,
    pub configured: bool,
    pub online: bool,
    /// "arp" | "beacon"
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub pins: usize,
    #[serde(default)]
    pub leds_per_pin: usize,
    #[serde(default)]
    pub core1_frames: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PicoStatusSnapshot {
    pub checked_epoch_ms: u64,
    pub last_scan_epoch_ms: u64,
    pub online_count: usize,
    pub conflict_count: usize,
    pub total_configured: usize,
    pub auto_discover: bool,
    pub scanning: bool,
    pub subnets: Vec<String>,
    pub nodes: Vec<PicoNodeStatus>,
    pub discovered: Vec<DiscoveredPico>,
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn extract_ip(addr: &str) -> String {
    let s = addr.trim();
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((ip, _)) = rest.split_once(']') {
            return ip.to_string();
        }
    }
    if s.matches(':').count() == 1 {
        if let Some((ip, _)) = s.split_once(':') {
            return ip.to_string();
        }
    }
    s.to_string()
}

pub fn parse_node_id_from_mac(mac: &str) -> Option<u8> {
    let low = mac.to_ascii_lowercase();
    let tail = low.strip_prefix(PICO_MAC_PREFIX)?;
    u8::from_str_radix(tail, 16).ok()
}

pub fn parse_proc_arp(text: &str) -> HashMap<String, (String, bool)> {
    let mut out = HashMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let ip = cols[0].to_string();
        let flags = u32::from_str_radix(cols[2].trim_start_matches("0x"), 16).unwrap_or(0);
        let mac = cols[3].to_ascii_lowercase();
        if mac == "00:00:00:00:00:00" {
            continue;
        }
        out.insert(ip, (mac, (flags & 0x2) != 0));
    }
    out
}

pub fn parse_ping_rtt_ms(out: &str) -> Option<f32> {
    let lower = out.to_ascii_lowercase();
    if lower.contains("time<1ms") || lower.contains("time<1 ms") {
        return Some(0.5);
    }
    for marker in ["time=", "time<"] {
        if let Some(pos) = lower.find(marker) {
            let rest = &lower[pos + marker.len()..];
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(v) = num.parse::<f32>() {
                return Some(v);
            }
        }
    }
    None
}

/// Parses a UDP discovery beacon payload:
/// `"HFRL400:<node_id>:<ip>:<mac>[:<pins>:<leds_per_pin>]"`
pub fn parse_beacon_payload(payload: &str, src_ip: &str) -> Option<DiscoveredPico> {
    let trimmed = payload.trim();
    let rest = trimmed.strip_prefix("HFRL400:")?;
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.is_empty() {
        return None;
    }
    let node_id = parts[0].parse::<u8>().ok()?;
    let ip = src_ip
        .parse::<std::net::Ipv4Addr>()
        .ok()
        .map(|a| a.to_string())
        .or_else(|| {
            parts
                .get(1)
                .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
                .map(|a| a.to_string())
        })?;
    let (mac, pins, leds_per_pin) = if parts.len() >= 10 {
        // node_id(0), ip(1), mac(2..8), pins(8), leds_per_pin(9)
        let m = parts[2..8].join(":").to_ascii_lowercase();
        let p = parts[8].split_whitespace().next().unwrap_or("").parse::<usize>().unwrap_or(0).min(22);
        let l = parts[9].split_whitespace().next().unwrap_or("").parse::<usize>().unwrap_or(0).min(400);
        (m, p, l)
    } else if parts.len() >= 8 {
        let m = parts[2..8].join(":").to_ascii_lowercase();
        (m, 0, 0)
    } else {
        (format!("{}{:02x}", PICO_MAC_PREFIX, node_id), 0, 0)
    };
    if !mac.starts_with(PICO_MAC_PREFIX) {
        return None;
    }
    let core1_frames = trimmed
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("c1="))
        .and_then(|v| v.parse::<u32>().ok());
    Some(DiscoveredPico {
        ip,
        mac,
        node_id,
        configured: false,
        online: true,
        source: "beacon".to_string(),
        pins,
        leds_per_pin,
        core1_frames,
    })
}

fn is_lan_prefix(p: &str) -> bool {
    let parts: Vec<u8> = p.split('.').filter_map(|x| x.parse().ok()).collect();
    if parts.len() != 3 {
        return false;
    }
    parts[0] == 10 || (parts[0] == 192 && parts[1] == 168) || (parts[0] == 172 && (16..=31).contains(&parts[1]))
}

/// Dynamically detects the server's active LAN `/24` prefix(es) without hardcoding an IP range.
pub fn detect_local_prefixes() -> Vec<String> {
    let mut prefixes = Vec::new();
    let mut seen = HashSet::new();

    // Primary cross-platform trick: route lookup via unconnected-send UDP socket (no packet sent)
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("192.0.2.1:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                let parts: Vec<&str> = ip.split('.').collect();
                if parts.len() == 4 && !ip.starts_with("127.") {
                    let p = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
                    if is_lan_prefix(&p) && seen.insert(p.clone()) {
                        prefixes.push(p);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    if let Ok(out) = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some(inet_pos) = line.find("inet ") {
                let ip_cidr = line[inet_pos + 5..].split_whitespace().next().unwrap_or("");
                let ip = ip_cidr.split('/').next().unwrap_or("");
                let parts: Vec<&str> = ip.split('.').collect();
                if parts.len() == 4 && !ip.starts_with("127.") {
                    let p = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
                    if is_lan_prefix(&p) && seen.insert(p.clone()) {
                        prefixes.push(p);
                    }
                }
            }
        }
    }

    if prefixes.is_empty() {
        prefixes.push("192.168.1".to_string());
    }
    prefixes
}

/// Applies dynamic discovery results to `EngineConfig`:
/// - Auto-adds newly discovered online HFRL400 Picos (`02:00:00:28:11:xx`).
/// - If an existing `Pico-<node_id>` entry is offline/conflict and that `node_id` is online at a new IP, updates its IP.
pub fn reconcile_discovered_outputs(cfg: &mut EngineConfig, discovered: &[DiscoveredPico], nodes: &[PicoNodeStatus]) -> bool {
    let mut changed = false;
    for d in discovered.iter().filter(|d| d.online) {
        let new_addr = format!("{}:4048", d.ip);
        let reported_total = if d.pins > 0 && d.leds_per_pin > 0 {
            d.pins.min(22).saturating_mul(d.leds_per_pin.min(400)).min(8800)
        } else {
            0
        };
        if let Some(existing) = cfg.outputs.iter_mut().find(|o| extract_ip(&o.addr) == d.ip) {
            if existing.pin_lengths.is_empty()
                && reported_total > 0
                && (existing.pins != d.pins || existing.leds_per_pin != d.leds_per_pin || existing.led_count != reported_total)
            {
                existing.pins = d.pins;
                existing.leds_per_pin = d.leds_per_pin;
                existing.led_count = reported_total;
                changed = true;
            }
            continue;
        }
        // Check if a matching offline/conflict/unprobed Pico-<node_id> output moved to this IP
        let moved_idx = cfg.outputs.iter().enumerate().find_map(|(idx, o)| {
            let matches_name = matches_pico_node_name(&o.name, d.node_id);
            let is_down_or_unprobed = nodes.iter().find(|n| n.idx == idx).map(|n| !n.online).unwrap_or(true);
            if matches_name && is_down_or_unprobed { Some(idx) } else { None }
        });

        // Check if this node_id is already online at another IP (never create duplicate Pico <id> entries)
        let already_online_same_node = cfg.outputs.iter().enumerate().any(|(idx, o)| {
            let matches_name = matches_pico_node_name(&o.name, d.node_id);
            let is_up = nodes.iter().find(|n| n.idx == idx).map(|n| n.online).unwrap_or(false);
            let same_id = nodes.iter().find(|n| n.idx == idx).and_then(|n| n.node_id) == Some(d.node_id);
            (same_id || matches_name) && is_up
        });
        if already_online_same_node {
            continue;
        }

        if let Some(idx) = moved_idx {
            cfg.outputs[idx].addr = new_addr;
            if cfg.outputs[idx].pin_lengths.is_empty() && reported_total > 0 {
                cfg.outputs[idx].pins = d.pins;
                cfg.outputs[idx].leds_per_pin = d.leds_per_pin;
                cfg.outputs[idx].led_count = reported_total;
            }
            changed = true;
        } else {
            cfg.outputs.push(OutputConfig {
                name: format!("Pico {}", d.node_id),
                addr: new_addr,
                led_count: if reported_total > 0 { reported_total } else { 0 },
                pins: d.pins,
                leds_per_pin: d.leds_per_pin,
                pin_lengths: Vec::new(),
                color_order: ColorOrder::Rgb,
                abl_max_ma: 0,
                ma_per_channel: 20,
                psu_group: d.node_id.saturating_sub(1),
            });
            changed = true;
        }
    }
    changed
}

async fn read_arp_table() -> HashMap<String, (String, bool)> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = tokio::fs::read_to_string("/proc/net/arp").await {
            return parse_proc_arp(&text);
        }
    }
    HashMap::new()
}

async fn ping_once(ip: &str) -> (bool, Option<f32>) {
    if ip.is_empty() || ip == "0.0.0.0" {
        return (false, None);
    }
    if ip == "127.0.0.1" || ip == "::1" || ip == "localhost" {
        return (true, Some(0.1));
    }

    #[cfg(windows)]
    let output = Command::new("ping")
        .args(["-n", "1", "-w", "500", ip])
        .output()
        .await;

    #[cfg(not(windows))]
    let output = Command::new("ping")
        .args(["-c", "1", "-W", "1", ip])
        .output()
        .await;

    match output {
        Ok(o) => {
            let ok = o.status.success();
            let text = String::from_utf8_lossy(&o.stdout);
            (ok, if ok { parse_ping_rtt_ms(&text) } else { None })
        }
        Err(_) => (false, None),
    }
}

pub async fn probe_outputs(
    outputs: &[OutputConfig],
    prev: &PicoStatusSnapshot,
    auto_discover: bool,
) -> PicoStatusSnapshot {
    let mut set = JoinSet::new();
    for (idx, out) in outputs.iter().enumerate() {
        let ip = extract_ip(&out.addr);
        let name = out.name.clone();
        let addr = out.addr.clone();
        set.spawn(async move {
            let (ok, rtt) = ping_once(&ip).await;
            (idx, name, addr, ip, ok, rtt)
        });
    }

    let mut results = Vec::with_capacity(outputs.len());
    while let Some(res) = set.join_next().await {
        if let Ok(item) = res {
            results.push(item);
        }
    }
    results.sort_by_key(|x| x.0);

    let arp = read_arp_table().await;
    let ts = now_epoch_ms();
    let prev_seen: HashMap<String, Option<u64>> = prev
        .nodes
        .iter()
        .map(|n| (n.ip.clone(), n.last_seen_epoch_ms))
        .collect();

    let mut configured_ips = HashSet::new();
    let mut nodes = Vec::with_capacity(results.len());
    let mut online_count = 0usize;
    let mut conflict_count = 0usize;

    for (idx, name, addr, ip, ping_ok, rtt_ms) in results {
        configured_ips.insert(ip.clone());
        let arp_entry = arp.get(&ip);
        let mac = arp_entry.map(|(m, _)| m.clone());
        let arp_complete = arp_entry.map(|(_, c)| *c).unwrap_or(false);
        let node_id = mac.as_deref().and_then(parse_node_id_from_mac);
        let is_hfrl_pico = node_id.is_some();

        let reachable = ping_ok || (arp_complete && is_hfrl_pico);
        let ip_conflict = (ping_ok || arp_complete) && mac.is_some() && !is_hfrl_pico;

        let status = if ip_conflict {
            conflict_count += 1;
            "conflict".to_string()
        } else if reachable {
            online_count += 1;
            "online".to_string()
        } else {
            "offline".to_string()
        };

        let last_seen_epoch_ms = if reachable && !ip_conflict {
            Some(ts)
        } else {
            prev_seen.get(&ip).copied().flatten()
        };

        nodes.push(PicoNodeStatus {
            idx,
            name,
            addr,
            ip,
            online: reachable && !ip_conflict,
            rtt_ms,
            mac,
            is_hfrl_pico,
            ip_conflict,
            node_id,
            status,
            last_seen_epoch_ms,
        });
    }

    let mut discovered_map: HashMap<String, DiscoveredPico> = HashMap::new();
    for (ip, (mac, complete)) in &arp {
        if let Some(node_id) = parse_node_id_from_mac(mac) {
            discovered_map.insert(
                ip.clone(),
                DiscoveredPico {
                    ip: ip.clone(),
                    mac: mac.clone(),
                    node_id,
                    configured: configured_ips.contains(ip),
                    online: *complete,
                    source: "arp".to_string(),
                    pins: 0,
                    leds_per_pin: 0,
                    core1_frames: None,
                },
            );
        }
    }
    // Preserve beacon metadata (pins, leds_per_pin, source="beacon") even when ARP also sees the IP.
    // Drop stale beacons if the IP now has a non-Pico conflict or the same node_id is already seen at a new IP.
    for d in &prev.discovered {
        if d.source == "beacon" {
            let is_conflict_ip = nodes.iter().any(|n| n.ip == d.ip && n.ip_conflict);
            if is_conflict_ip {
                continue;
            }
            if let Some(existing) = discovered_map.get_mut(&d.ip) {
                existing.source = "beacon".to_string();
                if d.pins > 0 {
                    existing.pins = d.pins;
                }
                if d.leds_per_pin > 0 {
                    existing.leds_per_pin = d.leds_per_pin;
                }
                if d.core1_frames.is_some() {
                    existing.core1_frames = d.core1_frames;
                }
                existing.online = existing.online || d.online;
            } else {
                let seen_elsewhere = discovered_map
                    .values()
                    .any(|e| e.node_id == d.node_id && e.ip != d.ip);
                if seen_elsewhere {
                    continue;
                }
                let mut copy = d.clone();
                copy.configured = configured_ips.contains(&d.ip);
                discovered_map.insert(d.ip.clone(), copy);
            }
        }
    }
    let mut discovered: Vec<DiscoveredPico> = discovered_map.into_values().collect();
    discovered.sort_by_key(|d| d.node_id);

    let subnets = if prev.subnets.is_empty() {
        detect_local_prefixes()
    } else {
        prev.subnets.clone()
    };

    PicoStatusSnapshot {
        checked_epoch_ms: ts,
        last_scan_epoch_ms: prev.last_scan_epoch_ms,
        online_count,
        conflict_count,
        total_configured: nodes.len(),
        auto_discover,
        scanning: false,
        subnets,
        nodes,
        discovered,
    }
}

pub async fn scan_subnet(
    config: &Arc<ArcSwap<EngineConfig>>,
    status_store: &Arc<ArcSwap<PicoStatusSnapshot>>,
) -> PicoStatusSnapshot {
    let subnets = detect_local_prefixes();
    {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cur = (**status_store.load()).clone();
        cur.scanning = true;
        cur.subnets = subnets.clone();
        status_store.store(Arc::new(cur));
    }

    let sem = Arc::new(Semaphore::new(24));
    let mut set = JoinSet::new();
    for prefix in &subnets {
        for host in 1u8..=254u8 {
            let ip = format!("{}.{}", prefix, host);
            let permit_sem = Arc::clone(&sem);
            set.spawn(async move {
                let _permit = permit_sem.acquire().await;
                let _ = ping_once(&ip).await;
            });
        }
    }
    while set.join_next().await.is_some() {}

    let cfg_snap = config.load();
    let auto_discover = cfg_snap.auto_discover;
    let prev = status_store.load();
    let mut snap = probe_outputs(&cfg_snap.outputs, &prev, auto_discover).await;
    snap.last_scan_epoch_ms = now_epoch_ms();
    snap.subnets = subnets;

    if auto_discover {
        let updated_opt = {
            let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
            let mut updated = (**config.load()).clone();
            if reconcile_discovered_outputs(&mut updated, &snap.discovered, &snap.nodes) {
                updated.apply_auto_fps();
                config.store(Arc::new(updated.clone()));
                let _ = save_atomic(Path::new("data/cfg.json"), &updated);
                Some(updated)
            } else {
                None
            }
        };
        if let Some(updated) = updated_opt {
            snap = probe_outputs(&updated.outputs, &snap, auto_discover).await;
            snap.last_scan_epoch_ms = now_epoch_ms();
        }
    }

    {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let latest = status_store.load();
        for d in &latest.discovered {
            if !snap.discovered.iter().any(|x| x.ip == d.ip && x.source == "beacon") && d.source == "beacon" {
                snap.discovered.retain(|x| x.ip != d.ip);
                snap.discovered.push(d.clone());
            }
        }
        snap.discovered.sort_by_key(|d| d.node_id);
        snap.scanning = false;
        status_store.store(Arc::new(snap.clone()));
    }
    snap
}

pub fn spawn_pico_monitor(
    config: Arc<ArcSwap<EngineConfig>>,
    status_store: Arc<ArcSwap<PicoStatusSnapshot>>,
) {
    // 1. Dynamic UDP beacon listener (port 4049) for zero-config DHCP announcements
    let b_cfg = Arc::clone(&config);
    let b_status = Arc::clone(&status_store);
    tokio::spawn(async move {
        let Ok(sock) = AsyncUdpSocket::bind(("0.0.0.0", DISCOVERY_BEACON_PORT)).await else {
            return;
        };
        let mut buf = [0u8; 256];
        while let Ok((n, src)) = sock.recv_from(&mut buf).await {
            let text = String::from_utf8_lossy(&buf[..n]);
            let src_ip = src.ip().to_string();
            if let Some(mut disc) = parse_beacon_payload(&text, &src_ip) {
                let cfg_snap = b_cfg.load();
                disc.configured = cfg_snap.outputs.iter().any(|o| extract_ip(&o.addr) == disc.ip);
                let (cur_disc, cur_nodes) = {
                    let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                    let mut cur = (**b_status.load()).clone();
                    cur.discovered.retain(|d| d.ip != disc.ip);
                    cur.discovered.push(disc);
                    cur.discovered.sort_by_key(|d| d.node_id);
                    let out = (cur.discovered.clone(), cur.nodes.clone());
                    b_status.store(Arc::new(cur));
                    out
                };
                if cfg_snap.auto_discover {
                    let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                    let mut updated = (**b_cfg.load()).clone();
                    if updated.auto_discover
                        && reconcile_discovered_outputs(&mut updated, &cur_disc, &cur_nodes)
                    {
                        updated.apply_auto_fps();
                        b_cfg.store(Arc::new(updated.clone()));
                        let _ = save_atomic(Path::new("data/cfg.json"), &updated);
                    }
                }
            }
        }
    });

    // 2. Periodic dynamic probe (every 4s) + gentle subnet sweep (every 30s when auto_discover is ON)
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut tick: u32 = 0;
        loop {
            let cfg_snap = config.load();
            let auto_discover = cfg_snap.auto_discover;
            let prev = status_store.load();
            if !prev.scanning {
                if auto_discover && (tick == 0 || tick % 8 == 0) {
                    let _ = scan_subnet(&config, &status_store).await;
                } else {
                    let mut snap = probe_outputs(&cfg_snap.outputs, &prev, auto_discover).await;
                    if auto_discover {
                        let updated_opt = {
                            let _guard = crate::automation::cfg_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                            let mut updated = (**config.load()).clone();
                            if reconcile_discovered_outputs(&mut updated, &snap.discovered, &snap.nodes) {
                                updated.apply_auto_fps();
                                config.store(Arc::new(updated.clone()));
                                let _ = save_atomic(Path::new("data/cfg.json"), &updated);
                                Some(updated)
                            } else {
                                None
                            }
                        };
                        if let Some(updated) = updated_opt {
                            snap = probe_outputs(&updated.outputs, &snap, auto_discover).await;
                        }
                    }
                    {
                        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                        let latest = status_store.load();
                        for d in &latest.discovered {
                            if d.source == "beacon" && !snap.discovered.iter().any(|x| x.ip == d.ip && x.source == "beacon") {
                                snap.discovered.retain(|x| x.ip != d.ip);
                                snap.discovered.push(d.clone());
                            }
                        }
                        snap.discovered.sort_by_key(|d| d.node_id);
                        snap.scanning = latest.scanning;
                        status_store.store(Arc::new(snap));
                    }
                }
            }
            tick = tick.wrapping_add(1);
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_arp_and_identifies_hfrl_pico_mac() {
        let sample = "\
IP address       HW type     Flags       HW address            Mask     Device
192.0.2.201   0x1         0x0         02:00:00:28:11:01     *        eth0
192.0.2.202   0x1         0x2         aa:32:7e:89:1a:aa     *        eth0
192.0.2.205   0x1         0x2         02:00:00:28:11:05     *        eth0
192.0.2.99    0x1         0x0         00:00:00:00:00:00     *        wlan0
";
        let arp = parse_proc_arp(sample);
        assert_eq!(arp.len(), 3);
        assert_eq!(arp.get("192.0.2.201"), Some(&("02:00:00:28:11:01".to_string(), false)));
        assert_eq!(arp.get("192.0.2.202"), Some(&("aa:32:7e:89:1a:aa".to_string(), true)));
        assert_eq!(parse_node_id_from_mac("02:00:00:28:11:05"), Some(5));
        assert_eq!(parse_node_id_from_mac("aa:32:7e:89:1a:aa"), None);
    }

    #[test]
    fn parses_ping_rtt_and_beacon_and_reconciles() {
        assert_eq!(extract_ip("192.0.2.201:4048"), "192.0.2.201");
        assert_eq!(parse_ping_rtt_ms("64 bytes from 192.0.2.201: icmp_seq=1 ttl=128 time=1.24 ms"), Some(1.24));
        assert_eq!(parse_ping_rtt_ms("Reply from 192.0.2.201: bytes=32 time<1ms TTL=128"), Some(0.5));

        let b = parse_beacon_payload("HFRL400:3:192.0.2.160:02:00:00:28:11:03:8:150", "192.0.2.160").unwrap();
        assert_eq!(b.node_id, 3);
        assert_eq!(b.ip, "192.0.2.160");
        assert_eq!(b.mac, "02:00:00:28:11:03");
        assert_eq!(b.pins, 8);
        assert_eq!(b.leds_per_pin, 150);

        let mut cfg = EngineConfig::default();
        cfg.outputs = vec![
            OutputConfig {
                name: "Pico 1".into(),
                addr: "192.0.2.201:4048".into(),
                led_count: 1100,
                pins: 22,
                leds_per_pin: 50,
                pin_lengths: Vec::new(),
                color_order: ColorOrder::Rgb,
                abl_max_ma: 15000,
                ma_per_channel: 20,
                psu_group: 0,
            },
            OutputConfig {
                name: "Pico 2".into(),
                addr: "192.0.2.202:4048".into(),
                led_count: 1100,
                pins: 22,
                leds_per_pin: 50,
                pin_lengths: Vec::new(),
                color_order: ColorOrder::Rgb,
                abl_max_ma: 15000,
                ma_per_channel: 20,
                psu_group: 1,
            },
        ];
        let moved = DiscoveredPico {
            ip: "192.0.2.155".into(),
            mac: "02:00:00:28:11:02".into(),
            node_id: 2,
            configured: false,
            online: true,
            source: "arp".into(),
            pins: 0,
            leds_per_pin: 0,
            core1_frames: None,
        };
        let nodes = vec![
            PicoNodeStatus { idx: 0, online: false, ..Default::default() },
            PicoNodeStatus { idx: 1, online: false, ip_conflict: true, ..Default::default() },
        ];
        assert!(reconcile_discovered_outputs(&mut cfg, &[moved, b], &nodes));
        assert_eq!(cfg.outputs[1].addr, "192.0.2.155:4048"); // Pico-2 moved cleanly!
        assert_eq!(cfg.outputs.len(), 3); // Pico-3 auto-added!
        assert_eq!(cfg.outputs[2].name, "Pico 3");
        assert_eq!(cfg.outputs[2].led_count, 1200); // 8 * 150!
    }

    #[test]
    fn pico_node_name_matching_avoids_prefix_collisions() {
        assert!(matches_pico_node_name("Pico 1", 1));
        assert!(matches_pico_node_name("Pico-1", 1));
        assert!(matches_pico_node_name("Pico 1 (Roof)", 1));
        assert!(!matches_pico_node_name("Pico 10", 1));
        assert!(!matches_pico_node_name("Pico-12", 1));
        assert!(matches_pico_node_name("Pico 10", 10));
    }
}
