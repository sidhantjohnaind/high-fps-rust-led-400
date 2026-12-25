use std::net::SocketAddr;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::net::UdpSocket;

pub const OTA_UDP_PORT: u16 = 4050;
const OTA_MAGIC: &[u8; 4] = b"HFOT";
const OTA_CMD_BEGIN: u8 = 1;
const OTA_CMD_DATA: u8 = 2;
const OTA_CMD_COMMIT: u8 = 3;
const OTA_CMD_CFG: u8 = 4;
const OTA_CMD_PIN_CFG: u8 = 5;
const OTA_CMD_ACK_MASK: u8 = 0x80;

const UF2_MAGIC0: u32 = 0x0A32_4655;
const UF2_MAGIC1: u32 = 0x9E5D_5157;
const UF2_MAGIC_END: u32 = 0x0AB1_6F30;
const XIP_BASE: u32 = 0x1000_0000;
const OTA_MAX_SIZE: usize = 0x0E_0000; // 896 KB

#[derive(Debug, Clone, Serialize)]
pub struct OtaResult {
    pub ok: bool,
    pub ip: String,
    pub bytes: usize,
    pub crc32: String,
    pub duration_ms: u64,
    pub message: String,
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Accepts either a raw RP2040 `.bin` or a `.uf2` file and returns the contiguous flash image starting at `0x10000000`.
pub fn extract_rp2040_image(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.len() >= 512
        && raw.len() % 512 == 0
        && u32::from_le_bytes(raw[0..4].try_into().unwrap()) == UF2_MAGIC0
        && u32::from_le_bytes(raw[4..8].try_into().unwrap()) == UF2_MAGIC1
    {
        let mut min_addr = u32::MAX;
        let mut max_end = 0u32;
        let mut blocks: Vec<(u32, &[u8])> = Vec::new();
        for blk in raw.chunks_exact(512) {
            let m0 = u32::from_le_bytes(blk[0..4].try_into().unwrap());
            let m1 = u32::from_le_bytes(blk[4..8].try_into().unwrap());
            let mend = u32::from_le_bytes(blk[508..512].try_into().unwrap());
            if m0 != UF2_MAGIC0 || m1 != UF2_MAGIC1 || mend != UF2_MAGIC_END {
                return Err("Corrupt UF2 block magic".into());
            }
            let target = u32::from_le_bytes(blk[12..16].try_into().unwrap());
            let size = u32::from_le_bytes(blk[16..20].try_into().unwrap()) as usize;
            if size == 0 || size > 476 {
                continue;
            }
            if target < XIP_BASE {
                continue;
            }
            let Some(end) = target.checked_add(size as u32) else {
                return Err("UF2 block address overflow".into());
            };
            if (end - XIP_BASE) as usize > OTA_MAX_SIZE {
                return Err(format!("UF2 block exceeds max OTA size {}", OTA_MAX_SIZE));
            }
            min_addr = min_addr.min(target);
            max_end = max_end.max(end);
            blocks.push((target, &blk[32..32 + size]));
        }
        if blocks.is_empty() || min_addr != XIP_BASE {
            return Err("UF2 does not start at RP2040 flash base 0x10000000".into());
        }
        let total = (max_end - XIP_BASE) as usize;
        if total == 0 || total > OTA_MAX_SIZE {
            return Err(format!("UF2 image size {} exceeds max {}", total, OTA_MAX_SIZE));
        }
        let mut img = vec![0xFFu8; total];
        for (addr, data) in blocks {
            let off = (addr - XIP_BASE) as usize;
            img[off..off + data.len()].copy_from_slice(data);
        }
        Ok(img)
    } else if !raw.is_empty() && raw.len() <= OTA_MAX_SIZE {
        Ok(raw.to_vec())
    } else {
        Err("Invalid firmware file (empty or > 896 KB)".into())
    }
}

async fn send_and_wait_ack(
    sock: &UdpSocket,
    target: SocketAddr,
    pkt: &[u8],
    expected_cmd: u8,
    expected_val: Option<u32>,
    timeout_ms: u64,
    retries: usize,
) -> Result<u32, String> {
    let mut rx = [0u8; 64];
    for _ in 0..retries {
        sock.send_to(pkt, target)
            .await
            .map_err(|e| format!("UDP send failed: {}", e))?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            match tokio::time::timeout(rem, sock.recv_from(&mut rx)).await {
                Ok(Ok((n, src_addr))) => {
                    if src_addr.ip() != target.ip() {
                        continue;
                    }
                    if n >= 12 && &rx[0..4] == OTA_MAGIC && rx[4] == (expected_cmd | OTA_CMD_ACK_MASK) {
                        let ok = rx[5];
                        let val = u32::from_le_bytes(rx[8..12].try_into().unwrap());
                        if ok == 0 {
                            return Err(format!("Pico rejected OTA command {} (val={:#x})", expected_cmd, val));
                        }
                        if expected_val.is_some() && expected_val != Some(val) {
                            continue;
                        }
                        return Ok(val);
                    }
                }
                _ => break,
            }
        }
    }
    Err(format!("Timeout waiting for OTA ACK (cmd={})", expected_cmd))
}

pub async fn push_ota_image(ip: &str, raw_firmware: &[u8]) -> Result<OtaResult, String> {
    let start = Instant::now();
    let img = extract_rp2040_image(raw_firmware)?;
    let total = img.len();
    let crc = crc32_ieee(&img);
    let target: SocketAddr = format!("{}:{}", ip, OTA_UDP_PORT)
        .parse()
        .map_err(|e| format!("Bad Pico IP {}: {}", ip, e))?;

    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Bind OTA UDP socket failed: {}", e))?;

    // 1. BEGIN (erases staging slot B at 0x10100000)
    let mut begin = Vec::with_capacity(16);
    begin.extend_from_slice(OTA_MAGIC);
    begin.push(OTA_CMD_BEGIN);
    begin.push(0);
    begin.extend_from_slice(&0u16.to_le_bytes());
    begin.extend_from_slice(&(total as u32).to_le_bytes());
    begin.extend_from_slice(&crc.to_le_bytes());
    send_and_wait_ack(&sock, target, &begin, OTA_CMD_BEGIN, None, 1500, 4).await?;

    // 2. DATA chunks (512 bytes = 2 flash pages, safe under MTU 1500)
    let mut off = 0usize;
    while off < total {
        let end = (off + 512).min(total);
        let chunk = &img[off..end];
        let mut pkt = Vec::with_capacity(12 + chunk.len());
        pkt.extend_from_slice(OTA_MAGIC);
        pkt.push(OTA_CMD_DATA);
        pkt.push(0);
        pkt.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
        pkt.extend_from_slice(&(off as u32).to_le_bytes());
        pkt.extend_from_slice(chunk);
        send_and_wait_ack(&sock, target, &pkt, OTA_CMD_DATA, Some(off as u32), 600, 5).await?;
        off = end;
    }

    // 3. COMMIT (verifies full CRC32 in Slot B, then copies to Slot A and reboots)
    let mut commit = Vec::with_capacity(8);
    commit.extend_from_slice(OTA_MAGIC);
    commit.push(OTA_CMD_COMMIT);
    commit.push(0);
    commit.extend_from_slice(&0u16.to_le_bytes());
    let actual_crc = send_and_wait_ack(&sock, target, &commit, OTA_CMD_COMMIT, None, 1500, 3).await?;

    Ok(OtaResult {
        ok: true,
        ip: ip.to_string(),
        bytes: total,
        crc32: format!("{:08x}", actual_crc),
        duration_ms: start.elapsed().as_millis() as u64,
        message: "OTA verified & committed — Pico rebooting into new firmware".into(),
    })
}

/// Pushes runtime `pins` (1..=22) and `leds_per_pin` (1..=400, total <= 8800) to a Pico over UDP 4050
/// without recompiling or reflashing firmware (persisted in Pico flash sector 0x1F0000).
pub async fn push_pico_config(ip: &str, pins: u8, leds_per_pin: u16) -> Result<(), String> {
    if pins == 0 || pins > 22 || leds_per_pin == 0 || leds_per_pin > 400 || (pins as usize * leds_per_pin as usize) > 8800 {
        return Err("Invalid config (pins 1..22, leds_per_pin 1..400, total <= 8800)".into());
    }
    let target: SocketAddr = format!("{}:{}", ip, OTA_UDP_PORT)
        .parse()
        .map_err(|e| format!("Bad Pico IP {}: {}", ip, e))?;
    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Bind UDP socket failed: {}", e))?;

    let mut pkt = [0u8; 8];
    pkt[0..4].copy_from_slice(OTA_MAGIC);
    pkt[4] = OTA_CMD_CFG;
    pkt[5] = pins;
    pkt[6..8].copy_from_slice(&leds_per_pin.to_le_bytes());

    let expected = ((pins as u32) << 16) | (leds_per_pin as u32);
    send_and_wait_ack(&sock, target, &pkt, OTA_CMD_CFG, Some(expected), 800, 4).await?;
    Ok(())
}

/// Pushes per-GPIO variable LED lengths (up to 22 entries, 0..=400 each, sum <= 8800)
/// to a Pico over UDP 4050 (persisted in Pico flash sector 0x1F0000 as HFR2).
/// Returns `(max_leds_per_pin, total_leds)`.
pub async fn push_pico_pin_lengths(ip: &str, lengths: &[u16]) -> Result<(u16, u16), String> {
    if lengths.is_empty() || lengths.len() > 22 {
        return Err("lengths must contain 1..=22 entries".into());
    }
    let mut total: usize = 0;
    let mut max_l: u16 = 0;
    for &l in lengths {
        if l > 400 {
            return Err(format!("pin length {} exceeds max 400", l));
        }
        total += l as usize;
        if l > max_l {
            max_l = l;
        }
    }
    if total == 0 || total > 8800 {
        return Err(format!("total LEDs {} must be 1..=8800", total));
    }

    let target: SocketAddr = format!("{}:{}", ip, OTA_UDP_PORT)
        .parse()
        .map_err(|e| format!("Bad Pico IP {}: {}", ip, e))?;
    let sock = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Bind UDP socket failed: {}", e))?;

    let mut pkt = Vec::with_capacity(8 + lengths.len() * 2);
    pkt.extend_from_slice(OTA_MAGIC);
    pkt.push(OTA_CMD_PIN_CFG);
    pkt.push(lengths.len() as u8);
    pkt.extend_from_slice(&0u16.to_le_bytes());
    for &l in lengths {
        pkt.extend_from_slice(&l.to_le_bytes());
    }

    let expected = ((max_l as u32) << 16) | (total as u32);
    send_and_wait_ack(&sock, target, &pkt, OTA_CMD_PIN_CFG, Some(expected), 800, 4).await?;
    Ok((max_l, total as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_uf2_and_matches_crc32() {
        let payload = [0xAAu8; 256];
        let mut uf2 = vec![0u8; 512];
        uf2[0..4].copy_from_slice(&UF2_MAGIC0.to_le_bytes());
        uf2[4..8].copy_from_slice(&UF2_MAGIC1.to_le_bytes());
        uf2[12..16].copy_from_slice(&XIP_BASE.to_le_bytes());
        uf2[16..20].copy_from_slice(&256u32.to_le_bytes());
        uf2[32..32 + 256].copy_from_slice(&payload);
        uf2[508..512].copy_from_slice(&UF2_MAGIC_END.to_le_bytes());

        let img = extract_rp2040_image(&uf2).unwrap();
        assert_eq!(img.len(), 256);
        assert_eq!(&img[..], &payload[..]);
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }
}
