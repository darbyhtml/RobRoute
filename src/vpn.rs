use crate::{
    cloak::{Cloak, DedupWindow},
    identity, packet,
    servers::{self, Server},
};
use boringtun::{
    noise::{Tunn, TunnResult},
    x25519::PublicKey,
};
use rand_core::{OsRng, RngCore};
use std::{
    ffi::c_void,
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    os::windows::io::AsRawSocket,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForSingleObject,
    },
};

const DUP_MAX_WG: usize = 1360;
const DUP_DELAY: Duration = Duration::from_millis(8);
const UDP_SOCK_BUF: i32 = 2 * 1024 * 1024;
const SOL_SOCKET: i32 = 0xffff;
const SO_SNDBUF: i32 = 0x1001;
const SO_RCVBUF: i32 = 0x1002;
const SIO_UDP_CONNRESET: u32 = 0x9800_000C;

#[link(name = "ws2_32")]
unsafe extern "system" {
    fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
    #[cfg(test)]
    fn getsockopt(s: usize, level: i32, optname: i32, optval: *mut u8, optlen: *mut i32) -> i32;
    fn WSAIoctl(
        s: usize,
        dw_io_control_code: u32,
        lpv_in_buffer: *const c_void,
        cb_in_buffer: u32,
        lpv_out_buffer: *mut c_void,
        cb_out_buffer: u32,
        lpcb_bytes_returned: *mut u32,
        lp_overlapped: *mut c_void,
        lp_completion_routine: *const c_void,
    ) -> i32;
}

/// Enlarges Windows UDP socket buffers (default 64 KB -> 2 MB) and disables
/// SIO_UDP_CONNRESET so ICMP Port Unreachable bursts never stall or poison recv().
/// Leaves WAN DSCP at CS0 (0) to avoid ISP EF policer drops and Wi-Fi WMM AC_VO jitter.
fn tune_udp_socket(sock: &UdpSocket) {
    let raw = sock.as_raw_socket() as usize;
    let buf = UDP_SOCK_BUF;
    let mut disable_reset: i32 = 0;
    let mut bytes_ret: u32 = 0;
    unsafe {
        let _ = setsockopt(raw, SOL_SOCKET, SO_RCVBUF, (&buf as *const i32).cast(), 4);
        let _ = setsockopt(raw, SOL_SOCKET, SO_SNDBUF, (&buf as *const i32).cast(), 4);
        let _ = WSAIoctl(
            raw,
            SIO_UDP_CONNRESET,
            (&mut disable_reset as *mut i32).cast(),
            4,
            null_mut(),
            0,
            &mut bytes_ret,
            null_mut(),
            null(),
        );
    }
}

struct DupPacket {
    due: Instant,
    len: u16,
    data: [u8; 1408],
}

fn high_res_sleep(wait: Duration, timer: *mut core::ffi::c_void) {
    if !timer.is_null() {
        let ticks_100ns = -((wait.as_nanos() / 100).max(1) as i64);
        unsafe {
            if SetWaitableTimer(timer, &ticks_100ns, 0, None, null(), 0) != 0 {
                WaitForSingleObject(timer, 50);
                return;
            }
        }
    }
    thread::sleep(wait);
}

pub struct Vpn {
    sock: UdpSocket,
    tun: Mutex<Tunn>,
    cloak: Option<Cloak>,
    tx_seq: AtomicU32,
    redundancy: AtomicBool,
    rescued: AtomicU64,
    dup_tx: OnceLock<SyncSender<DupPacket>>,
    pub server_ip: Ipv4Addr,
}

impl Vpn {
    pub fn new() -> io::Result<Arc<Self>> {
        Self::connect(&servers::default_server(), false, false)
    }

    pub fn connect(server: &Server, use_cloak: bool, redundancy: bool) -> io::Result<Arc<Self>> {
        let psk = server.cloak_psk;
        let cloaked = (use_cloak || redundancy) && server.cloak_port != 0 && psk.is_some();
        let port = if cloaked {
            server.cloak_port
        } else {
            server.wg_port
        };
        let sock = UdpSocket::bind("0.0.0.0:0")?;
        tune_udp_socket(&sock);
        sock.connect(SocketAddrV4::new(server.ip, port))?;
        sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let cloak = if cloaked {
            let mut decoy_buf = [0u8; 200];
            for _ in 0..2 {
                let _ = sock.send(Cloak::decoy(&mut decoy_buf));
            }
            Some(Cloak::from_psk(psk.unwrap()))
        } else {
            None
        };
        let engine = Tunn::new(
            identity::key()?,
            PublicKey::from(server.pub_key),
            None,
            Some(20),
            OsRng.next_u32() >> 8,
            None,
        );
        let vpn = Arc::new(Self {
            sock,
            tun: Mutex::new(engine),
            cloak,
            tx_seq: AtomicU32::new(OsRng.next_u32()),
            redundancy: AtomicBool::new(cloaked && redundancy),
            rescued: AtomicU64::new(0),
            dup_tx: OnceLock::new(),
            server_ip: server.ip,
        });
        if cloaked {
            vpn.ensure_pacer();
        }
        Ok(vpn)
    }

    fn ensure_pacer(&self) -> Option<&SyncSender<DupPacket>> {
        if self.cloak.is_none() {
            return None;
        }
        if let Some(tx) = self.dup_tx.get() {
            return Some(tx);
        }
        let Ok(dup_sock) = self.sock.try_clone() else {
            return None;
        };
        let (tx, rx) = mpsc::sync_channel::<DupPacket>(256);
        if self.dup_tx.set(tx).is_ok() {
            thread::spawn(move || {
                unsafe {
                    windows_sys::Win32::System::Threading::SetThreadPriority(
                        windows_sys::Win32::System::Threading::GetCurrentThread(),
                        windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
                    );
                }
                let timer = unsafe {
                    CreateWaitableTimerExW(
                        null(),
                        null(),
                        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                        TIMER_ALL_ACCESS,
                    )
                };
                while let Ok(pkt) = rx.recv() {
                    if let Some(wait) = pkt.due.checked_duration_since(Instant::now()) {
                        high_res_sleep(wait, timer);
                    }
                    let _ = dup_sock.send(&pkt.data[..pkt.len as usize]);
                }
                if !timer.is_null() {
                    unsafe {
                        CloseHandle(timer);
                    }
                }
            });
        }
        self.dup_tx.get()
    }

    pub fn is_cloaked(&self) -> bool {
        self.cloak.is_some()
    }

    pub fn is_redundant(&self) -> bool {
        self.cloak.is_some() && self.redundancy.load(Relaxed)
    }

    pub fn rescued(&self) -> u64 {
        self.rescued.load(Relaxed)
    }

    pub fn set_redundancy(&self, on: bool) {
        if self.cloak.is_some() {
            if on {
                let _ = self.ensure_pacer();
            }
            self.redundancy.store(on, Relaxed);
        }
    }

    fn send_wire(&self, frame: &[u8], allow_dup: bool) -> io::Result<()> {
        if let Some(cloak) = &self.cloak {
            let want_dup = self.redundancy.load(Relaxed);
            let seq = self.tx_seq.fetch_add(1, Relaxed).wrapping_add(1);
            let mut wrapped = [0u8; 2048];
            if let Some(pkt) = cloak.wrap_v4(frame, seq, want_dup, &mut wrapped) {
                self.sock.send(pkt)?;
            } else {
                return Err(io::Error::other("Cloak wrap failed"));
            }
            let is_handshake = frame.len() <= 160 && matches!(frame.first(), Some(1..=3));
            if (is_handshake || (want_dup && allow_dup))
                && frame.len() <= DUP_MAX_WG
                && let Some(tx) = self.dup_tx.get()
                && let Some(pkt2) = cloak.wrap_v4(frame, seq, want_dup, &mut wrapped)
                && pkt2.len() <= 1408
            {
                let mut item = DupPacket {
                    due: Instant::now() + DUP_DELAY,
                    len: pkt2.len() as u16,
                    data: [0; 1408],
                };
                item.data[..pkt2.len()].copy_from_slice(pkt2);
                let _ = tx.try_send(item);
            }
        } else {
            self.sock.send(frame)?;
        }
        Ok(())
    }

    pub fn send(&self, packet: &[u8], out: &mut [u8]) -> io::Result<()> {
        self.send_with_dup(packet, out, true)
    }

    pub fn send_with_dup(&self, packet: &[u8], out: &mut [u8], allow_dup: bool) -> io::Result<()> {
        // Release self.tun Mutex BEFORE send_wire() to eliminate RX/TX contention jitter!
        let res = self.tun.lock().unwrap().encapsulate(packet, out);
        match res {
            TunnResult::WriteToNetwork(frame) => self.send_wire(frame, allow_dup),
            TunnResult::Done => Ok(()),
            _ => Err(io::Error::other("WireGuard не принял пакет")),
        }
    }

    pub fn receive(self: &Arc<Self>, mut callback: impl FnMut(&mut [u8]) + Send + 'static) {
        let link = Arc::downgrade(self);
        thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Threading::SetThreadPriority(
                    windows_sys::Win32::System::Threading::GetCurrentThread(),
                    windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
                );
            }
            let mut raw = vec![0; 65536];
            let mut plain = vec![0; 66000];
            let mut tick = Instant::now();
            let mut pieces = crate::fragments::Fragments::default();
            let mut dedup = DedupWindow::default();
            while let Some(s) = link.upgrade() {
                if tick.elapsed() >= Duration::from_millis(200) {
                    let timer_res = s.tun.lock().unwrap().update_timers(&mut plain);
                    if let TunnResult::WriteToNetwork(b) = timer_res {
                        let _ = s.send_wire(b, false);
                    }
                    tick = Instant::now();
                }
                match s.sock.recv(&mut raw) {
                    Ok(mut n) => {
                        let slice: &[u8] = if let Some(cloak) = &s.cloak {
                            let prev_rescued = dedup.rescued();
                            match cloak.unwrap_v4(&mut raw[..n], &mut dedup) {
                                Some(inner) => {
                                    if dedup.rescued() != prev_rescued {
                                        s.rescued.fetch_add(1, Relaxed);
                                    }
                                    inner
                                }
                                None => continue,
                            }
                        } else {
                            &raw[..n]
                        };
                        let mut first = true;
                        loop {
                            let input = if first {
                                first = false;
                                slice
                            } else {
                                &[]
                            };
                            let res = s
                                .tun
                                .lock()
                                .unwrap()
                                .decapsulate(None, input, &mut plain);
                            match res {
                                TunnResult::WriteToNetwork(b) => {
                                    let _ = s.send_wire(b, false);
                                    n = 0;
                                }
                                TunnResult::WriteToTunnelV4(p, _) => {
                                    if p.len() >= 20 && (p[6] & 0x3f != 0 || p[7] != 0) {
                                        if let Some(mut joined) = pieces.push(p) {
                                            callback(&mut joined)
                                        }
                                    } else {
                                        callback(p)
                                    }
                                    break;
                                }
                                _ => break,
                            }
                        }
                        let _ = n;
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                                | io::ErrorKind::Interrupted
                                | io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        ()
                    }
                    Err(_) => thread::sleep(Duration::from_millis(2)),
                }
            }
        });
    }
}

pub fn verify(s: &Arc<Vpn>, mut data: impl FnMut(&mut [u8]) + Send + 'static) -> io::Result<u128> {
    let tag = OsRng.next_u32();
    let (a, b) = mpsc::sync_channel(1);
    let request = packet::probe(tag);
    s.receive(move |p| {
        if p.len() == 36
            && p[9] == 1
            && p[20] == 0
            && p[12..16] == packet::GW
            && p[16..20] == packet::local_ip()
            && p[24..] == request[24..]
        {
            let _ = a.try_send(());
        } else {
            data(p)
        }
    });
    let mut out = [0; 512];
    for wait_ms in [400u64, 900, 1200, 1500, 1600] {
        let start = Instant::now();
        s.send(&request, &mut out)?;
        if b.recv_timeout(Duration::from_millis(wait_ms)).is_ok() {
            return Ok(start.elapsed().as_millis());
        }
    }
    Err(io::Error::other(
        "Нет ответа через WireGuard. Проверь сеть или включи маскировку.",
    ))
}

fn ping_via_mode(server: &Server, cloaked: bool, dst: [u8; 4]) -> io::Result<u64> {
    let tag_base = OsRng.next_u32();
    let (tx, rx) = mpsc::channel();
    let s = Vpn::connect(server, cloaked, false)?;
    let tx_clone = tx.clone();
    verify(&s, move |p| {
        if p.len() == 36
            && p[9] == 1
            && p[20] == 0
            && p[12..16] == dst
            && p[16..20] == packet::local_ip()
            && &p[28..] == b"RobRoute"
        {
            let tag = u32::from_be_bytes([p[24], p[25], p[26], p[27]]);
            let _ = tx_clone.send(tag);
        }
    })?;
    let mut out = [0; 512];
    let mut samples = Vec::with_capacity(3);
    for i in 0..3u32 {
        let tag = tag_base.wrapping_add(i);
        let req = packet::icmp_echo(dst, tag);
        let start = Instant::now();
        s.send(&req, &mut out)?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(rem) {
                Ok(got) if got == tag => {
                    samples.push((start.elapsed().as_millis() as u64).max(1));
                    break;
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    }
    drop(s);
    if samples.is_empty() {
        return Err(io::Error::other("Нет ответа от игрового сервера через VPS"));
    }
    samples.sort_unstable();
    Ok(samples[samples.len() / 2])
}

pub fn ping_via_temp(server: &Server, use_cloak: bool, dst: [u8; 4]) -> io::Result<(u64, bool)> {
    let can_cloak = server.cloak_port != 0 && server.cloak_psk.is_some();
    let primary_cloak = use_cloak && can_cloak;
    match ping_via_mode(server, primary_cloak, dst) {
        Ok(ms) => Ok((ms, primary_cloak)),
        Err(first_err) if can_cloak => {
            let fallback_cloak = !primary_cloak;
            match ping_via_mode(server, fallback_cloak, dst) {
                Ok(ms) => Ok((ms, fallback_cloak)),
                Err(_) => Err(first_err),
            }
        }
        Err(e) => Err(e),
    }
}

/// Measures true 1x RTT (median of 3 warm ICMP probes to `packet::GW`) after handshake warmup.
/// Avoids the ~2x RTT inflation of timing a cold WireGuard handshake in `verify()`.
pub fn ping_server(server: &Server) -> Option<u64> {
    let prefer_cloak = server.cloak_port != 0 && server.cloak_psk.is_some();
    ping_via_temp(server, prefer_cloak, packet::GW)
        .ok()
        .map(|(ms, _)| ms)
}

#[test]
fn udp_socket_buffers_enlarged() {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    tune_udp_socket(&sock);
    let mut rcv: i32 = 0;
    let mut snd: i32 = 0;
    let mut rlen: i32 = 4;
    let mut slen: i32 = 4;
    unsafe {
        let raw = sock.as_raw_socket() as usize;
        assert_eq!(
            getsockopt(raw, SOL_SOCKET, SO_RCVBUF, (&mut rcv as *mut i32).cast(), &mut rlen),
            0
        );
        assert_eq!(
            getsockopt(raw, SOL_SOCKET, SO_SNDBUF, (&mut snd as *mut i32).cast(), &mut slen),
            0
        );
    }
    assert!(rcv >= UDP_SOCK_BUF, "expected SO_RCVBUF >= 2MB, got {rcv}");
    assert!(snd >= UDP_SOCK_BUF, "expected SO_SNDBUF >= 2MB, got {snd}");
}
