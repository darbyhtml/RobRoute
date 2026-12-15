//! Activation, 1-PC HWID binding, live subscription sync, remote server push,
//! pre-send TLS certificate-pinned WinHTTP client, owner HMAC admin client, and diagnostics.
use crate::{
    identity, packet,
    servers::{self, Server},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rand_core::{OsRng, RngCore};
use ring::hmac;
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs, io,
    net::Ipv4Addr,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Networking::WinHttp::*,
    Security::Cryptography::{CERT_CONTEXT, CertFreeCertificateContext},
    Storage::FileSystem::GetVolumeInformationW,
    System::{Registry::*, SystemInformation::GetSystemWindowsDirectoryW},
};

const API_HOST: &str = env!("RR_SERVER_IP");
const API_PORT: u16 = 443;
const API_CERT_PINS: &str = env!("RR_API_PIN");

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Profile {
    pub code: String,
    pub label: String,
    pub tunnel_ip: [u8; 4],
    pub hwid: String,
    pub expires_at: u64,
    pub cloak_psk: Option<[u8; 32]>,
    pub allow_discord: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AdminKeyRow {
    pub code: String,
    pub label: String,
    pub status: String,
    pub ip: String,
    pub days_left: i64,
    pub online: bool,
    pub ago: i64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AdminOverview {
    pub online: u32,
    pub active: u32,
    pub max_active: u32,
    pub new_count: u32,
    pub keys: Vec<AdminKeyRow>,
}

#[derive(Clone, Debug)]
pub enum SyncResult {
    Active {
        profile: Profile,
        days_left: i64,
    },
    Rejected(String),
    Offline,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn reg_hklm_str(subkey: &str, name: &str) -> String {
    let mut buf = [0u16; 128];
    let mut cb = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(subkey).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut cb,
        )
    };
    if err == 0 && cb >= 2 {
        let len = (cb as usize / 2).saturating_sub(1);
        String::from_utf16_lossy(&buf[..len]).trim().to_owned()
    } else {
        String::new()
    }
}

fn system_drive_serial() -> u32 {
    let mut win_dir = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(win_dir.as_mut_ptr(), win_dir.len() as u32) };
    let root = if n >= 3 && win_dir[1] == b':' as u16 {
        vec![win_dir[0], b':' as u16, b'\\' as u16, 0]
    } else {
        wide(r"C:\")
    };
    let mut serial = 0u32;
    unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            null_mut(),
            0,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        );
    }
    serial
}

/// Stable one-way SHA-256 hardware fingerprint (no COMPUTERNAME — survives PC renames!).
pub fn hwid() -> String {
    let guid = reg_hklm_str(r"SOFTWARE\Microsoft\Cryptography", "MachineGuid");
    let hw_prof = reg_hklm_str(
        r"SYSTEM\CurrentControlSet\Control\IDConfigDB\Hardware Profiles\0001",
        "HwProfileGuid",
    );
    let serial = system_drive_serial();
    let mut h = Sha256::new();
    h.update(b"robroute-hwid-v2:");
    h.update(guid.as_bytes());
    h.update(b":");
    h.update(serial.to_le_bytes());
    h.update(b":");
    h.update(hw_prof.as_bytes());
    hex_lower(&h.finalize())
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn parse_pins() -> Vec<[u8; 32]> {
    let mut out = Vec::new();
    for part in API_CERT_PINS.split([',', ';', '\n', ' ']) {
        if let Some(pin) = servers::parse_hex32(part)
            && pin != [0u8; 32]
        {
            out.push(pin);
        }
    }
    out
}

fn check_cert_pin(req: *mut c_void) -> bool {
    let pins = parse_pins();
    if pins.is_empty() {
        return false;
    }
    let mut cert: *const CERT_CONTEXT = null();
    let mut sz = size_of::<*const CERT_CONTEXT>() as u32;
    let ok = unsafe {
        WinHttpQueryOption(
            req,
            WINHTTP_OPTION_SERVER_CERT_CONTEXT,
            (&mut cert as *mut *const CERT_CONTEXT).cast(),
            &mut sz,
        )
    };
    if ok == 0 || cert.is_null() {
        return false;
    }
    let digest: [u8; 32] = unsafe {
        let der = std::slice::from_raw_parts((*cert).pbCertEncoded, (*cert).cbCertEncoded as usize);
        let d = Sha256::digest(der).into();
        CertFreeCertificateContext(cert);
        d
    };
    pins.iter().any(|p| p == &digest)
}

struct PinState {
    verified: AtomicBool,
    failed: AtomicBool,
}

unsafe extern "system" fn pin_status_cb(
    hinternet: *mut c_void,
    ctx: usize,
    status: u32,
    _info: *mut c_void,
    _info_len: u32,
) {
    if status == WINHTTP_CALLBACK_STATUS_SENDING_REQUEST && ctx != 0 {
        let state = unsafe { &*(ctx as *const PinState) };
        if check_cert_pin(hinternet) {
            state.verified.store(true, Relaxed);
        } else {
            state.failed.store(true, Relaxed);
            // Abort BEFORE any HTTP headers or sensitive body bytes leave the PC!
            unsafe {
                WinHttpCloseHandle(hinternet);
            }
        }
    }
}

struct WinHandle(*mut c_void);
impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Certificate-pinned HTTPS request to VPS:443.
/// Verifies exact SHA-256 leaf cert inside SENDING_REQUEST callback BEFORE transmitting any payload.
pub fn https_request_headers(
    method: &str,
    path: &str,
    extra_headers: &str,
    body: Option<&[u8]>,
    max_bytes: usize,
    timeout_ms: i32,
) -> io::Result<(u16, Vec<u8>)> {
    unsafe {
        let sess = WinHandle(WinHttpOpen(
            wide(concat!("RobRoute/", env!("CARGO_PKG_VERSION"))).as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ));
        if sess.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        WinHttpSetTimeouts(sess.0, 5000, 6000, timeout_ms, timeout_ms);
        let conn = WinHandle(WinHttpConnect(sess.0, wide(API_HOST).as_ptr(), API_PORT, 0));
        if conn.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let req = WinHandle(WinHttpOpenRequest(
            conn.0,
            wide(method).as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        ));
        if req.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let sec_flags: u32 = SECURITY_FLAG_IGNORE_UNKNOWN_CA
            | SECURITY_FLAG_IGNORE_CERT_CN_INVALID
            | SECURITY_FLAG_IGNORE_CERT_DATE_INVALID;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_SECURITY_FLAGS,
            (&sec_flags as *const u32).cast(),
            size_of::<u32>() as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }

        let pin_state = Box::new(PinState {
            verified: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let ctx_ptr = (&*pin_state as *const PinState) as usize;
        WinHttpSetStatusCallback(
            req.0,
            Some(pin_status_cb),
            WINHTTP_CALLBACK_STATUS_SENDING_REQUEST,
            0,
        );

        let mut hdr_text = String::new();
        if body.is_some() {
            hdr_text.push_str("Content-Type: application/json\r\n");
        }
        hdr_text.push_str(extra_headers);
        let hdr_w = wide(&hdr_text);
        let (hdr_ptr, hdr_len) = if hdr_text.is_empty() {
            (null(), 0)
        } else {
            (hdr_w.as_ptr(), u32::MAX)
        };
        let (bptr, blen) = match body {
            Some(b) => (b.as_ptr().cast(), b.len() as u32),
            None => (null(), 0),
        };
        let sent_ok = WinHttpSendRequest(req.0, hdr_ptr, hdr_len, bptr, blen, blen, ctx_ptr) != 0;
        if pin_state.failed.load(Relaxed) {
            // Handle was closed inside callback; prevent double-close in WinHandle::drop.
            std::mem::forget(req);
            return Err(io::Error::other("Неверный сертификат сервера (TLS pin)"));
        }
        WinHttpSetStatusCallback(req.0, None, 0, 0);
        if !sent_ok || WinHttpReceiveResponse(req.0, null_mut()) == 0 {
            return Err(io::Error::other("Нет ответа от сервера RobRoute"));
        }
        if !pin_state.verified.load(Relaxed) && !check_cert_pin(req.0) {
            return Err(io::Error::other("Неверный сертификат сервера (TLS pin)"));
        }

        let mut status = 0u32;
        let mut sz = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut sz,
            null_mut(),
        );

        let mut out = Vec::new();
        let mut buf = vec![0u8; 32768];
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(io::Error::last_os_error());
            }
            if avail == 0 {
                break;
            }
            let want = (avail as usize).min(buf.len());
            let mut got = 0u32;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), want as u32, &mut got) == 0 {
                return Err(io::Error::last_os_error());
            }
            if got == 0 {
                break;
            }
            if out.len() + got as usize > max_bytes {
                return Err(io::Error::other("Ответ сервера слишком большой"));
            }
            out.extend_from_slice(&buf[..got as usize]);
        }
        Ok((status as u16, out))
    }
}

pub fn https_request(
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    max_bytes: usize,
    timeout_ms: i32,
) -> io::Result<(u16, Vec<u8>)> {
    https_request_headers(method, path, "", body, max_bytes, timeout_ms)
}

// --- Safe top-level JSON scanner (skips string literals & nested structures!) ---

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn read_json_string(s: &str, start: usize) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.get(start) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = s[start + 1..].char_indices();
    while let Some((off, c)) = chars.next() {
        match c {
            '"' => return Some((out, start + 1 + off + 1)),
            '\\' => {
                let (_, esc) = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            hex.push(chars.next()?.1);
                        }
                        if let Ok(v) = u32::from_str_radix(&hex, 16)
                            && let Some(ch) = char::from_u32(v)
                        {
                            out.push(ch);
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

fn skip_json_value(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    let i = skip_ws(b, start);
    let first = *b.get(i)?;
    match first {
        b'"' => Some(read_json_string(s, i)?.1),
        b'{' | b'[' => {
            let mut depth = 0i32;
            let mut cur = i;
            while cur < b.len() {
                match b[cur] {
                    b'"' => cur = read_json_string(s, cur)?.1,
                    b'{' | b'[' => {
                        depth += 1;
                        cur += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        cur += 1;
                        if depth == 0 {
                            return Some(cur);
                        }
                    }
                    _ => cur += 1,
                }
            }
            None
        }
        _ => {
            let mut cur = i;
            while cur < b.len() && !matches!(b[cur], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
            {
                cur += 1;
            }
            Some(cur)
        }
    }
}

fn find_top_level_value<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let b = s.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    loop {
        i = skip_ws(b, i);
        if b.get(i) == Some(&b'}') || i >= b.len() {
            return None;
        }
        let (k, next) = read_json_string(s, i)?;
        i = skip_ws(b, next);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        let val_end = skip_json_value(s, i)?;
        if k == key {
            return Some(&s[i..val_end]);
        }
        i = skip_ws(b, val_end);
        if b.get(i) == Some(&b',') {
            i += 1;
        }
    }
}

pub fn json_str(json: &str, key: &str) -> Option<String> {
    let raw = find_top_level_value(json, key)?;
    Some(read_json_string(raw, 0)?.0)
}

pub fn json_u64(json: &str, key: &str) -> Option<u64> {
    find_top_level_value(json, key)?.trim().parse().ok()
}

pub fn json_i64(json: &str, key: &str) -> Option<i64> {
    find_top_level_value(json, key)?.trim().parse().ok()
}

pub fn json_bool(json: &str, key: &str) -> Option<bool> {
    match find_top_level_value(json, key)?.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn json_array_objects<'a>(json: &'a str, key: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let Some(arr) = find_top_level_value(json, key) else {
        return out;
    };
    let b = arr.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'[') {
        return out;
    }
    i += 1;
    loop {
        i = skip_ws(b, i);
        if i >= b.len() || b[i] == b']' {
            break;
        }
        if let Some(end) = skip_json_value(arr, i) {
            if arr[i..end].trim_start().starts_with('{') {
                out.push(&arr[i..end]);
            }
            i = skip_ws(b, end);
            if b.get(i) == Some(&b',') {
                i += 1;
            }
        } else {
            break;
        }
    }
    out
}

fn parse_servers_from_json(text: &str) -> Vec<Server> {
    let mut list = Vec::new();
    for obj in json_array_objects(text, "servers") {
        let Some(id) = json_str(obj, "id") else { continue };
        let Some(name) = json_str(obj, "name") else { continue };
        let Some(code) = json_str(obj, "code") else { continue };
        let Some(ip_s) = json_str(obj, "ip") else { continue };
        let Ok(ip) = ip_s.parse::<Ipv4Addr>() else { continue };
        let wg_port = json_u64(obj, "wg_port").unwrap_or(51843) as u16;
        let cloak_port = json_u64(obj, "cloak_port").unwrap_or(443) as u16;
        let Some(pub_s) = json_str(obj, "pub_key") else { continue };
        let Ok(dec) = STANDARD.decode(pub_s.trim()) else { continue };
        let Ok(pub_key) = <[u8; 32]>::try_from(dec) else { continue };
        let cloak_psk = json_str(obj, "cloak_psk").and_then(|h| servers::parse_hex32(&h));
        let city = json_str(obj, "city").unwrap_or_else(|| "Европа".into());
        list.push(Server {
            id,
            name,
            city,
            code: code.to_ascii_uppercase(),
            ip,
            wg_port,
            cloak_port,
            pub_key,
            cloak_psk,
        });
    }
    list
}

fn serialize(p: &Profile) -> String {
    let psk = p.cloak_psk.map(|k| hex_lower(&k)).unwrap_or_default();
    format!(
        "v3\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        p.code,
        p.label.replace('\n', " "),
        Ipv4Addr::from(p.tunnel_ip),
        p.hwid,
        p.expires_at,
        psk,
        if p.allow_discord { "1" } else { "0" }
    )
}

fn deserialize(s: &str) -> Option<Profile> {
    let lines: Vec<&str> = s.lines().collect();
    if lines.len() < 6 || !matches!(lines[0], "v1" | "v2" | "v3") {
        return None;
    }
    let ip: Ipv4Addr = lines[3].trim().parse().ok()?;
    let expires_at: u64 = lines[5].trim().parse().ok()?;
    let cloak_psk = lines.get(6).and_then(|h| servers::parse_hex32(h));
    let allow_discord = match lines.get(7).map(|s| s.trim()) {
        Some("1") => true,
        _ => false,
    };
    Some(Profile {
        code: lines[1].trim().to_owned(),
        label: lines[2].trim().to_owned(),
        tunnel_ip: ip.octets(),
        hwid: lines[4].trim().to_owned(),
        expires_at,
        cloak_psk,
        allow_discord,
    })
}

pub fn save(p: &Profile) -> io::Result<()> {
    let dir = identity::dir()?;
    let blob = identity::protect(serialize(p).as_bytes())?;
    identity::write_atomic(&dir.join("profile.dpapi"), &blob)?;
    packet::set_local_ip(p.tunnel_ip);
    Ok(())
}

pub fn clear() {
    if let Ok(d) = identity::dir() {
        let _ = fs::remove_file(d.join("profile.dpapi"));
    }
}

pub fn days_left(expires_at: u64) -> i64 {
    if expires_at == 0 {
        return -1;
    }
    let now = now_unix();
    if expires_at <= now {
        return 0;
    }
    ((expires_at - now + 86399) / 86400) as i64
}

pub fn load() -> Option<Profile> {
    let my_hwid = hwid();
    let dir = identity::dir().ok()?;
    let path = dir.join("profile.dpapi");
    if let Ok(raw) = fs::read(&path)
        && let Ok(plain) = identity::unprotect(&raw)
        && let Ok(text) = std::str::from_utf8(&plain)
        && let Some(mut p) = deserialize(text)
    {
        if p.hwid != my_hwid {
            if has_admin_token() {
                p.hwid = my_hwid;
                let _ = save(&p);
            } else {
                return None;
            }
        }
        if p.expires_at > 0 && now_unix() > p.expires_at {
            return None;
        }
        packet::set_local_ip(p.tunnel_ip);
        return Some(p);
    }
    None
}

/// Smart invite code extractor: finds ROB-XXXX-XXXX anywhere inside a pasted Telegram message
/// without ever getting fooled by the word "RobRoute"!
pub fn extract_code(input: &str) -> String {
    let upper = input.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let is_boundary_before = |idx: usize| -> bool {
        idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric()
    };
    let is_boundary_after = |idx: usize| -> bool {
        idx >= bytes.len() || !bytes[idx].is_ascii_alphanumeric()
    };
    // Pass 1: strict hyphenated ROB-XXXX-XXXX token with word boundaries
    for (i, _) in upper.char_indices() {
        if upper[i..].starts_with("ROB-") && is_boundary_before(i) && i + 13 <= bytes.len() {
            let s = &bytes[i..i + 13];
            if s[8] == b'-'
                && s[4..8].iter().all(|b| b.is_ascii_alphanumeric())
                && s[9..13].iter().all(|b| b.is_ascii_alphanumeric())
                && is_boundary_after(i + 13)
            {
                return upper[i..i + 13].to_owned();
            }
        }
    }
    // Pass 2: compact ROBXXXXXXXX (11 alnum chars, explicitly ignoring "ROBROUTE...")
    for (i, _) in upper.char_indices() {
        if upper[i..].starts_with("ROB")
            && !upper[i..].starts_with("ROBROUTE")
            && is_boundary_before(i)
            && i + 11 <= bytes.len()
        {
            let s = &bytes[i..i + 11];
            if s[3..11].iter().all(|b| b.is_ascii_alphanumeric()) && is_boundary_after(i + 11) {
                return format!("ROB-{}-{}", &upper[i + 3..i + 7], &upper[i + 7..i + 11]);
            }
        }
    }
    format_code(input)
}

pub fn format_code(input: &str) -> String {
    let clean: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(11)
        .collect();
    if clean.starts_with("ROB") {
        let rest = &clean[3..];
        if rest.len() > 4 {
            format!("ROB-{}-{}", &rest[..4], &rest[4..rest.len().min(8)])
        } else if !rest.is_empty() {
            format!("ROB-{rest}")
        } else {
            clean
        }
    } else {
        clean
    }
}

pub fn activate(raw_code: &str) -> Result<Profile, String> {
    let code = extract_code(raw_code);
    if code.len() < 8 {
        return Err("Введи ключ вида ROB-XXXX-XXXX".into());
    }
    let pubkey = identity::init().map_err(|e| format!("Ошибка создания ключа ПК: {e}"))?;
    let my_hwid = hwid();
    let payload = format!(
        "{{\"code\":\"{code}\",\"hwid\":\"{my_hwid}\",\"pubkey\":\"{pubkey}\"}}"
    );
    let (status, resp) =
        https_request("POST", "/api/activate", Some(payload.as_bytes()), 32768, 10000)
            .map_err(|e| format!("{e}"))?;
    let text = String::from_utf8_lossy(&resp);
    if status != 200 || json_bool(&text, "ok") != Some(true) {
        let msg = json_str(&text, "error").unwrap_or_else(|| format!("Ошибка активации ({status})"));
        return Err(msg);
    }
    let ip_str = json_str(&text, "tunnel_ip").ok_or("Сервер не выдал адрес")?;
    let ip: Ipv4Addr = ip_str.parse().map_err(|_| "Неверный адрес от сервера")?;
    let label = json_str(&text, "label").unwrap_or_else(|| "Друг".into());
    let expires_at = json_u64(&text, "expires_at").unwrap_or(0);
    let cloak_psk = json_str(&text, "cloak_psk").and_then(|h| servers::parse_hex32(&h));
    let allow_discord = json_bool(&text, "allow_discord").unwrap_or(false);
    let remote_srvs = parse_servers_from_json(&text);
    if !remote_srvs.is_empty() {
        servers::save_remote_cache(&remote_srvs);
    }
    let prof = Profile {
        code,
        label,
        tunnel_ip: ip.octets(),
        hwid: my_hwid,
        expires_at,
        cloak_psk,
        allow_discord,
    };
    save(&prof).map_err(|e| format!("Не удалось сохранить профиль: {e}"))?;
    Ok(prof)
}

/// Live subscription sync: refreshes expiry, secret cloak_psk, remote servers, and detects revokes!
pub fn sync_profile(current: &Profile) -> SyncResult {
    let Ok(pubkey) = identity::public_key_b64() else {
        return SyncResult::Offline;
    };
    let payload = format!(
        "{{\"code\":\"{}\",\"hwid\":\"{}\",\"pubkey\":\"{}\"}}",
        current.code, current.hwid, pubkey
    );
    let extra = admin_token()
        .map(|secret| sign_admin_headers("POST", "/api/sync", &payload, &secret))
        .unwrap_or_default();
    let Ok((status, resp)) = https_request_headers(
        "POST",
        "/api/sync",
        &extra,
        Some(payload.as_bytes()),
        32768,
        7000,
    ) else {
        return SyncResult::Offline;
    };
    let text = String::from_utf8_lossy(&resp);
    if status != 200 {
        return SyncResult::Offline;
    }
    if json_bool(&text, "ok") != Some(true) {
        let reason = json_str(&text, "error").unwrap_or_else(|| "Доступ по ключу закрыт".into());
        return SyncResult::Rejected(reason);
    }
    let mut updated = current.clone();
    if let Some(l) = json_str(&text, "label") {
        updated.label = l;
    }
    if let Some(exp) = json_u64(&text, "expires_at") {
        updated.expires_at = exp;
    }
    if let Some(ip_s) = json_str(&text, "tunnel_ip")
        && let Ok(ip) = ip_s.parse::<Ipv4Addr>()
    {
        updated.tunnel_ip = ip.octets();
    }
    if let Some(psk) = json_str(&text, "cloak_psk").and_then(|h| servers::parse_hex32(&h)) {
        updated.cloak_psk = Some(psk);
    }
    if let Some(ad) = json_bool(&text, "allow_discord") {
        updated.allow_discord = ad;
    }
    let remote_srvs = parse_servers_from_json(&text);
    if !remote_srvs.is_empty() {
        servers::save_remote_cache(&remote_srvs);
    }
    let _ = save(&updated);
    let left = json_i64(&text, "days_left").unwrap_or_else(|| days_left(updated.expires_at));
    SyncResult::Active {
        profile: updated,
        days_left: left,
    }
}

// --- Owner-only HMAC-SHA256 Admin Client (invisible to friends without admin-token.dpapi) ---

fn admin_token() -> Option<Vec<u8>> {
    let path = identity::dir().ok()?.join("admin-token.dpapi");
    let raw = fs::read(path).ok()?;
    let plain = identity::unprotect(&raw).ok()?;
    (plain.len() == 32).then(|| plain.to_vec())
}

pub fn has_admin_token() -> bool {
    admin_token().is_some()
}

fn sign_admin_headers(method: &str, path: &str, body: &str, secret: &[u8]) -> String {
    let ts = now_unix().to_string();
    let mut n_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut n_bytes);
    let nonce = hex_lower(&n_bytes);
    let body_hash = hex_lower(&Sha256::digest(body.as_bytes()));
    let canonical = format!("{method}|{path}|{ts}|{nonce}|{body_hash}");
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let sig = hex_lower(hmac::sign(&key, canonical.as_bytes()).as_ref());
    format!("X-RR-Ts: {ts}\r\nX-RR-Nonce: {nonce}\r\nX-RR-Sig: {sig}\r\n")
}

fn admin_post(path: &str, body: &str) -> Result<String, String> {
    let secret = admin_token().ok_or("Нет ключа администратора")?;
    let headers = sign_admin_headers("POST", path, body, &secret);
    let (status, resp) =
        https_request_headers("POST", path, &headers, Some(body.as_bytes()), 131072, 10000)
            .map_err(|e| format!("{e}"))?;
    let text = String::from_utf8_lossy(&resp).into_owned();
    if status != 200 || json_bool(&text, "ok") != Some(true) {
        let err = json_str(&text, "error").unwrap_or_else(|| format!("Ошибка ({status})"));
        return Err(err);
    }
    Ok(text)
}

pub fn admin_overview() -> Result<AdminOverview, String> {
    let text = admin_post("/api/admin/overview", "{}")?;
    let mut keys = Vec::new();
    for obj in json_array_objects(&text, "keys") {
        let Some(code) = json_str(obj, "code") else { continue };
        keys.push(AdminKeyRow {
            code,
            label: json_str(obj, "label").unwrap_or_default(),
            status: json_str(obj, "status").unwrap_or_default(),
            ip: json_str(obj, "ip").unwrap_or_default(),
            days_left: json_i64(obj, "days_left").unwrap_or(-1),
            online: json_bool(obj, "online").unwrap_or(false),
            ago: json_i64(obj, "ago").unwrap_or(-1),
        });
    }
    Ok(AdminOverview {
        online: json_u64(&text, "online").unwrap_or(0) as u32,
        active: json_u64(&text, "active").unwrap_or(0) as u32,
        max_active: json_u64(&text, "max_active").unwrap_or(50) as u32,
        new_count: json_u64(&text, "new_count").unwrap_or(0) as u32,
        keys,
    })
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' | '\t' => out.push(' '),
            c if (c as u32) < 0x20 => (),
            c => out.push(c),
        }
    }
    out
}

pub fn admin_create(label: &str, max_days: u32) -> Result<String, String> {
    let body = format!(
        "{{\"label\":\"{}\",\"max_days\":{max_days}}}",
        escape_json(label.trim())
    );
    let text = admin_post("/api/admin/create", &body)?;
    json_str(&text, "code").ok_or_else(|| "Сервер не вернул ключ".into())
}

pub fn admin_extend(code: &str, days: u32) -> Result<(), String> {
    let body = format!("{{\"code\":\"{}\",\"days\":{days}}}", escape_json(code));
    admin_post("/api/admin/extend", &body).map(|_| ())
}

pub fn admin_revoke(code: &str) -> Result<(), String> {
    let body = format!("{{\"code\":\"{}\"}}", escape_json(code));
    admin_post("/api/admin/revoke", &body).map(|_| ())
}

pub fn admin_reset_pc(code: &str) -> Result<(), String> {
    let body = format!("{{\"code\":\"{}\"}}", escape_json(code));
    admin_post("/api/admin/reset-pc", &body).map(|_| ())
}

/// Builds a compact, secret-free diagnostic snippet for 1-click friend support.
pub fn build_diagnostics(
    code: &str,
    days_left: i64,
    server: &str,
    game: &str,
    mode_str: &str,
    prefs: u32,
    ping: u64,
    jitter: u64,
    loss: u64,
    sent: u64,
    recv: u64,
    rescued: u64,
    discord_flag: Option<bool>,
) -> String {
    let masked = if code.len() >= 9 {
        format!("{}****", &code[..code.len() - 4])
    } else {
        "none".into()
    };
    let term = if days_left < 0 {
        "∞".into()
    } else {
        format!("{days_left}д")
    };
    let discord_s = match discord_flag {
        Some(on) => format!(" Discord={}", on as u8),
        None => String::new(),
    };
    let mut out = format!(
        "RobRoute v{} | ключ: {masked} ({term}) | сервер: {server} | игра: {game}\n\
         Статус: {mode_str} | пинг: {ping} мс ±{jitter} | потери: {loss}% | ↑{sent} ↓{recv} | спасено: {rescued}\n\
         Флаги: EU={} DPI={} Анти-потери={} Авто={}{discord_s}\n",
        env!("CARGO_PKG_VERSION"),
        (prefs & 8 != 0) as u8,
        (prefs & 16 != 0) as u8,
        (prefs & 64 != 0) as u8,
        (prefs & 32 != 0) as u8,
    );
    let errs = identity::recent_errors();
    if errs.is_empty() {
        out.push_str("Ошибки: нет\n");
    } else {
        out.push_str("Последние ошибки:\n");
        for line in errs.iter().rev().take(3) {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn smart_code_extraction_and_safe_json_parsing() {
    assert_eq!(extract_code("rob7x9km2q4"), "ROB-7X9K-M2Q4");
    assert_eq!(
        extract_code("Привет! Вот твой ключ: ROB-7X9K-M2Q4, скачай установщик"),
        "ROB-7X9K-M2Q4"
    );
    assert_eq!(
        extract_code("Привет! Скачай RobRoute-Setup.exe и введи ключ ROB-7X9K-M2Q4"),
        "ROB-7X9K-M2Q4"
    );
    assert_eq!(
        extract_code("Скачай RobRoute, твой код rob9p2wl5t8!"),
        "ROB-9P2W-L5T8"
    );
    assert_eq!(hwid().len(), 64);
    // Ensure top-level JSON scanner is NOT fooled by fake keys inside string values!
    let spoof = r#"{"label": "Вася \"expires_at\":1", "ok": true, "expires_at": 1799999999}"#;
    assert_eq!(json_bool(spoof, "ok"), Some(true));
    assert_eq!(json_u64(spoof, "expires_at"), Some(1799999999));
}
