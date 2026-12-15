use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
pub const LOCAL: [u8; 4] = [10, 77, 246, 2];
pub const GW: [u8; 4] = [10, 77, 246, 1];
static ACTIVE_LOCAL: AtomicU32 = AtomicU32::new(u32::from_be_bytes(LOCAL));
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
        if p.len() < 28
            || p[0] >> 4 != 4
            || p.len() != u16::from_be_bytes([p[2], p[3]]) as usize
            || p[6] & 0x3f != 0
            || p[7] != 0
        {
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
            if p[i] == 2 && len == 4 && u16::from_be_bytes([p[i + 2], p[i + 3]]) > 1300 {
                p[i + 2..i + 4].copy_from_slice(&1300u16.to_be_bytes());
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
