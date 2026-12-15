//! Small bounded cache for fragmented IPv4 replies received through WireGuard.
use std::{collections::HashMap, time::Instant};
#[derive(Default)]
pub struct Fragments(HashMap<([u8; 4], u8, u16), Assembly>);
struct Assembly {
    created: Instant,
    pieces: Vec<(usize, Vec<u8>)>,
    end: Option<usize>,
    header: Option<[u8; 20]>,
}
impl Fragments {
    pub fn push(&mut self, p: &[u8]) -> Option<Vec<u8>> {
        if p.len() <= 20
            || p[0] != 0x45
            || p[16..20] != crate::packet::local_ip()
            || !matches!(p[9], 6 | 17)
            || p.len() != u16::from_be_bytes([p[2], p[3]]) as usize
        {
            return None;
        }
        let field = u16::from_be_bytes([p[6], p[7]]);
        let off = usize::from(field & 0x1fff) * 8;
        let more = field & 0x2000 != 0;
        let data = &p[20..];
        let end = off + data.len();
        if end > 65515 || more && !data.len().is_multiple_of(8) {
            return None;
        }
        let key = (
            p[12..16].try_into().ok()?,
            p[9],
            u16::from_be_bytes([p[4], p[5]]),
        );
        self.0.retain(|_, a| a.created.elapsed().as_secs() < 3);
        if self.0.len() >= 16 && !self.0.contains_key(&key) {
            return None;
        }
        let a = self.0.entry(key).or_insert_with(|| Assembly {
            created: Instant::now(),
            pieces: vec![],
            end: None,
            header: None,
        });
        if a.pieces.len() >= 64
            || a.pieces
                .iter()
                .any(|(start, b)| off < start + b.len() && end > *start)
            || a.end.is_some_and(|n| end > n || !more && end != n)
        {
            self.0.remove(&key);
            return None;
        }
        if off == 0 {
            a.header = Some(p[..20].try_into().ok()?);
        }
        if !more {
            a.end = Some(end)
        }
        a.pieces.push((off, data.to_vec()));
        let total = a.end?;
        let mut result = a.header?.to_vec();
        a.pieces.sort_unstable_by_key(|r| r.0);
        for (start, b) in &a.pieces {
            if result.len() != start + 20 {
                return None;
            }
            result.extend_from_slice(b);
        }
        if result.len() != total + 20 {
            return None;
        }
        self.0.remove(&key);
        result[2..4].copy_from_slice(&((total + 20) as u16).to_be_bytes());
        result[6..8].fill(0);
        // Incoming transport/IP checksums are recalculated after address translation.
        Some(result)
    }
}
#[test]
fn out_of_order_fragments() {
    let mut f = Fragments::default();
    let mut p = vec![0; 28];
    p[0] = 0x45;
    p[3] = 28;
    p[7] = 1;
    p[9] = 17;
    p[16..20].copy_from_slice(&crate::packet::LOCAL);
    p[20..].fill(42);
    assert!(f.push(&p).is_none());
    p[6] = 0x20;
    p[7] = 0;
    p[20..].fill(80);
    let joined = f.push(&p).unwrap();
    assert_eq!(joined.len(), 36);
    assert_eq!(joined[20..28], [80; 8]);
    assert_eq!(joined[28..], [42; 8]);
}
#[test]
fn discard_overlapping_fragments() {
    let mut f = Fragments::default();
    let mut p = vec![0; 28];
    p[0] = 0x45;
    p[3] = 28;
    p[6] = 0x20;
    p[9] = 17;
    p[16..20].copy_from_slice(&crate::packet::LOCAL);
    assert!(f.push(&p).is_none());
    assert!(f.push(&p).is_none());
    assert!(f.0.is_empty());
}
