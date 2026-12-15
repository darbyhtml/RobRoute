//! Authenticated QUIC-like anti-DPI obfuscation + bidirectional Packet Redundancy (Cloak v4).
//! Uses secret per-VPS cloak_psk (delivered only after activation), 8-byte SipHash-2-4 MAC,
//! fast userspace xoshiro256++ PRNG, and single-pass ChaCha8 block 0 decryption.
//! Matches server/robroute-cloak.c v4 bit-for-bit.
use rand_core::{OsRng, RngCore};
use std::sync::Mutex;

pub struct Cloak {
    enc_key: [u8; 32],
    mac_key: [u8; 16],
    rng: Mutex<Xoshiro256>,
}

struct Xoshiro256([u64; 4]);

impl Xoshiro256 {
    fn from_os() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let mut s = [0u64; 4];
        for i in 0..4 {
            s[i] = u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
        }
        if s == [0; 4] {
            s[0] = 0x9e37_79b9_7f4a_7c15;
        }
        Self(s)
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let s = &mut self.0;
        let res = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        res
    }

    fn fill(&mut self, dst: &mut [u8]) {
        let mut i = 0;
        while i + 8 <= dst.len() {
            dst[i..i + 8].copy_from_slice(&self.next_u64().to_le_bytes());
            i += 8;
        }
        if i < dst.len() {
            let mut r = self.next_u64();
            while i < dst.len() {
                dst[i] = (r & 0xff) as u8;
                r >>= 8;
                i += 1;
            }
        }
    }
}

/// 1024-packet sliding-window bitset deduplicator (128 bytes) + out-of-order recovery counter.
#[derive(Default)]
pub struct DedupWindow {
    max_seq: u32,
    bits: [u64; 16],
    init: bool,
    rescued: u64,
    dups: u64,
}

impl DedupWindow {
    pub fn rescued(&self) -> u64 {
        self.rescued
    }

    pub fn accept(&mut self, seq: u32) -> bool {
        if !self.init {
            self.init = true;
            self.max_seq = seq;
            self.bits = [0; 16];
            self.set_bit(seq);
            return true;
        }
        let diff = seq.wrapping_sub(self.max_seq) as i32;
        if diff > 65536 || diff < -65536 {
            self.max_seq = seq;
            self.bits = [0; 16];
            self.set_bit(seq);
            return true;
        }
        if diff <= -1024 {
            // Stale packet outside the 1024-packet window: drop without resetting max_seq backwards.
            self.dups = self.dups.saturating_add(1);
            return false;
        }
        if diff > 0 {
            if diff >= 1024 {
                self.bits = [0; 16];
            } else {
                for step in 1..=diff {
                    let s = self.max_seq.wrapping_add(step as u32);
                    let idx = (s & 1023) as usize;
                    self.bits[idx >> 6] &= !(1u64 << (idx & 63));
                }
            }
            self.max_seq = seq;
            self.set_bit(seq);
            return true;
        }
        let idx = (seq & 1023) as usize;
        let mask = 1u64 << (idx & 63);
        if self.bits[idx >> 6] & mask != 0 {
            self.dups = self.dups.saturating_add(1);
            return false;
        }
        self.bits[idx >> 6] |= mask;
        if diff < 0 {
            self.rescued = self.rescued.saturating_add(1);
        }
        true
    }

    #[inline]
    fn set_bit(&mut self, seq: u32) {
        let idx = (seq & 1023) as usize;
        self.bits[idx >> 6] |= 1u64 << (idx & 63);
    }
}

#[inline]
fn sipround(v0: &mut u64, v1: &mut u64, v2: &mut u64, v3: &mut u64) {
    *v0 = v0.wrapping_add(*v1);
    *v1 = v1.rotate_left(13);
    *v1 ^= *v0;
    *v0 = v0.rotate_left(32);
    *v2 = v2.wrapping_add(*v3);
    *v3 = v3.rotate_left(16);
    *v3 ^= *v2;
    *v0 = v0.wrapping_add(*v3);
    *v3 = v3.rotate_left(21);
    *v3 ^= *v0;
    *v2 = v2.wrapping_add(*v1);
    *v1 = v1.rotate_left(17);
    *v1 ^= *v2;
    *v2 = v2.rotate_left(32);
}

fn siphash24(key16: &[u8; 16], data: &[u8]) -> u64 {
    let k0 = u64::from_le_bytes(key16[0..8].try_into().unwrap());
    let k1 = u64::from_le_bytes(key16[8..16].try_into().unwrap());
    let mut v0 = 0x736f_6d65_7073_6575u64 ^ k0;
    let mut v1 = 0x646f_7261_6e64_6f6du64 ^ k1;
    let mut v2 = 0x6c79_6765_6e65_7261u64 ^ k0;
    let mut v3 = 0x7465_6462_7974_6573u64 ^ k1;
    let full = data.len() & !7;
    for chunk in data[..full].chunks_exact(8) {
        let m = u64::from_le_bytes(chunk.try_into().unwrap());
        v3 ^= m;
        sipround(&mut v0, &mut v1, &mut v2, &mut v3);
        sipround(&mut v0, &mut v1, &mut v2, &mut v3);
        v0 ^= m;
    }
    let rem = &data[full..];
    let mut b = ((data.len() & 0xff) as u64) << 56;
    for (i, &byte) in rem.iter().enumerate() {
        b |= (byte as u64) << (i * 8);
    }
    v3 ^= b;
    sipround(&mut v0, &mut v1, &mut v2, &mut v3);
    sipround(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^= b;
    v2 ^= 0xff;
    for _ in 0..4 {
        sipround(&mut v0, &mut v1, &mut v2, &mut v3);
    }
    v0 ^ v1 ^ v2 ^ v3
}

#[inline]
fn qr(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(16);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(12);
    x[a] = x[a].wrapping_add(x[b]);
    x[d] ^= x[a];
    x[d] = x[d].rotate_left(8);
    x[c] = x[c].wrapping_add(x[d]);
    x[b] ^= x[c];
    x[b] = x[b].rotate_left(7);
}

fn chacha8_block(key: &[u8; 32], nonce: &[u8], ctr: u32) -> [u8; 64] {
    let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let s = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        le(&key[0..4]),
        le(&key[4..8]),
        le(&key[8..12]),
        le(&key[12..16]),
        le(&key[16..20]),
        le(&key[20..24]),
        le(&key[24..28]),
        le(&key[28..32]),
        ctr,
        0,
        le(&nonce[0..4]),
        le(&nonce[4..8]),
    ];
    let mut x = s;
    for _ in 0..4 {
        qr(&mut x, 0, 4, 8, 12);
        qr(&mut x, 1, 5, 9, 13);
        qr(&mut x, 2, 6, 10, 14);
        qr(&mut x, 3, 7, 11, 15);
        qr(&mut x, 0, 5, 10, 15);
        qr(&mut x, 1, 6, 11, 12);
        qr(&mut x, 2, 7, 8, 13);
        qr(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[i * 4..i * 4 + 4].copy_from_slice(&x[i].wrapping_add(s[i]).to_le_bytes());
    }
    out
}

fn chacha8_xor_from(key: &[u8; 32], nonce: &[u8], mut ctr: u32, data: &mut [u8]) {
    for chunk in data.chunks_mut(64) {
        let block = chacha8_block(key, nonce, ctr);
        ctr = ctr.wrapping_add(1);
        for (d, k) in chunk.iter_mut().zip(block.iter()) {
            *d ^= *k;
        }
    }
}

fn valid_wg(p: &[u8]) -> bool {
    p.len() >= 32 && (1..=4).contains(&p[0]) && p[1] == 0 && p[2] == 0 && p[3] == 0
}

impl Cloak {
    pub fn from_psk(enc_key: [u8; 32]) -> Self {
        let blk = chacha8_block(&enc_key, b"RRMACv4!", 0xffff_ffff);
        let mac_key: [u8; 16] = blk[0..16].try_into().unwrap();
        Self {
            enc_key,
            mac_key,
            rng: Mutex::new(Xoshiro256::from_os()),
        }
    }

    pub fn wrap_v4<'a>(
        &self,
        wg: &[u8],
        seq: u32,
        want_dup: bool,
        out: &'a mut [u8],
    ) -> Option<&'a [u8]> {
        if wg.len() < 32 || wg.len() > 1500 || wg.len() + 128 > out.len() {
            return None;
        }
        let mut rnd = [0u8; 74];
        self.rng.lock().unwrap().fill(&mut rnd);
        const HDR: usize = 23;
        let mut pad = if wg.len() <= 160 {
            16 + (rnd[0] as usize % 48)
        } else {
            rnd[0] as usize % 12
        };
        if HDR + wg.len() + pad > 1392 {
            pad = 1392usize.saturating_sub(HDR + wg.len());
        }
        let total = HDR + wg.len() + pad;
        if total > out.len() {
            return None;
        }
        out[0] = 0x40 | (rnd[1] & 0x3f);
        out[1..9].copy_from_slice(&rnd[2..10]);
        out[9..17].fill(0);
        let mut meta = (wg.len() as u16 & 0x0fff) | 0x8000;
        if want_dup {
            meta |= 0x4000;
        }
        out[17..19].copy_from_slice(&meta.to_be_bytes());
        out[19..23].copy_from_slice(&seq.to_be_bytes());
        out[HDR..HDR + wg.len()].copy_from_slice(wg);
        if pad > 0 {
            out[HDR + wg.len()..HDR + wg.len() + pad].copy_from_slice(&rnd[10..10 + pad]);
        }
        let nonce: [u8; 8] = rnd[2..10].try_into().unwrap();
        chacha8_xor_from(&self.enc_key, &nonce, 0, &mut out[17..HDR + wg.len()]);
        let tag = siphash24(&self.mac_key, &out[..total]);
        out[9..17].copy_from_slice(&tag.to_le_bytes());
        Some(&out[..total])
    }

    pub fn unwrap_v4<'a>(&self, buf: &'a mut [u8], dedup: &mut DedupWindow) -> Option<&'a [u8]> {
        if buf.len() < 55 || buf.len() > 2048 || (buf[0] & 0xc0) != 0x40 {
            return None;
        }
        let got_tag = u64::from_le_bytes(buf[9..17].try_into().ok()?);
        buf[9..17].fill(0);
        let exp_tag = siphash24(&self.mac_key, buf);
        if got_tag != exp_tag {
            return None;
        }
        let nonce: [u8; 8] = buf[1..9].try_into().ok()?;
        let b0 = chacha8_block(&self.enc_key, &nonce, 0);
        let meta = u16::from_be_bytes([buf[17] ^ b0[0], buf[18] ^ b0[1]]);
        if (meta & 0x8000) == 0 {
            return None;
        }
        let wg_len = (meta & 0x0fff) as usize;
        const HDR: usize = 23;
        if wg_len < 32 || HDR + wg_len > buf.len() || buf.len() - (HDR + wg_len) > 96 {
            return None;
        }
        let enc_len = 6 + wg_len;
        let first = enc_len.min(64);
        for i in 0..first {
            buf[17 + i] ^= b0[i];
        }
        // Validate WG header (bytes 23..27 are inside block 0) & deduplicate BEFORE decrypting blocks 1..N!
        if !valid_wg(&buf[HDR..HDR + wg_len]) {
            return None;
        }
        let seq = u32::from_be_bytes([buf[19], buf[20], buf[21], buf[22]]);
        if !dedup.accept(seq) {
            return None;
        }
        if enc_len > 64 {
            chacha8_xor_from(&self.enc_key, &nonce, 1, &mut buf[17 + 64..17 + enc_len]);
        }
        Some(&buf[HDR..HDR + wg_len])
    }

    pub fn decoy(out: &mut [u8]) -> &[u8] {
        let mut r = [0u8; 2];
        OsRng.fill_bytes(&mut r);
        let len = (64 + (r[0] as usize % 116)).min(out.len());
        OsRng.fill_bytes(&mut out[..len]);
        out[0] = 0xc0 | (r[1] & 0x0f);
        &out[..len]
    }
}

#[test]
fn cloak_v4_mac_auth_dedup_and_recovery() {
    let psk = [0x42u8; 32];
    let cloak = Cloak::from_psk(psk);
    let mut wg = vec![0u8; 148];
    wg[0] = 4;
    for (i, b) in wg[4..].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37);
    }
    let mut w1 = vec![0u8; 512];
    let mut w2 = vec![0u8; 512];
    let copy1 = cloak.wrap_v4(&wg, 100, true, &mut w1).unwrap().to_vec();
    let copy2 = cloak.wrap_v4(&wg, 100, true, &mut w2).unwrap().to_vec();
    assert_eq!(copy1[0] & 0xc0, 0x40);
    assert_ne!(&copy1[1..9], &copy2[1..9]);
    assert_ne!(&copy1[9..17], &copy2[9..17]);

    // Flipping any byte must fail MAC verification before touching dedup.
    let mut tampered = copy1.clone();
    tampered[25] ^= 1;
    let mut dedup = DedupWindow::default();
    assert!(cloak.unwrap_v4(&mut tampered, &mut dedup).is_none());

    // Valid copy 1 accepted; copy 2 deduplicated.
    let mut rx1 = copy1.clone();
    assert_eq!(cloak.unwrap_v4(&mut rx1, &mut dedup).unwrap(), wg.as_slice());
    let mut rx2 = copy2;
    assert!(cloak.unwrap_v4(&mut rx2, &mut dedup).is_none());

    // Out-of-order recovery (101 copy1 lost, 102 arrives, 101 copy2 recovers!)
    assert_eq!(dedup.rescued(), 0);
    let mut p102 = cloak.wrap_v4(&wg, 102, true, &mut w1).unwrap().to_vec();
    assert!(cloak.unwrap_v4(&mut p102, &mut dedup).is_some());
    let mut p101 = cloak.wrap_v4(&wg, 101, true, &mut w2).unwrap().to_vec();
    assert_eq!(cloak.unwrap_v4(&mut p101, &mut dedup).unwrap(), wg.as_slice());
    assert_eq!(dedup.rescued(), 1);

    // Zero-fragmentation cap: a 1360-byte WireGuard packet stays <= 1392B UDP payload (<= 1420B outer IP).
    let mut big_wg = vec![0u8; 1360];
    big_wg[0] = 4;
    let mut wbig = vec![0u8; 2048];
    let wrapped_big = cloak.wrap_v4(&big_wg, 103, false, &mut wbig).unwrap();
    assert!(wrapped_big.len() <= 1392, "outer payload too large: {}", wrapped_big.len());

    // Stale packet >1024 behind must be dropped WITHOUT resetting max_seq backwards.
    let mut dw = DedupWindow::default();
    assert!(dw.accept(5000));
    assert!(!dw.accept(3000)); // diff = -2000 -> drop!
    assert!(!dw.accept(5000)); // 5000 still tracked as seen!
    assert!(dw.accept(5001));

    // Large 1200B game snapshot: duplicate rejected via block-0 fast path without corruption.
    let mut big_snap = vec![0u8; 1200];
    big_snap[0] = 4;
    for (i, b) in big_snap[4..].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(19).wrapping_add(7);
    }
    let mut wb1 = vec![0u8; 2048];
    let mut wb2 = vec![0u8; 2048];
    let mut s1 = cloak.wrap_v4(&big_snap, 200, true, &mut wb1).unwrap().to_vec();
    let mut s2 = cloak.wrap_v4(&big_snap, 200, true, &mut wb2).unwrap().to_vec();
    assert!(s1.len() <= 1392);
    assert_eq!(cloak.unwrap_v4(&mut s1, &mut dedup).unwrap(), big_snap.as_slice());
    assert!(cloak.unwrap_v4(&mut s2, &mut dedup).is_none());

    // Wrong PSK rejected cleanly.
    let other = Cloak::from_psk([0x99u8; 32]);
    let mut rx_bad = copy1;
    assert!(other.unwrap_v4(&mut rx_bad, &mut DedupWindow::default()).is_none());
}
