use rand_core::{OsRng, RngCore};
use std::{
    ffi::c_void,
    io,
    net::{Ipv4Addr, UdpSocket},
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetBestInterface, GetIfEntry, ICMP_ECHO_REPLY, IF_TYPE_PPP, IF_TYPE_TUNNEL, IcmpCloseHandle,
    IcmpCreateFile, IcmpSendEcho, MIB_IFROW,
};
use windows_sys::Win32::Networking::WinHttp::*;
pub fn exit_ip() -> Ipv4Addr {
    crate::servers::default_ip()
}
pub const EU_BENCH: [u8; 4] = [178, 107, 12, 194];
struct Http(*mut c_void);
impl Http {
    fn new(h: *mut c_void) -> io::Result<Self> {
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }
}
impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
pub fn public_ip() -> io::Result<Ipv4Addr> {
    public_ip_once().or_else(|_| {
        std::thread::sleep(Duration::from_millis(400));
        public_ip_once()
    })
}
fn public_ip_once() -> io::Result<Ipv4Addr> {
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    // All requests use WinHTTP defaults for certificate and hostname verification.
    unsafe {
        let session = Http::new(WinHttpOpen(
            wide(concat!("RobRoute/", env!("CARGO_PKG_VERSION"))).as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 3000, 3500, 3500, 4500);
        let conn = Http::new(WinHttpConnect(session.0, wide("1.1.1.1").as_ptr(), 443, 0))?;
        let req = Http::new(WinHttpOpenRequest(
            conn.0,
            wide("GET").as_ptr(),
            wide("/cdn-cgi/trace").as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        // A probe after disconnect must open a new TCP flow on the current route.
        let flags = WINHTTP_DISABLE_KEEP_ALIVE;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&flags as *const u32).cast(),
            4,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut bytes = [0u8; 4096];
        let mut len = 0;
        while len < bytes.len() {
            let mut n = 0;
            if WinHttpReadData(
                req.0,
                bytes[len..].as_mut_ptr().cast(),
                (bytes.len() - len) as u32,
                &mut n,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if n == 0 {
                break;
            }
            len += n as usize;
        }
        String::from_utf8_lossy(&bytes[..len])
            .lines()
            .find_map(|s| s.strip_prefix("ip=")?.parse().ok())
            .ok_or_else(|| io::Error::other("Не удалось определить маршрут"))
    }
}
pub fn known_vpn_ip(ip: Ipv4Addr) -> bool {
    ip == crate::servers::default_ip()
}
pub fn is_vpn_interface(if_type: u32, descr: &str) -> bool {
    let lower = descr.to_ascii_lowercase();
    if if_type == IF_TYPE_PPP {
        // Do NOT flag home broadband PPPoE adapters (very common on Russian ISPs) as foreign VPN!
        return !(lower.contains("pppoe")
            || lower.contains("broadband")
            || lower.contains("высокоскорост"));
    }
    if if_type == IF_TYPE_TUNNEL {
        return true;
    }
    [
        "wireguard",
        "wintun",
        "amnezia",
        "openvpn",
        "tap-windows",
        "sing-box",
        "nordlynx",
        "protonvpn",
        "mullvad",
        "outline",
        "tailscale",
        "cloudflare warp",
        "pptp",
        "l2tp",
        "sstp",
        "ikev2",
        "vpn",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}
pub fn local_vpn_route() -> bool {
    local_vpn_route_for(exit_ip())
}
pub fn local_vpn_route_for(dest_ip: Ipv4Addr) -> bool {
    let mut index = 0u32;
    let dest = u32::from_ne_bytes(dest_ip.octets());
    unsafe {
        if GetBestInterface(dest, &mut index) != 0 {
            return false;
        }
        let mut row = MIB_IFROW {
            dwIndex: index,
            ..Default::default()
        };
        if GetIfEntry(&mut row) != 0 {
            return false;
        }
        let len = (row.dwDescrLen as usize).min(row.bDescr.len());
        let raw = &row.bDescr[..len];
        let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
        let descr = String::from_utf8_lossy(trimmed);
        is_vpn_interface(row.dwType, &descr)
    }
}
pub fn direct_ping(dst: [u8; 4]) -> Option<u64> {
    let handle = unsafe { IcmpCreateFile() };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let dest = u32::from_ne_bytes(dst);
    let payload = b"RobRoute";
    let mut reply_buf = [0u8; size_of::<ICMP_ECHO_REPLY>() + 64];
    let mut samples = Vec::with_capacity(3);
    for _ in 0..3 {
        let count = unsafe {
            IcmpSendEcho(
                handle,
                dest,
                payload.as_ptr().cast(),
                payload.len() as u16,
                null(),
                reply_buf.as_mut_ptr().cast(),
                reply_buf.len() as u32,
                1500,
            )
        };
        if count > 0 {
            let reply = unsafe { &*(reply_buf.as_ptr().cast::<ICMP_ECHO_REPLY>()) };
            if reply.Status == 0 {
                samples.push((reply.RoundTripTime as u64).max(1));
            }
        }
    }
    unsafe {
        IcmpCloseHandle(handle);
    }
    if samples.is_empty() {
        return None;
    }
    samples.sort_unstable();
    Some(samples[samples.len() / 2])
}
pub fn foreign_vpn(ip: Ipv4Addr) -> bool {
    local_vpn_route() || known_vpn_ip(ip)
}

pub fn question() -> Vec<u8> {
    let mut q = b"\0\0\x01\0\0\x01\0\0\0\0\0\0\x06whoami\x0acloudflare\0\0\x10\0\x03".to_vec();
    OsRng.fill_bytes(&mut q[..2]);
    q
}
pub fn valid_reply(data: &[u8], q: &[u8]) -> bool {
    let want = env!("RR_SERVER_IP").as_bytes();
    data.len() > q.len()
        && data[..2] == q[..2]
        && data[2] & 0x80 != 0
        && data[3] & 15 == 0
        && data[7] > 0
        && data.windows(want.len()).any(|s| s == want)
}
pub fn udp() -> io::Result<()> {
    let s = UdpSocket::bind("0.0.0.0:0")?;
    s.connect("1.1.1.1:53")?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    let q = question();
    s.send(&q)?;
    let mut b = [0; 1536];
    let n = s.recv(&mut b)?;
    if valid_reply(&b[..n], &q) {
        Ok(())
    } else {
        Err(io::Error::other("Выход UDP не подтверждён"))
    }
}
pub fn inner_dns(q: &[u8]) -> Vec<u8> {
    let n = q.len() + 28;
    let mut p = vec![0u8; n];
    p[0] = 0x45;
    p[2..4].copy_from_slice(&(n as u16).to_be_bytes());
    p[8] = 64;
    p[9] = 17;
    p[12..16].copy_from_slice(&crate::packet::local_ip());
    p[16..20].copy_from_slice(&[1, 1, 1, 1]);
    let port = 49152 + ((OsRng.next_u32() as u16) & 0x3fff);
    p[20..22].copy_from_slice(&port.to_be_bytes());
    p[23] = 53;
    p[24..26].copy_from_slice(&((n - 20) as u16).to_be_bytes());
    p[28..].copy_from_slice(q);
    crate::packet::fix(&mut p);
    p
}
