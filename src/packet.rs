use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
pub const LOCAL: [u8; 4] = [10, 77, 246, 2];
pub const GW: [u8; 4] = [10, 77, 246, 1];
pub const TUNNEL_MTU: usize = 1320;
static ACTIVE_LOCAL: AtomicU32 = AtomicU32::new(u32::from_be_bytes(LOCAL));
static FRAG_ID: AtomicU16 = AtomicU16::new(1);
pub fn local_ip() -> [u8; 4] {
    ACTIVE_LOCAL.load(Relaxed).to_be_bytes()
}
pub fn set_local_ip(ip: [u8; 4]) {
    ACTIVE_LOCAL.store(u32::from_be_bytes(ip), Relaxed);
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct Flow {
    pub local: [u8; 4],
    pub remote: [u8; 4],
    pub port: u16,
    pub peer: u16,
    pub proto: u8,
}
impl Flow {
    pub fn from(p: &[u8], out: bool) -> Option<Self> {
        if p.len() < 28 || p[0] >> 4 != 4 || p[6] & 0x3f != 0 || p[7] != 0 {
            return None;
        }
        let total = u16::from_be_bytes([p[2], p[3]]) as usize;
        // Windows LSOv2 can hand outbound TCP super-packets with ip.TotalLength == 0.
        if total != p.len() && !(out && p[9] == 6 && total == 0) {
            return None;
        }
        let n = (p[0] as usize & 15) * 4;
        if n < 20 || !matches!(p[9], 6 | 17) || p.len() < n + if p[9] == 6 { 20 } else { 8 } {
            return None;
        }
        if p[9] == 6
            && (!(5..=15).contains(&(p[n + 12] >> 4))
                || n + (p[n + 12] >> 4) as usize * 4 > p.len())
        {
            return None;
        }
        if p[9] == 17 && u16::from_be_bytes([p[n + 4], p[n + 5]]) as usize != p.len() - n {
            return None;
        }
        let (a, b, i, j) = if out {
            (12, 16, n, n + 2)
        } else {
            (16, 12, n + 2, n)
        };
        Some(Self {
            local: p[a..a + 4].try_into().ok()?,
            remote: p[b..b + 4].try_into().ok()?,
            port: u16::from_be_bytes([p[i], p[i + 1]]),
            peer: u16::from_be_bytes([p[j], p[j + 1]]),
            proto: p[9],
        })
    }
    pub fn translated(mut self) -> Self {
        self.local = local_ip();
        self
    }
    pub fn public(self) -> bool {
        let [a, b, c, _] = self.remote;
        !matches!(a, 0 | 10 | 127 | 224..=255)
            && !matches!(
                (a, b),
                (100, 64..=127) | (169, 254) | (172, 16..=31) | (192, 168) | (198, 18..=19)
            )
            && !(a == 192 && b == 0 && c == 0)
            && self.remote != crate::servers::default_ip().octets()
    }
}
pub fn sum(buf: &[u8], mut acc: u32) -> u16 {
    let mut parts = buf.chunks_exact(2);
    for b in &mut parts {
        acc += u16::from_be_bytes([b[0], b[1]]) as u32;
    }
    if let Some(b) = parts.remainder().first() {
        acc += (*b as u32) << 8;
    }
    while acc > 65535 {
        acc = (acc >> 16) + (acc & 65535)
    }
    !(acc as u16)
}
pub fn fix(p: &mut [u8]) {
    let n = (p[0] & 15) as usize * 4;
    p[10..12].fill(0);
    let ip = sum(&p[..n], 0);
    p[10..12].copy_from_slice(&ip.to_be_bytes());
    let offset = n + match p[9] {
        17 => 6,
        6 => 16,
        1 => 2,
        _ => return,
    };
    p[offset..offset + 2].fill(0);
    let extra = if p[9] == 1 {
        0
    } else {
        (!sum(&p[12..20], 0)) as u32 + p[9] as u32 + (p.len() - n) as u32
    };
    let mut chk = sum(&p[n..], extra);
    if chk == 0 && p[9] == 17 {
        chk = 65535;
    }
    p[offset..offset + 2].copy_from_slice(&chk.to_be_bytes());
}
pub fn rewrite(p: &mut [u8], out: bool, address: [u8; 4]) {
    let a = if out { 12 } else { 16 };
    p[a..a + 4].copy_from_slice(&address);
    let n = (p[0] & 15) as usize * 4;
    if p[9] == 6 && p[n + 13] & 2 != 0 {
        let end = n + (p[n + 12] >> 4) as usize * 4;
        let mut i = n + 20;
        while i < end {
            if p[i] == 0 {
                break;
            }
            if p[i] == 1 {
                i += 1;
                continue;
            }
            if i + 2 > end {
                break;
            }
            let len = p[i + 1] as usize;
            if len < 2 || i + len > end {
                break;
            }
            if p[i] == 2 && len == 4 && u16::from_be_bytes([p[i + 2], p[i + 3]]) > 1260 {
                p[i + 2..i + 4].copy_from_slice(&1260u16.to_be_bytes());
            }
            i += len;
        }
    }
    fix(p);
}
pub fn icmp_echo(dst: [u8; 4], tag: u32) -> [u8; 36] {
    let mut p = [0u8; 36];
    p[0] = 0x45;
    p[3] = 36;
    p[8] = 64;
    p[9] = 1;
    p[20] = 8;
    p[12..16].copy_from_slice(&local_ip());
    p[16..20].copy_from_slice(&dst);
    p[24..28].copy_from_slice(&tag.to_be_bytes());
    p[28..].copy_from_slice(b"RobRoute");
    fix(&mut p);
    p
}
pub fn probe(tag: u32) -> [u8; 36] {
    icmp_echo(GW, tag)
}
/// Builds an inbound ICMPv4 Destination Unreachable reply (RFC 792) for a dropped outbound packet
/// so local sockets fail immediately instead of waiting several seconds for timeout.
pub fn unreachable(orig: &[u8], code: u8) -> Option<([u8; 96], usize)> {
    if orig.len() < 28 || orig[0] >> 4 != 4 {
        return None;
    }
    let ihl = (orig[0] as usize & 15) * 4;
    if ihl < 20 || orig.len() < ihl + 8 {
        return None;
    }
    let quote = ihl + 8;
    let total = 20 + 8 + quote;
    if total > 96 {
        return None;
    }
    let mut p = [0u8; 96];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&(total as u16).to_be_bytes());
    p[8] = 64;
    p[9] = 1;
    p[12..16].copy_from_slice(&orig[16..20]);
    p[16..20].copy_from_slice(&orig[12..16]);
    p[20] = 3; // Destination Unreachable
    p[21] = code; // 1 = Host Unreachable, 3 = Port Unreachable
    p[28..total].copy_from_slice(&orig[..quote]);
    fix(&mut p[..total]);
    Some((p, total))
}
/// Builds an inbound ICMPv4 Fragmentation Needed (Type 3, Code 4, RFC 1191) with Next-Hop MTU
/// so Chromium QUIC / WebRTC immediately learns the tunnel MTU (1320) without blackholing.
pub fn frag_needed(orig: &[u8], mtu: u16) -> Option<([u8; 96], usize)> {
    let (mut p, total) = unreachable(orig, 4)?;
    p[26..28].copy_from_slice(&mtu.to_be_bytes());
    fix(&mut p[..total]);
    Some((p, total))
}
/// Rewrites and dispatches an outbound IPv4 TCP/UDP packet safely under `mtu` (handling Windows
/// Ethernet LSOv2 TCP super-packets, DF=1 UDP PMTUD feedback, and DF=0 UDP IPv4 fragmentation).
/// Returns `(sent_packets, dropped_packets)`.
pub fn dispatch_outbound(
    p: &mut [u8],
    local: [u8; 4],
    mtu: usize,
    mut send_tun: impl FnMut(&mut [u8]) -> bool,
    mut send_icmp: impl FnMut(&[u8]),
) -> (u64, u64) {
    let total = u16::from_be_bytes([p[2], p[3]]) as usize;
    if p.len() <= mtu && total == p.len() {
        if p[4] == 0 && p[5] == 0 {
            let mut id = FRAG_ID.fetch_add(1, Relaxed);
            if id == 0 {
                id = FRAG_ID.fetch_add(1, Relaxed).max(1);
            }
            p[4..6].copy_from_slice(&id.to_be_bytes());
        }
        rewrite(p, true, local);
        return if send_tun(p) { (1, 0) } else { (0, 1) };
    }
    let ihl = (p[0] as usize & 15) * 4;
    if p[9] == 6 {
        let thl = (p[ihl + 12] >> 4) as usize * 4;
        let hdr = ihl + thl;
        if hdr >= p.len() || hdr >= mtu || mtu > 1500 {
            let plen = p.len();
            p[2..4].copy_from_slice(&(plen as u16).to_be_bytes());
            if p[4] == 0 && p[5] == 0 {
            let mut id = FRAG_ID.fetch_add(1, Relaxed);
            if id == 0 {
                id = FRAG_ID.fetch_add(1, Relaxed).max(1);
            }
            p[4..6].copy_from_slice(&id.to_be_bytes());
        }
        rewrite(p, true, local);
            return if send_tun(p) { (1, 0) } else { (0, 1) };
        }
        let max_chunk = mtu - hdr;
        let base_seq = u32::from_be_bytes([p[ihl + 4], p[ihl + 5], p[ihl + 6], p[ihl + 7]]);
        let base_id = u16::from_be_bytes([p[4], p[5]]);
        let orig_flags = p[ihl + 13];
        let payload = &p[hdr..];
        let mut seg = [0u8; 1500];
        let mut sent = 0u64;
        let mut dropped = 0u64;
        let mut offset = 0usize;
        let mut idx = 0u16;
        while offset < payload.len() {
            let end = (offset + max_chunk).min(payload.len());
            let clen = end - offset;
            let slen = hdr + clen;
            seg[..hdr].copy_from_slice(&p[..hdr]);
            seg[hdr..slen].copy_from_slice(&payload[offset..end]);
            seg[2..4].copy_from_slice(&(slen as u16).to_be_bytes());
            seg[4..6].copy_from_slice(&base_id.wrapping_add(idx).to_be_bytes());
            seg[ihl + 4..ihl + 8]
                .copy_from_slice(&base_seq.wrapping_add(offset as u32).to_be_bytes());
            let mut flags = orig_flags;
            if idx > 0 {
                flags &= !0x82; // clear CWR & SYN on non-first segments
            }
            if end < payload.len() {
                flags &= !0x09; // clear FIN & PSH on non-final segments
            }
            seg[ihl + 13] = flags;
            rewrite(&mut seg[..slen], true, local);
            if send_tun(&mut seg[..slen]) {
                sent += 1;
            } else {
                dropped += 1;
            }
            offset = end;
            idx = idx.wrapping_add(1);
        }
        return (sent, dropped);
    }
    if p[9] == 17 && p.len() > mtu {
        if p[6] & 0x40 != 0 {
            if let Some((reply, rlen)) = frag_needed(p, mtu as u16) {
                send_icmp(&reply[..rlen]);
            }
            return (0, 0);
        }
        if mtu <= ihl + 8 || mtu > 1500 {
            return (0, 1);
        }
        if p[4] == 0 && p[5] == 0 {
            let mut id = FRAG_ID.fetch_add(1, Relaxed);
            if id == 0 {
                id = FRAG_ID.fetch_add(1, Relaxed).max(1);
            }
            p[4..6].copy_from_slice(&id.to_be_bytes());
        }
        rewrite(p, true, local);
        let max_frag = (mtu - ihl) & !7;
        let data = &p[ihl..];
        let mut seg = [0u8; 1500];
        let mut sent = 0u64;
        let mut dropped = 0u64;
        let mut off = 0usize;
        while off < data.len() {
            let end = (off + max_frag).min(data.len());
            let clen = end - off;
            let slen = ihl + clen;
            seg[..ihl].copy_from_slice(&p[..ihl]);
            seg[ihl..slen].copy_from_slice(&data[off..end]);
            seg[2..4].copy_from_slice(&(slen as u16).to_be_bytes());
            let mut flags_off = (off / 8) as u16;
            if end < data.len() {
                flags_off |= 0x2000; // More Fragments
            }
            seg[6..8].copy_from_slice(&flags_off.to_be_bytes());
            seg[10..12].fill(0);
            let ip_chk = sum(&seg[..ihl], 0);
            seg[10..12].copy_from_slice(&ip_chk.to_be_bytes());
            if send_tun(&mut seg[..slen]) {
                sent += 1;
            } else {
                dropped += 1;
            }
            off = end;
        }
        return (sent, dropped);
    }
    rewrite(p, true, local);
    if send_tun(p) { (1, 0) } else { (0, 1) }
}
