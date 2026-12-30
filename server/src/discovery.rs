use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket as AsyncUdpSocket;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::automation::{save_atomic, EngineConfig, OutputConfig};
use crate::color::ColorOrder;
use crate::engine::TOTAL_LEDS;

pub const PICO_MAC_PREFIX: &str = "02:00:00:28:11:";
pub const DISCOVERY_BEACON_PORT: u16 = 4049;
const BEACON_TTL_MS: u64 = 30_000;
const MAX_DISCOVERED: usize = 64;
const MAX_CONFIGURED_OUTPUTS: usize = 16;
const BEACON_SAVE_MIN_INTERVAL: Duration = Duration::from_secs(2);
const BEACON_MIN_PER_IP: Duration = Duration::from_millis(500);
const BEACON_GLOBAL_MAX_PER_SEC: u32 = 64;
const HOLD_RESYNC_COOLDOWN: Duration = Duration::from_secs(10);

fn ota_active_ips() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn is_ota_active_ip(ip: &str) -> bool {
    let set = ota_active_ips().lock().unwrap_or_else(|e| e.into_inner());
    set.contains(ip)
}

/// Temporarily marks `ip` offline in `pico_status` so the 400 Hz render loop skips
/// DDP traffic strictly to that Pico during OTA without modifying `engine.rs`.
pub struct OtaPauseGuard {
    ip: String,
    status_store: Arc<ArcSwap<PicoStatusSnapshot>>,
    prev_node: Option<PicoNodeStatus>,
    inserted: bool,
    had_checked_zero: bool,
}

pub fn begin_ota_pause(
    status_store: &Arc<ArcSwap<PicoStatusSnapshot>>,
    idx: usize,
    ip: &str,
) -> OtaPauseGuard {
    {
        let mut set = ota_active_ips().lock().unwrap_or_else(|e| e.into_inner());
        set.insert(ip.to_string());
    }
    let mut prev_node = None;
    let mut inserted = false;
    let had_checked_zero;
    {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cur = (**status_store.load()).clone();
        had_checked_zero = cur.checked_epoch_ms == 0;
        if had_checked_zero {
            cur.checked_epoch_ms = now_epoch_ms().max(1);
        }
        let match_pos = cur
            .nodes
            .iter()
            .position(|n| n.idx == idx && n.ip == ip)
            .or_else(|| cur.nodes.iter().position(|n| n.ip == ip));
        if let Some(pos) = match_pos {
            let node = &mut cur.nodes[pos];
            prev_node = Some(node.clone());
            node.online = false;
            if node.status == "online" {
                node.status = "offline".to_string();
            }
        } else {
            cur.nodes.push(PicoNodeStatus {
                idx,
                ip: ip.to_string(),
                online: false,
                status: "offline".to_string(),
                ..Default::default()
            });
            inserted = true;
        }
        cur.online_count = cur.nodes.iter().filter(|n| n.online && !n.ip_conflict).count();
        cur.conflict_count = cur.nodes.iter().filter(|n| n.ip_conflict).count();
        status_store.store(Arc::new(cur));
    }
    OtaPauseGuard {
        ip: ip.to_string(),
        status_store: Arc::clone(status_store),
        prev_node,
        inserted,
        had_checked_zero,
    }
}

impl Drop for OtaPauseGuard {
    fn drop(&mut self) {
        {
            let mut set = ota_active_ips().lock().unwrap_or_else(|e| e.into_inner());
            set.remove(&self.ip);
        }
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cur = (**self.status_store.load()).clone();
        if self.inserted {
            cur.nodes.retain(|n| n.ip != self.ip);
        } else if let Some(prev) = &self.prev_node {
            let match_pos = cur
                .nodes
                .iter()
                .position(|n| n.idx == prev.idx && n.ip == prev.ip)
                .or_else(|| cur.nodes.iter().position(|n| n.ip == prev.ip));
            if let Some(pos) = match_pos {
                let node = &mut cur.nodes[pos];
                node.online = prev.online;
                node.status = prev.status.clone();
            }
        }
        if self.had_checked_zero && cur.nodes.is_empty() {
            cur.checked_epoch_ms = 0;
        }
        cur.online_count = cur.nodes.iter().filter(|n| n.online && !n.ip_conflict).count();
        cur.conflict_count = cur.nodes.iter().filter(|n| n.ip_conflict).count();
        self.status_store.store(Arc::new(cur));
    }
}

async fn detect_local_prefixes_async() -> Vec<String> {
    tokio::task::spawn_blocking(detect_local_prefixes)
        .await
        .unwrap_or_else(|_| vec!["192.168.1".to_string()])
}

async fn reconcile_and_save_async(
    config: &Arc<ArcSwap<EngineConfig>>,
    discovered: Vec<DiscoveredPico>,
    nodes: Vec<PicoNodeStatus>,
) -> Option<EngineConfig> {
    let cfg_store = Arc::clone(config);
    tokio::task::spawn_blocking(move || {
        let _guard = crate::automation::cfg_write_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut updated = (**cfg_store.load()).clone();
        if updated.auto_discover
            && reconcile_discovered_outputs(&mut updated, &discovered, &nodes)
        {
            updated.apply_auto_fps();
            cfg_store.store(Arc::new(updated.clone()));
            save_cfg_logged(&updated);
            Some(updated)
        } else {
            None
        }
    })
    .await
    .ok()
    .flatten()
}

fn status_write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub fn store_status_snapshot(target: &ArcSwap<PicoStatusSnapshot>, snap: PicoStatusSnapshot) {
    let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
    target.store(Arc::new(snap));
}

fn save_cfg_logged(cfg: &EngineConfig) {
    if let Err(e) = save_atomic(Path::new("data/cfg.json"), cfg) {
        eprintln!("[DISCOVERY SAVE ERROR] Failed to write data/cfg.json: {}", e);
    }
}

struct ScanGuard<'a> {
    status_store: &'a Arc<ArcSwap<PicoStatusSnapshot>>,
}

impl Drop for ScanGuard<'_> {
    fn drop(&mut self) {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cur = (**self.status_store.load()).clone();
        if cur.scanning {
            cur.scanning = false;
            self.status_store.store(Arc::new(cur));
        }
    }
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
    #[serde(default)]
    pub hold_state: Option<bool>,
    #[serde(default)]
    pub last_seen_epoch_ms: u64,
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
    if let Ok(sa) = s.parse::<SocketAddr>() {
        return sa.ip().to_string();
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return ip.to_string();
    }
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

fn format_ip_port(ip: &str, port: u16) -> Option<String> {
    let parsed: IpAddr = ip.trim().parse().ok()?;
    Some(SocketAddr::new(parsed, port).to_string())
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            if segs[..5] == [0, 0, 0, 0, 0] && segs[5] == 0xffff {
                if let Some(v4) = v6.to_ipv4() {
                    return IpAddr::V4(v4);
                }
            }
            IpAddr::V6(v6)
        }
        v4 => v4,
    }
}

fn is_private_or_local_ip(ip: IpAddr, local_prefixes: &[String]) -> bool {
    match normalize_ip(ip) {
        IpAddr::V4(v4) => {
            if v4.is_private() || v4.is_loopback() || v4.is_link_local() {
                return true;
            }
            let o = v4.octets();
            let p = format!("{}.{}.{}", o[0], o[1], o[2]);
            local_prefixes.iter().any(|lp| lp == &p)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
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
    if parts.len() < 8 {
        return None;
    }
    let node_id = parts[0].parse::<u8>().ok()?;
    let ip = if !src_ip.trim().is_empty() {
        normalize_ip(src_ip.trim().parse::<IpAddr>().ok()?).to_string()
    } else {
        normalize_ip(parts.get(1)?.trim().parse::<IpAddr>().ok()?).to_string()
    };
    let mut octets = [0u8; 6];
    for (i, part) in parts[2..8].iter().enumerate() {
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        octets[i] = u8::from_str_radix(part, 16).ok()?;
    }
    if octets[5] != node_id {
        return None;
    }
    let mac = format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        octets[0], octets[1], octets[2], octets[3], octets[4], octets[5]
    );
    let (pins, leds_per_pin) = if parts.len() >= 10 {
        let p = parts[8].split_whitespace().next().unwrap_or("").parse::<usize>().unwrap_or(0).min(22);
        let l = parts[9].split_whitespace().next().unwrap_or("").parse::<usize>().unwrap_or(0).min(400);
        (p, l)
    } else {
        (0, 0)
    };
    if !mac.starts_with(PICO_MAC_PREFIX) || parse_node_id_from_mac(&mac) != Some(node_id) {
        return None;
    }
    let core1_frames = trimmed
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("c1="))
        .and_then(|v| v.parse::<u32>().ok());
    let hold_state = trimmed
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("hs="))
        .and_then(|v| match v {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        });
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
        hold_state,
        last_seen_epoch_ms: now_epoch_ms(),
    })
}

fn is_lan_prefix(p: &str) -> bool {
    let parts: Vec<u8> = p.split('.').filter_map(|x| x.parse().ok()).collect();
    if parts.len() != 3 {
        return false;
    }
    parts[0] == 10 || (parts[0] == 192 && parts[1] == 168) || (parts[0] == 172 && (16..=31).contains(&parts[1]))
}

#[cfg(target_os = "linux")]
fn is_virtual_or_vpn_iface(name: &str) -> bool {
    const SKIP_PREFIXES: &[&str] = &[
        "lo", "docker", "br-", "veth", "virbr", "cni", "flannel", "kube", "calico",
        "tun", "tap", "wg", "tailscale", "zt", "ppp", "dummy", "podman",
    ];
    SKIP_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn ip_in_local_subnets(ip: &str, subnets: &[String]) -> bool {
    let Ok(parsed) = ip.trim().parse::<IpAddr>() else {
        return false;
    };
    match normalize_ip(parsed) {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            let prefix = format!("{}.{}.{}", o[0], o[1], o[2]);
            subnets.iter().any(|s| s == &prefix)
        }
        IpAddr::V6(_) => false,
    }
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

    // Enumerate global IPv4 interfaces on Linux, skipping Docker/container/VPN virtual links
    // so discovery sweeps stay confined to physical LAN subnets.
    #[cfg(target_os = "linux")]
    if let Ok(out) = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let ifname = line.split_whitespace().nth(1).unwrap_or("");
            if is_virtual_or_vpn_iface(ifname) {
                continue;
            }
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

fn output_geometry_locked(cfg: &EngineConfig, output_idx: usize) -> bool {
    let Some(out) = cfg.outputs.get(output_idx) else {
        return true;
    };
    if !out.pin_lengths.is_empty() {
        return true;
    }
    let base_ch = output_idx.saturating_mul(22);
    let end_ch = base_ch.saturating_add(22);
    if cfg.chains.iter().any(|c| c.pins.iter().any(|p| p.ch >= base_ch && p.ch < end_ch)) {
        return true;
    }
    let board_start: usize = cfg.outputs.iter().take(output_idx).map(|o| o.led_count).sum();
    let board_end = board_start.saturating_add(out.led_count);
    cfg.segments.iter().any(|s| {
        if !s.locked || s.len == 0 {
            return false;
        }
        let seg_end = s.start.saturating_add(s.len);
        s.start < board_end && seg_end > board_start
    })
}

fn any_output_locked_from(cfg: &EngineConfig, start_idx: usize) -> bool {
    (start_idx..cfg.outputs.len()).any(|idx| output_geometry_locked(cfg, idx))
}

/// Applies dynamic discovery results to `EngineConfig`:
/// - Auto-adds newly discovered online HFRL400 Picos (`02:00:00:28:11:xx`).
/// - If an existing `Pico-<node_id>` entry is offline/conflict and that `node_id` is online at a new IP, updates its IP.
pub fn reconcile_discovered_outputs(cfg: &mut EngineConfig, discovered: &[DiscoveredPico], nodes: &[PicoNodeStatus]) -> bool {
    let mut changed = false;
    for d in discovered.iter().filter(|d| d.online) {
        let Some(new_addr) = format_ip_port(&d.ip, 4048) else {
            continue;
        };
        let reported_total = if d.pins > 0 && d.leds_per_pin > 0 {
            d.pins.min(22).saturating_mul(d.leds_per_pin.min(400)).min(8800)
        } else {
            0
        };
        let current_total: usize = cfg.outputs.iter().fold(0usize, |a, o| a.saturating_add(o.led_count));
        if let Some(existing_idx) = cfg.outputs.iter().position(|o| extract_ip(&o.addr) == d.ip) {
            if is_ota_active_ip(&d.ip) {
                continue;
            }
            if !any_output_locked_from(cfg, existing_idx) && reported_total > 0 {
                let existing = &mut cfg.outputs[existing_idx];
                // Never auto-revert intentional led_count = 0 (e.g. cleared chains / reset Pico),
                // and do not overestimate HFR2 Picos whose configured led_count is below pins * max_leds_per_pin.
                if existing.led_count == 0 {
                    continue;
                }
                let likely_hfr2_smaller = existing.pins == d.pins
                    && existing.leds_per_pin == d.leds_per_pin
                    && existing.led_count < reported_total;
                let next_total = current_total
                    .saturating_sub(existing.led_count)
                    .saturating_add(reported_total);
                if !likely_hfr2_smaller
                    && next_total <= TOTAL_LEDS
                    && (existing.pins != d.pins
                        || existing.leds_per_pin != d.leds_per_pin
                        || existing.led_count != reported_total)
                {
                    existing.pins = d.pins;
                    existing.leds_per_pin = d.leds_per_pin;
                    existing.led_count = reported_total;
                    changed = true;
                }
            }
            continue;
        }
        // Check if a matching offline/conflict/unprobed Pico-<node_id> output moved to this IP
        let moved_idx = cfg.outputs.iter().enumerate().find_map(|(idx, o)| {
            let matches_name = matches_pico_node_name(&o.name, d.node_id);
            let o_ip = extract_ip(&o.addr);
            if is_ota_active_ip(&o_ip) {
                return None;
            }
            let is_down_or_unprobed = nodes
                .iter()
                .find(|n| n.ip == o_ip)
                .map(|n| !n.online)
                .unwrap_or(true);
            if matches_name && is_down_or_unprobed { Some(idx) } else { None }
        });

        // Check if this node_id is already online at another IP (never create duplicate Pico <id> entries)
        let already_online_same_node = cfg.outputs.iter().any(|o| {
            let matches_name = matches_pico_node_name(&o.name, d.node_id);
            let o_ip = extract_ip(&o.addr);
            let node_opt = nodes.iter().find(|n| n.ip == o_ip);
            let is_up = node_opt.map(|n| n.online).unwrap_or(false) || is_ota_active_ip(&o_ip);
            let same_id = node_opt.and_then(|n| n.node_id) == Some(d.node_id);
            (same_id || matches_name) && is_up
        });
        if already_online_same_node {
            continue;
        }

        if let Some(idx) = moved_idx {
            let geom_locked = any_output_locked_from(cfg, idx);
            cfg.outputs[idx].addr = new_addr;
            if !geom_locked && reported_total > 0 && cfg.outputs[idx].led_count > 0 {
                let likely_hfr2_smaller = cfg.outputs[idx].pins == d.pins
                    && cfg.outputs[idx].leds_per_pin == d.leds_per_pin
                    && cfg.outputs[idx].led_count < reported_total;
                let next_total = current_total
                    .saturating_sub(cfg.outputs[idx].led_count)
                    .saturating_add(reported_total);
                if !likely_hfr2_smaller && next_total <= TOTAL_LEDS {
                    cfg.outputs[idx].pins = d.pins;
                    cfg.outputs[idx].leds_per_pin = d.leds_per_pin;
                    cfg.outputs[idx].led_count = reported_total;
                }
            }
            changed = true;
        } else if cfg.outputs.len() < MAX_CONFIGURED_OUTPUTS {
            let fits_total = reported_total > 0
                && current_total.saturating_add(reported_total) <= TOTAL_LEDS;
            cfg.outputs.push(OutputConfig {
                name: format!("Pico {}", d.node_id),
                addr: new_addr,
                led_count: if fits_total { reported_total } else { 0 },
                pins: if fits_total { d.pins } else { 0 },
                leds_per_pin: if fits_total { d.leds_per_pin } else { 0 },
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
    let Ok(parsed_ip) = ip.trim().parse::<IpAddr>() else {
        return (false, None);
    };
    if parsed_ip.is_unspecified() {
        return (false, None);
    }
    let ip_str = parsed_ip.to_string();

    #[cfg(windows)]
    let output = Command::new("ping")
        .args(["-n", "1", "-w", "500", &ip_str])
        .output()
        .await;

    #[cfg(not(windows))]
    let output = Command::new("ping")
        .args(["-c", "1", "-W", "1", "--", &ip_str])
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
    let sem = Arc::new(Semaphore::new(16));
    let mut set = JoinSet::new();
    for (idx, out) in outputs.iter().enumerate() {
        let ip = extract_ip(&out.addr);
        let name = out.name.clone();
        let addr = out.addr.clone();
        let permit_sem = Arc::clone(&sem);
        set.spawn(async move {
            let _permit = permit_sem.acquire().await;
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

    let subnets = if prev.subnets.is_empty() {
        detect_local_prefixes_async().await
    } else {
        prev.subnets.clone()
    };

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

        let ota_paused = is_ota_active_ip(&ip);
        let reachable = !ota_paused && (ping_ok || (arp_complete && is_hfrl_pico));
        // Only treat non-HFRL MACs as IP conflicts on the same L2 subnet so routed Picos are never falsely flagged.
        let same_l2 = ip_in_local_subnets(&ip, &subnets);
        let ip_conflict = !ota_paused && same_l2 && (ping_ok || arp_complete) && mac.is_some() && !is_hfrl_pico;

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
                    hold_state: None,
                    last_seen_epoch_ms: if *complete { ts } else { 0 },
                },
            );
        }
    }
    // Preserve fresh beacon metadata (pins, leds_per_pin, core1_frames, hold_state, source="beacon")
    // without refreshing the beacon timestamp from ARP (so expired beacons age out cleanly).
    for d in &prev.discovered {
        if d.source == "beacon" {
            let is_fresh = d.last_seen_epoch_ms > 0
                && ts.saturating_sub(d.last_seen_epoch_ms) <= BEACON_TTL_MS;
            if !is_fresh {
                continue;
            }
            let is_conflict_ip = nodes.iter().any(|n| n.ip == d.ip && n.ip_conflict);
            if is_conflict_ip {
                continue;
            }
            if let Some(existing) = discovered_map.get_mut(&d.ip) {
                if existing.mac != d.mac {
                    continue;
                }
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
                if d.hold_state.is_some() {
                    existing.hold_state = d.hold_state;
                }
                existing.online = existing.online || d.online;
                // Keep beacon's own timestamp so ARP never keeps stale beacon metadata alive indefinitely.
                existing.last_seen_epoch_ms = d.last_seen_epoch_ms;
            } else {
                let seen_elsewhere = discovered_map
                    .values()
                    .any(|e| e.node_id == d.node_id && e.ip != d.ip);
                let node_online_elsewhere = nodes
                    .iter()
                    .any(|n| n.node_id == Some(d.node_id) && n.online && n.ip != d.ip);
                if seen_elsewhere || node_online_elsewhere {
                    continue;
                }
                let mut copy = d.clone();
                copy.configured = configured_ips.contains(&d.ip);
                discovered_map.insert(d.ip.clone(), copy);
            }
        }
    }
    let mut discovered: Vec<DiscoveredPico> = discovered_map.into_values().collect();
    if discovered.len() > MAX_DISCOVERED {
        discovered.sort_by_key(|d| std::cmp::Reverse(d.last_seen_epoch_ms));
        discovered.truncate(MAX_DISCOVERED);
    }
    discovered.sort_by_key(|d| d.node_id);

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

fn merge_fresh_beacons(
    snap: &mut PicoStatusSnapshot,
    latest_discovered: &[DiscoveredPico],
    configured_ips: &HashSet<String>,
) {
    let now_ms = now_epoch_ms();
    snap.discovered.retain(|d| {
        d.source != "beacon"
            || (d.last_seen_epoch_ms > 0
                && now_ms.saturating_sub(d.last_seen_epoch_ms) <= BEACON_TTL_MS
                && !snap.nodes.iter().any(|n| n.ip == d.ip && n.ip_conflict))
    });
    for d in latest_discovered {
        if d.source != "beacon" {
            continue;
        }
        if d.last_seen_epoch_ms == 0
            || now_ms.saturating_sub(d.last_seen_epoch_ms) > BEACON_TTL_MS
        {
            continue;
        }
        if snap.nodes.iter().any(|n| n.ip == d.ip && n.ip_conflict) {
            continue;
        }
        // Don't let an unverified beacon overwrite an online probed/ARP entry with a conflicting MAC/IP.
        if snap
            .nodes
            .iter()
            .any(|n| n.online && ((n.ip == d.ip && n.mac.as_deref().is_some_and(|m| m != d.mac)) || (n.node_id == Some(d.node_id) && n.ip != d.ip)))
        {
            continue;
        }
        if snap
            .discovered
            .iter()
            .any(|x| x.source == "arp" && x.online && ((x.ip == d.ip && x.mac != d.mac) || (x.node_id == d.node_id && x.ip != d.ip)))
        {
            continue;
        }
        let already_newer = snap
            .discovered
            .iter()
            .any(|x| x.ip == d.ip && x.source == "beacon" && x.last_seen_epoch_ms >= d.last_seen_epoch_ms);
        if !already_newer {
            snap.discovered.retain(|x| x.ip != d.ip);
            snap.discovered.push(d.clone());
        }
    }
    // Deduplicate by node_id (preferring online ARP over unverified beacon on conflicting IP; freshest beacon otherwise)
    let mut by_node: HashMap<u8, DiscoveredPico> = HashMap::new();
    for mut d in snap.discovered.drain(..) {
        d.configured = configured_ips.contains(&d.ip);
        let replace = match by_node.get(&d.node_id) {
            None => true,
            Some(cur) => {
                if cur.source == "arp" && cur.online && d.source == "beacon" && d.ip != cur.ip {
                    false
                } else {
                    d.last_seen_epoch_ms > cur.last_seen_epoch_ms
                        || (d.last_seen_epoch_ms == cur.last_seen_epoch_ms
                            && d.source == "beacon"
                            && cur.source != "beacon")
                }
            }
        };
        if replace {
            by_node.insert(d.node_id, d);
        }
    }
    let mut deduped: Vec<DiscoveredPico> = by_node.into_values().collect();
    if deduped.len() > MAX_DISCOVERED {
        deduped.sort_by_key(|d| std::cmp::Reverse(d.last_seen_epoch_ms));
        deduped.truncate(MAX_DISCOVERED);
    }
    deduped.sort_by_key(|d| d.node_id);
    snap.discovered = deduped;
}

pub async fn scan_subnet(
    config: &Arc<ArcSwap<EngineConfig>>,
    status_store: &Arc<ArcSwap<PicoStatusSnapshot>>,
) -> PicoStatusSnapshot {
    let subnets = detect_local_prefixes_async().await;
    let already_scanning = {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cur = (**status_store.load()).clone();
        if cur.scanning {
            return cur;
        }
        cur.scanning = true;
        cur.subnets = subnets.clone();
        status_store.store(Arc::new(cur));
        false
    };
    let _ = already_scanning;
    let _scan_guard = ScanGuard { status_store };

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
        if let Some(updated) = reconcile_and_save_async(config, snap.discovered.clone(), snap.nodes.clone()).await {
            snap = probe_outputs(&updated.outputs, &snap, auto_discover).await;
            snap.last_scan_epoch_ms = now_epoch_ms();
        }
    }

    let configured_ips: HashSet<String> = config
        .load()
        .outputs
        .iter()
        .map(|o| extract_ip(&o.addr))
        .collect();
    {
        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
        let latest = status_store.load();
        merge_fresh_beacons(&mut snap, &latest.discovered, &configured_ips);
        snap.last_scan_epoch_ms = snap.last_scan_epoch_ms.max(latest.last_scan_epoch_ms);
        snap.scanning = false;
        status_store.store(Arc::new(snap.clone()));
    }
    snap
}

fn maybe_resync_hold_state(
    config: &Arc<ArcSwap<EngineConfig>>,
    snap: &PicoStatusSnapshot,
    prev_online: &mut HashMap<String, bool>,
    last_sync: &mut HashMap<String, Instant>,
) {
    let cfg = config.load();
    let desired = cfg.hold_last_state;
    let mut alive_ips = HashSet::new();
    for o in &cfg.outputs {
        let ip = extract_ip(&o.addr);
        if ip.is_empty() {
            continue;
        }
        alive_ips.insert(ip.clone());
        let is_online = snap
            .nodes
            .iter()
            .find(|n| n.ip == ip)
            .map(|n| n.online && !n.ip_conflict)
            .unwrap_or(false);
        let was_online = prev_online.insert(ip.clone(), is_online).unwrap_or(false);
        if !is_online || is_ota_active_ip(&ip) {
            continue;
        }
        let beacon_hs = snap
            .discovered
            .iter()
            .find(|d| d.ip == ip && d.source == "beacon")
            .and_then(|d| d.hold_state);
        let mismatch = beacon_hs.map(|actual| actual != desired).unwrap_or(false);
        let came_online = !was_online && beacon_hs.map(|actual| actual != desired).unwrap_or(true);
        if !mismatch && !came_online {
            continue;
        }
        let cooldown_ok = last_sync
            .get(&ip)
            .map(|t| t.elapsed() >= HOLD_RESYNC_COOLDOWN)
            .unwrap_or(true);
        if !cooldown_ok {
            continue;
        }
        last_sync.insert(ip.clone(), Instant::now());
        let cfg_clone = Arc::clone(config);
        tokio::spawn(async move {
            let lock = crate::ota::pico_udp_lock(&ip);
            let Ok(_guard) = lock.try_lock_owned() else {
                return;
            };
            if is_ota_active_ip(&ip) {
                return;
            }
            let target = cfg_clone.load().hold_last_state;
            if let Err(e) = crate::ota::push_pico_hold_state(&ip, target).await {
                eprintln!("[DISCOVERY] Failed to resync hold_last_state={} to {}: {}", target, ip, e);
            }
        });
    }
    prev_online.retain(|ip, _| alive_ips.contains(ip));
    last_sync.retain(|ip, _| alive_ips.contains(ip));
}

pub fn spawn_pico_monitor(
    config: Arc<ArcSwap<EngineConfig>>,
    status_store: Arc<ArcSwap<PicoStatusSnapshot>>,
) {
    // 1. Dynamic UDP beacon listener (port 4049) for zero-config DHCP announcements
    let b_cfg = Arc::clone(&config);
    let b_status = Arc::clone(&status_store);
    tokio::spawn(async move {
        let sock = match AsyncUdpSocket::bind(("0.0.0.0", DISCOVERY_BEACON_PORT)).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "[DISCOVERY] Failed to bind UDP beacon port {}: {}",
                    DISCOVERY_BEACON_PORT, e
                );
                return;
            }
        };
        let mut buf = [0u8; 256];
        let mut local_prefixes = detect_local_prefixes_async().await;
        let mut prefixes_refreshed_at = Instant::now();
        let mut last_reconcile_save: Option<Instant> = None;
        let mut per_ip_last: HashMap<String, Instant> = HashMap::new();
        let mut global_window_start = Instant::now();
        let mut global_window_count: u32 = 0;
        while let Ok((n, src)) = sock.recv_from(&mut buf).await {
            let now = Instant::now();
            if global_window_start.elapsed() >= Duration::from_secs(1) {
                global_window_start = now;
                global_window_count = 0;
            }
            if global_window_count >= BEACON_GLOBAL_MAX_PER_SEC {
                continue;
            }
            if prefixes_refreshed_at.elapsed() >= Duration::from_secs(30) {
                local_prefixes = detect_local_prefixes_async().await;
                prefixes_refreshed_at = Instant::now();
            }
            if !is_private_or_local_ip(src.ip(), &local_prefixes) {
                continue;
            }
            let src_ip = normalize_ip(src.ip()).to_string();
            if let Some(prev_at) = per_ip_last.get(&src_ip) {
                if now.duration_since(*prev_at) < BEACON_MIN_PER_IP {
                    continue;
                }
            }
            if per_ip_last.len() > 128 {
                per_ip_last.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
            }
            per_ip_last.insert(src_ip.clone(), now);
            global_window_count = global_window_count.saturating_add(1);

            let text = String::from_utf8_lossy(&buf[..n]);
            if let Some(mut disc) = parse_beacon_payload(&text, &src_ip) {
                let now_ms = now_epoch_ms();
                disc.last_seen_epoch_ms = now_ms;
                let cfg_snap = b_cfg.load();
                disc.configured = cfg_snap.outputs.iter().any(|o| extract_ip(&o.addr) == disc.ip);
                let (cur_disc, cur_nodes) = {
                    let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                    let mut cur = (**b_status.load()).clone();
                    // Guard against beacon spoofing: never overwrite/evict conflicted IPs, online probed nodes
                    // with a different MAC or IP, or online ARP-verified entries for the same node_id.
                    if cur.nodes.iter().any(|nd| nd.ip == disc.ip && nd.ip_conflict) {
                        continue;
                    }
                    if cur.nodes.iter().any(|nd| {
                        nd.online
                            && ((nd.ip == disc.ip
                                && nd.mac.as_deref().is_some_and(|m| m != disc.mac))
                                || (nd.node_id == Some(disc.node_id) && nd.ip != disc.ip))
                    }) {
                        continue;
                    }
                    if cur.discovered.iter().any(|d| {
                        d.source == "arp"
                            && d.online
                            && ((d.ip == disc.ip && d.mac != disc.mac)
                                || (d.node_id == disc.node_id && d.ip != disc.ip))
                    }) {
                        continue;
                    }
                    cur.discovered.retain(|d| {
                        d.ip != disc.ip
                            && d.node_id != disc.node_id
                            && (d.source != "beacon"
                                || (d.last_seen_epoch_ms > 0
                                    && now_ms.saturating_sub(d.last_seen_epoch_ms) <= BEACON_TTL_MS))
                    });
                    cur.discovered.push(disc);
                    if cur.discovered.len() > MAX_DISCOVERED {
                        cur.discovered.sort_by_key(|d| std::cmp::Reverse(d.last_seen_epoch_ms));
                        cur.discovered.truncate(MAX_DISCOVERED);
                    }
                    cur.discovered.sort_by_key(|d| d.node_id);
                    let out = (cur.discovered.clone(), cur.nodes.clone());
                    b_status.store(Arc::new(cur));
                    out
                };
                let can_reconcile = last_reconcile_save
                    .map(|t| t.elapsed() >= BEACON_SAVE_MIN_INTERVAL)
                    .unwrap_or(true);
                if cfg_snap.auto_discover && can_reconcile {
                    if reconcile_and_save_async(&b_cfg, cur_disc, cur_nodes).await.is_some() {
                        last_reconcile_save = Some(Instant::now());
                    }
                }
            }
        }
    });

    // 2. Periodic dynamic probe (every 4s) + gentle subnet sweep (every 30s when auto_discover is ON)
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut tick: u32 = 0;
        let mut prev_online: HashMap<String, bool> = HashMap::new();
        let mut last_hold_sync: HashMap<String, Instant> = HashMap::new();
        loop {
            let cfg_snap = config.load();
            let auto_discover = cfg_snap.auto_discover;
            let prev = status_store.load();
            if !prev.scanning {
                if auto_discover && (tick == 0 || tick % 8 == 0) {
                    let snap = scan_subnet(&config, &status_store).await;
                    maybe_resync_hold_state(&config, &snap, &mut prev_online, &mut last_hold_sync);
                } else {
                    let mut snap = probe_outputs(&cfg_snap.outputs, &prev, auto_discover).await;
                    if auto_discover {
                        if let Some(updated) =
                            reconcile_and_save_async(&config, snap.discovered.clone(), snap.nodes.clone()).await
                        {
                            snap = probe_outputs(&updated.outputs, &snap, auto_discover).await;
                        }
                    }
                    let configured_ips: HashSet<String> = config
                        .load()
                        .outputs
                        .iter()
                        .map(|o| extract_ip(&o.addr))
                        .collect();
                    let final_snap = {
                        let _sg = status_write_lock().lock().unwrap_or_else(|e| e.into_inner());
                        let latest = status_store.load();
                        // Guard against overwriting a newer scan_subnet snapshot with a stale periodic probe.
                        if latest.last_scan_epoch_ms > snap.last_scan_epoch_ms
                            || latest.checked_epoch_ms > snap.checked_epoch_ms
                        {
                            let mut merged = (**latest).clone();
                            merge_fresh_beacons(&mut merged, &snap.discovered, &configured_ips);
                            merged.last_scan_epoch_ms = merged.last_scan_epoch_ms.max(snap.last_scan_epoch_ms);
                            status_store.store(Arc::new(merged.clone()));
                            merged
                        } else {
                            merge_fresh_beacons(&mut snap, &latest.discovered, &configured_ips);
                            snap.last_scan_epoch_ms = snap.last_scan_epoch_ms.max(latest.last_scan_epoch_ms);
                            snap.scanning = latest.scanning;
                            status_store.store(Arc::new(snap.clone()));
                            snap
                        }
                    };
                    maybe_resync_hold_state(&config, &final_snap, &mut prev_online, &mut last_hold_sync);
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

        let b = parse_beacon_payload("HFRL400:3:192.0.2.160:02:00:00:28:11:03:8:150 hs=1", "192.0.2.160").unwrap();
        assert_eq!(b.node_id, 3);
        assert_eq!(b.ip, "192.0.2.160");
        assert_eq!(b.mac, "02:00:00:28:11:03");
        assert_eq!(b.pins, 8);
        assert_eq!(b.leds_per_pin, 150);
        assert_eq!(b.hold_state, Some(true));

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
            hold_state: None,
            last_seen_epoch_ms: 0,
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

        // Intentional led_count = 0 must not be auto-reverted by a beacon.
        cfg.outputs[2].led_count = 0;
        cfg.outputs[2].pins = 0;
        cfg.outputs[2].leds_per_pin = 0;
        let b_again = parse_beacon_payload("HFRL400:3:192.0.2.160:02:00:00:28:11:03:8:150 hs=0", "192.0.2.160").unwrap();
        assert_eq!(b_again.hold_state, Some(false));
        assert!(!reconcile_discovered_outputs(&mut cfg, &[b_again], &nodes));
        assert_eq!(cfg.outputs[2].led_count, 0);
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
