use crate::{
    driver::{Address, Driver},
    owners::{self, MatchKind},
    packet::{self, Flow},
    vpn::Vpn,
};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    thread,
    time::{Duration, Instant},
};
struct InboundFlow {
    orig_local: [u8; 4],
    addr: Address,
    kind: MatchKind,
    expires: Instant,
    closing: bool,
}
struct OutFlow {
    kind: MatchKind,
    orig_local: [u8; 4],
    expires: Instant,
    closing: bool,
}

const PROBE_WINDOW: usize = 30;

#[derive(Default)]
struct ProbeStats {
    // Four completed measurements, oldest first. Only timing, no addresses or payload.
    recent: [u64; 4],
    pending: Option<(u32, Instant)>,
    missed_streak: u8,
    // Ring buffer of last PROBE_WINDOW probe outcomes: None = lost, Some(rtt_ms) = ok
    history: [Option<u16>; PROBE_WINDOW],
    count: usize,
    cursor: usize,
}
impl ProbeStats {
    fn record(&mut self, sample: Option<u16>) -> (u64, u64) {
        let tick = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
        self.recent.rotate_left(1);
        self.recent[3] = (tick << 16) | u64::from(sample.unwrap_or(0));
        self.history[self.cursor] = sample;
        self.cursor = (self.cursor + 1) % PROBE_WINDOW;
        if self.count < PROBE_WINDOW {
            self.count += 1;
        }
        let mut lost = 0usize;
        let mut prev: Option<u16> = None;
        let mut diffs = 0u64;
        let mut pairs = 0u64;
        let start = if self.count == PROBE_WINDOW {
            self.cursor
        } else {
            0
        };
        for offset in 0..self.count {
            let idx = (start + offset) % PROBE_WINDOW;
            match self.history[idx] {
                None => lost += 1,
                Some(rtt) => {
                    if let Some(p) = prev {
                        diffs += rtt.abs_diff(p) as u64;
                        pairs += 1;
                    }
                    prev = Some(rtt);
                }
            }
        }
        let loss_pct = if self.count > 0 {
            ((lost * 100 + self.count / 2) / self.count) as u64
        } else {
            0
        };
        let jitter = if pairs > 0 {
            (diffs + pairs / 2) / pairs
        } else {
            0
        };
        (jitter, loss_pct)
    }
}

#[derive(Default)]
pub struct Route {
    driver: OnceLock<Weak<Driver>>,
    vpn: OnceLock<Weak<Vpn>>,
    stopping: AtomicBool,
    finished: AtomicBool,
    inbound: Mutex<HashMap<Flow, InboundFlow>>,
    target_path: Mutex<Option<PathBuf>>,
    target_gen: AtomicU64,
    pub discord: AtomicBool,
    discord_gen: AtomicU64,
    pub sent: AtomicU64,
    pub game_sent: AtomicU64,
    pub discord_sent: AtomicU64,
    pub received: AtomicU64,
    pub direct: AtomicU64,
    pub dropped: AtomicU64,
    pub pid: AtomicU64,
    pub eu_only: AtomicBool,
    pub is_rob_run: AtomicBool,
    pub syn_out: AtomicU64,
    pub tcp_in: AtomicU64,
    pub tcp_out: AtomicU64,
    probe: Mutex<ProbeStats>,
    bench: Mutex<Option<(u32, [u8; 4], Instant, std::sync::mpsc::SyncSender<u64>)>>,
    pub latency: AtomicU64,
    pub jitter: AtomicU64,
    pub loss_pct: AtomicU64,
}
impl Route {
    pub fn server_ip(&self) -> Option<std::net::Ipv4Addr> {
        self.vpn.get()?.upgrade().map(|v| v.server_ip)
    }
    pub fn recent_rtt(&self) -> Option<[u64; 4]> {
        self.probe.try_lock().ok().map(|p| p.recent)
    }
    pub fn history(&self) -> ([u16; PROBE_WINDOW], usize) {
        let p = self.probe.lock().unwrap();
        let mut out = [0u16; PROBE_WINDOW];
        let start = if p.count == PROBE_WINDOW { p.cursor } else { 0 };
        for i in 0..p.count {
            let idx = (start + i) % PROBE_WINDOW;
            out[i] = p.history[idx].unwrap_or(0);
        }
        (out, p.count)
    }
    pub fn ping_target(&self, dst: [u8; 4]) -> Option<u64> {
        let vpn = self.vpn.get()?.upgrade()?;
        let mut samples = Vec::with_capacity(3);
        let mut out = [0u8; 512];
        let base = rand_core::RngCore::next_u32(&mut rand_core::OsRng);
        for i in 0..3u32 {
            let tag = base.wrapping_add(i);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            *self.bench.lock().unwrap() = Some((tag, dst, Instant::now(), tx));
            if vpn.send(&packet::icmp_echo(dst, tag), &mut out).is_ok()
                && let Ok(ms) = rx.recv_timeout(Duration::from_millis(1500))
            {
                samples.push(ms);
            }
            *self.bench.lock().unwrap() = None;
        }
        if samples.is_empty() {
            return None;
        }
        samples.sort_unstable();
        Some(samples[samples.len() / 2])
    }
    pub fn stop(&self) -> io::Result<()> {
        self.stopping.store(true, Release);
        if let Some(d) = self.driver.get().and_then(Weak::upgrade) {
            d.stop_receiving()?;
        }
        Ok(())
    }
    pub fn set_redundancy(&self, on: bool) {
        if let Some(wg) = self.vpn.get().and_then(Weak::upgrade) {
            wg.set_redundancy(on);
        }
    }
    pub fn set_discord(&self, on: bool) {
        self.discord.store(on, Release);
        if !on {
            self.inbound
                .lock()
                .unwrap()
                .retain(|_, v| v.kind != MatchKind::Discord);
        }
        self.discord_gen.fetch_add(1, Release);
    }
    pub fn set_game(&self, path: Option<PathBuf>, is_rob_run: bool) {
        *self.target_path.lock().unwrap() = path;
        self.is_rob_run.store(is_rob_run, Relaxed);
        self.pid.store(0, Relaxed);
        self.target_gen.fetch_add(1, Release);
    }
    pub fn rescued(&self) -> u64 {
        self.vpn
            .get()
            .and_then(Weak::upgrade)
            .map_or(0, |wg| wg.rescued())
    }
    pub fn finished(&self) -> bool {
        self.finished.load(Acquire)
    }
    pub fn incoming(&self, p: &mut [u8]) {
        if self.stopping.load(Acquire) {
            return;
        }
        if p.len() == 36
            && p[9] == 1
            && p[20] == 0
            && p[12..16] == packet::GW
            && p[16..20] == packet::local_ip()
            && &p[28..] == b"RobRoute"
        {
            let mut probe = self.probe.lock().unwrap();
            if let Some((id, start)) = probe.pending
                && p[24..28] == id.to_be_bytes()
            {
                let rtt = (start.elapsed().as_millis() as u64).max(1);
                probe.pending = None;
                probe.missed_streak = 0;
                let (jitter, loss) = probe.record(Some(rtt.min(u16::MAX as u64) as u16));
                self.latency.store(rtt, Relaxed);
                self.jitter.store(jitter, Relaxed);
                self.loss_pct.store(loss, Relaxed);
                return;
            }
        }
        if p.len() == 36
            && p[9] == 1
            && p[20] == 0
            && p[16..20] == packet::local_ip()
            && &p[28..] == b"RobRoute"
        {
            let mut b = self.bench.lock().unwrap();
            if let Some((tag, dst, start, ref tx)) = *b
                && p[12..16] == dst
                && p[24..28] == tag.to_be_bytes()
            {
                let _ = tx.try_send((start.elapsed().as_millis() as u64).max(1));
                *b = None;
                return;
            }
        }
        let Some(driver) = self.driver.get().and_then(Weak::upgrade) else {
            return;
        };
        let Some(f) = Flow::from(p, false) else {
            return;
        };
        if f.local != packet::local_ip() {
            return;
        }
        let now = Instant::now();
        let in_closing = f.proto == 6 && (p[(p[0] as usize & 15) * 4 + 13] & 0x05) != 0;
        let entry = {
            let mut map = self.inbound.lock().unwrap();
            if let Some(v) = map.get_mut(&f) {
                if v.expires > now {
                    if in_closing {
                        v.closing = true;
                        let cap = now + Duration::from_secs(15);
                        if v.expires > cap {
                            v.expires = cap;
                        }
                    } else if !v.closing
                        && v.expires.saturating_duration_since(now) < Duration::from_secs(150)
                    {
                        v.expires = now + Duration::from_secs(180);
                    }
                    Some((v.orig_local, v.addr))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((ip, addr)) = entry {
            if f.proto == 6 {
                self.tcp_in.fetch_add(1, Relaxed);
            }
            packet::rewrite(p, false, ip);
            if driver.write(p, &addr.inbound()).is_ok() {
                self.received.fetch_add(1, Relaxed);
            } else {
                self.dropped.fetch_add(1, Relaxed);
            }
        }
    }
    pub fn start(
        self: &Arc<Self>,
        vpn: Arc<Vpn>,
        path: Option<PathBuf>,
        test: bool,
    ) -> io::Result<()> {
        *self.target_path.lock().unwrap() = path;
        let server_ip = vpn.server_ip;
        let d = Driver::open(test, server_ip)?;
        let _ = self.vpn.set(Arc::downgrade(&vpn));
        let link = Arc::downgrade(&vpn);
        let status = Arc::downgrade(self);
        thread::spawn(move || {
            let mut id = 0u32;
            let mut wait = Duration::from_millis(250);
            loop {
                thread::sleep(wait);
                wait = Duration::from_secs(2);
                let (Some(tun), Some(r)) = (link.upgrade(), status.upgrade()) else {
                    break;
                };
                if r.stopping.load(Acquire) {
                    break;
                }
                id = id.wrapping_add(1);
                {
                    let mut probe = r.probe.lock().unwrap();
                    if probe.pending.replace((id, Instant::now())).is_some() {
                        probe.missed_streak = probe.missed_streak.saturating_add(1);
                        let (jitter, loss) = probe.record(None);
                        r.jitter.store(jitter, Relaxed);
                        r.loss_pct.store(loss, Relaxed);
                        if probe.missed_streak >= 3 {
                            r.latency.store(u64::MAX, Relaxed);
                        }
                    }
                }
                let _ = tun.send(&packet::probe(id), &mut [0; 512]);
            }
        });
        self.driver
            .set(Arc::downgrade(&d))
            .map_err(|_| io::Error::other("Фильтр уже запущен"))?;
        let state = self.clone();
        thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Threading::SetThreadPriority(
                    windows_sys::Win32::System::Threading::GetCurrentThread(),
                    windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
                );
            }
            if let Err(e) = state.capture(&vpn, &d)
                && !state.stopping.load(Acquire)
            {
                eprintln!("Фильтр остановился. {e}");
            }
            drop(d);
            drop(vpn);
            state.finished.store(true, Release);
        });
        Ok(())
    }
    fn capture(&self, vpn: &Vpn, d: &Driver) -> io::Result<()> {
        let mut buf = vec![0; 65536];
        let mut enc = vec![0; 66000];
        let mut cache: HashMap<Flow, (MatchKind, Instant)> = HashMap::new();
        // UDP ownership depends on local (ip, port), not remote peer; caching per socket cuts GetExtendedUdpTable calls.
        // Tuple: (kind, refreshable_on_hit, expires). Negative pid==0 entries use refreshable=false with a short 2s TTL.
        let mut udp_sockets: HashMap<([u8; 4], u16), (MatchKind, bool, Instant)> = HashMap::new();
        let mut pids: HashMap<u32, (MatchKind, Instant)> = HashMap::new();
        let mut known_out: HashMap<Flow, OutFlow> = HashMap::new();
        let mut tables = owners::OwnerTables::default();
        let mut sweep = Instant::now();
        let discord_dirs = owners::discord_dirs();
        let mut game_path = self.target_path.lock().unwrap().clone();
        let mut seen_target_gen = self.target_gen.load(Acquire);
        let mut seen_discord_gen = self.discord_gen.load(Acquire);
        let mut discord_on = self.discord.load(Acquire);
        loop {
            let (addr, n) = d.read(&mut buf)?;
            let p = &mut buf[..n];
            if self.stopping.load(Acquire) {
                let _ = d.write(p, &addr);
                continue;
            }
            let tg = self.target_gen.load(Acquire);
            if tg != seen_target_gen {
                seen_target_gen = tg;
                game_path = self.target_path.lock().unwrap().clone();
                cache.clear();
                udp_sockets.clear();
                pids.clear();
            }
            let dg = self.discord_gen.load(Acquire);
            if dg != seen_discord_gen {
                seen_discord_gen = dg;
                discord_on = self.discord.load(Acquire);
                cache.clear();
                udp_sockets.clear();
                pids.clear();
                if !discord_on {
                    let mut map = self.inbound.lock().unwrap();
                    map.retain(|_, v| v.kind != MatchKind::Discord);
                    known_out.retain(|_, v| v.kind != MatchKind::Discord);
                }
            }
            // Optional EU-only mode rejects ICMP probes to Moscow EdgeCenter proxies immediately (ROB RUN profile).
            if p.len() >= 28 && p[0] >> 4 == 4 && p[9] == 1 {
                if !self.is_rob_run.load(Relaxed)
                    || !self.eu_only.load(Relaxed)
                    || !crate::proxies::is_ru_proxy([p[16], p[17], p[18], p[19]])
                {
                    let _ = d.write(p, &addr);
                } else if let Some((reply, rlen)) = packet::unreachable(p, 1) {
                    let _ = d.write(&reply[..rlen], &addr.inbound());
                }
                continue;
            }
            let Some(f) = Flow::from(p, true)
                .filter(|f| f.public() && f.remote != vpn.server_ip.octets())
            else {
                let _ = d.write(p, &addr);
                continue;
            };
            let now = Instant::now();
            if now.saturating_duration_since(sweep).as_secs() >= 10 {
                cache.retain(|_, (_, t)| *t > now);
                udp_sockets.retain(|_, (_, _, t)| *t > now);
                pids.retain(|_, (_, t)| *t > now);
                known_out.retain(|_, v| v.expires > now);
                self.inbound.lock().unwrap().retain(|_, v| v.expires > now);
                sweep = now;
            }
            // Never route an unrecognized owner, a shared UDP endpoint or a helper by name.
            let tcp_flags = if f.proto == 6 {
                p[(p[0] as usize & 15) * 4 + 13]
            } else {
                0
            };
            let syn = f.proto == 6 && tcp_flags & 2 != 0;
            let kind = if f.proto == 17
                && let Some(&mut (matched, refreshable, ref mut till)) =
                    udp_sockets.get_mut(&(f.local, f.port))
                && *till > now
            {
                if refreshable && till.saturating_duration_since(now) < Duration::from_secs(5) {
                    *till = now + Duration::from_secs(15);
                }
                matched
            } else if let Some(&(matched, till)) = cache.get(&f)
                && till > now
                && !syn
            {
                matched
            } else if f.proto == 6 && !syn {
                // Existing TCP connections keep their original path without locking self.inbound!
                let matched = known_out
                    .get(&f.translated())
                    .filter(|v| v.orig_local == f.local && v.expires > now)
                    .map_or(MatchKind::None, |v| v.kind);
                if cache.len() > 8192 {
                    cache.retain(|_, (_, t)| *t > now);
                    if cache.len() > 8192 {
                        cache.clear();
                    }
                }
                let ttl = if matched != MatchKind::None {
                    Duration::from_secs(15)
                } else {
                    Duration::from_secs(10)
                };
                cache.insert(f, (matched, now + ttl));
                matched
            } else {
                let pid = tables.owner(f, now).unwrap_or(0);
                let active_dirs: &[String] = if discord_on { &discord_dirs } else { &[] };
                let matched = if pid == 0 {
                    MatchKind::None
                } else if let Some(&(m, till)) = pids.get(&pid)
                    && till > now
                {
                    m
                } else {
                    let m = owners::classify(pid, game_path.as_deref(), active_dirs);
                    if pids.len() > 1024 {
                        pids.retain(|_, (_, t)| *t > now);
                        if pids.len() > 1024 {
                            pids.clear();
                        }
                    }
                    let pid_ttl = if m != MatchKind::None {
                        Duration::from_secs(15)
                    } else {
                        Duration::from_secs(20)
                    };
                    pids.insert(pid, (m, now + pid_ttl));
                    m
                };
                if matched == MatchKind::Game {
                    self.pid.store(pid as u64, Relaxed);
                }
                if f.proto == 17 {
                    if udp_sockets.len() > 4096 {
                        udp_sockets.retain(|_, (_, _, t)| *t > now);
                        if udp_sockets.len() > 4096 {
                            udp_sockets.clear();
                        }
                    }
                    if pid != 0 {
                        udp_sockets.insert((f.local, f.port), (matched, true, now + Duration::from_secs(15)));
                    } else {
                        // Negative-cache unattributed UDP ports (shared/closed/System) for 2s so they never storm GetExtendedUdpTable.
                        udp_sockets.insert((f.local, f.port), (MatchKind::None, false, now + Duration::from_secs(2)));
                    }
                } else if pid != 0 {
                    if cache.len() > 8192 {
                        cache.retain(|_, (_, t)| *t > now);
                        if cache.len() > 8192 {
                            cache.clear();
                        }
                    }
                    let tcp_ttl = if matched != MatchKind::None {
                        Duration::from_secs(15)
                    } else {
                        Duration::from_secs(10)
                    };
                    cache.insert(f, (matched, now + tcp_ttl));
                }
                if matched == MatchKind::None
                    && (pid != 0 || syn)
                    && known_out.remove(&f.translated()).is_some()
                {
                    self.inbound.lock().unwrap().remove(&f.translated());
                }
                matched
            };
            if kind == MatchKind::None {
                if d.write(p, &addr).is_err() {
                    self.dropped.fetch_add(1, Relaxed);
                }
                continue;
            }
            // Never boomerang Moscow EdgeCenter proxies through the Netherlands VPS (ROB RUN game traffic ONLY).
            if kind == MatchKind::Game
                && self.is_rob_run.load(Relaxed)
                && crate::proxies::is_ru_proxy(f.remote)
            {
                if self.eu_only.load(Relaxed) && f.proto == 17 {
                    // EU-only mode: immediately reply ICMP Port Unreachable so the game falls back to EU without timeout wait.
                    if let Some((reply, rlen)) = packet::unreachable(p, 3) {
                        let _ = d.write(&reply[..rlen], &addr.inbound());
                    }
                    continue;
                }
                // Default reliable mode: send RU proxy directly via local ISP (no NL boomerang).
                if d.write(p, &addr).is_ok() {
                    self.direct.fetch_add(1, Relaxed);
                } else {
                    self.dropped.fetch_add(1, Relaxed);
                }
                continue;
            }
            if syn {
                self.syn_out.fetch_add(1, Relaxed);
            }
            if f.proto == 6 {
                self.tcp_out.fetch_add(1, Relaxed);
            }
            let key = f.translated();
            let closing = f.proto == 6 && (tcp_flags & 0x05) != 0; // FIN or RST
            let need_update = match known_out.get(&key) {
                Some(cur) => {
                    if cur.kind != kind || cur.orig_local != f.local || syn {
                        true
                    } else if closing {
                        !cur.closing
                    } else {
                        !cur.closing
                            && cur.expires.saturating_duration_since(now)
                                < Duration::from_secs(180)
                    }
                }
                None => true,
            };
            if need_update {
                let mut map = self.inbound.lock().unwrap();
                // Reserve top 2048 slots exclusively for Game flows so Discord bursts can never starve a match.
                let cap = if kind == MatchKind::Game { 8192 } else { 6144 };
                if map.len() >= cap && !map.contains_key(&key) {
                    self.dropped.fetch_add(1, Relaxed);
                    continue;
                }
                let in_exp = if closing {
                    now + Duration::from_secs(15)
                } else {
                    now + Duration::from_secs(180)
                };
                let out_exp = if closing {
                    now + Duration::from_secs(15)
                } else {
                    now + Duration::from_secs(210)
                };
                map.insert(
                    key,
                    InboundFlow {
                        orig_local: f.local,
                        addr,
                        kind,
                        expires: in_exp,
                        closing,
                    },
                );
                known_out.insert(
                    key,
                    OutFlow {
                        kind,
                        orig_local: f.local,
                        expires: out_exp,
                        closing,
                    },
                );
            }
            // Client-side Anti-Loss x2 duplication is dedicated exclusively to Game UDP (never Discord/TCP ACKs).
            let allow_dup = kind == MatchKind::Game && f.proto == 17;
            let (s_cnt, d_cnt) = packet::dispatch_outbound(
                p,
                packet::local_ip(),
                packet::TUNNEL_MTU,
                |seg| vpn.send_with_dup(seg, &mut enc, allow_dup).is_ok(),
                |icmp| {
                    let _ = d.write(icmp, &addr.inbound());
                },
            );
            if s_cnt > 0 {
                self.sent.fetch_add(s_cnt, Relaxed);
                if kind == MatchKind::Game {
                    self.game_sent.fetch_add(s_cnt, Relaxed);
                } else {
                    self.discord_sent.fetch_add(s_cnt, Relaxed);
                }
            }
            if d_cnt > 0 {
                self.dropped.fetch_add(d_cnt, Relaxed);
            }
        }
    }
}
#[test]
fn tunnel_metrics_jitter_and_loss() {
    let mut s = ProbeStats::default();
    assert_eq!(s.record(Some(40)), (0, 0));
    assert_eq!(s.record(Some(42)), (2, 0));
    assert_eq!(s.recent.map(|v| v as u16), [0, 0, 40, 42]);
    assert_eq!(s.record(Some(40)), (2, 0));
    assert_eq!(s.record(None), (2, 25)); // 1 lost out of 4 = 25%
    assert_eq!(s.recent.map(|v| v as u16), [40, 42, 40, 0]);
    assert_eq!(s.record(Some(40)), (1, 20)); // diffs: 2, 2, 0 -> avg 4/3 = 1, 1/5 = 20%
}
#[test]
fn gw_bench_echo_reaches_bench_when_not_periodic_probe() {
    let r = Route::default();
    let tag: u32 = 0x1234_5678;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    *r.bench.lock().unwrap() = Some((tag, packet::GW, Instant::now(), tx));
    let mut reply = packet::icmp_echo(packet::GW, tag);
    // Flip into an ICMP Echo Reply from GW -> local_ip
    reply[12..16].copy_from_slice(&packet::GW);
    reply[16..20].copy_from_slice(&packet::local_ip());
    reply[20] = 0;
    r.incoming(&mut reply);
    assert!(rx.try_recv().is_ok(), "GW bench echo should not be swallowed by periodic probe path");
}
