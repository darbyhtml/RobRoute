//! Multi-server catalog: built-in VPS + remote API-pushed servers.cache + optional user servers.conf.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{env, fs, net::Ipv4Addr, path::PathBuf, ptr::null_mut};
use windows_sys::Win32::System::Registry::*;

const REG_KEY: &str = r"Software\RobRoute";
const REG_SERVER: &str = "Server";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub city: String,
    pub code: String,
    pub ip: Ipv4Addr,
    pub wg_port: u16,
    pub cloak_port: u16,
    pub pub_key: [u8; 32],
    pub cloak_psk: Option<[u8; 32]>,
}

pub fn default_ip() -> Ipv4Addr {
    env!("RR_SERVER_IP")
        .trim()
        .parse()
        .unwrap_or(Ipv4Addr::new(198, 51, 100, 10))
}

pub fn parse_hex32(hex: &str) -> Option<[u8; 32]> {
    let s = hex.trim();
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn default_server() -> Server {
    let key: [u8; 32] = STANDARD
        .decode(env!("RR_SERVER_PUB").trim())
        .ok()
        .and_then(|v| v.try_into().ok())
        .unwrap_or([0u8; 32]);
    Server {
        id: "nl".into(),
        name: "Нидерланды".into(),
        city: "Амстердам".into(),
        code: "NL".into(),
        ip: default_ip(),
        wg_port: 51843,
        cloak_port: 443,
        pub_key: key,
        cloak_psk: None,
    }
}

pub fn config_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
            .join("RobRoute")
            .join("servers.conf"),
    )
}

fn cache_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
            .join("RobRoute")
            .join("servers.cache"),
    )
}

pub fn ensure_sample_config() {
    let Some(path) = config_path() else {
        return;
    };
    if path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let sample = "\
# Дополнительные серверы RobRoute (по одному на строку).
# Формат: id | Название | Код страны | IP | WG-порт | Cloak-порт (0 = без) | PublicKey (base64) | CloakPSK (64-hex, опционально)
# Пример:
# de | Германия | DE | 198.51.100.10 | 51843 | 443 | AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=
";
    let _ = fs::write(path, sample);
}

pub fn parse_line(line: &str) -> Option<Server> {
    let s = line.trim();
    if s.is_empty() || s.starts_with('#') {
        return None;
    }
    let parts: Vec<&str> = s.split('|').map(str::trim).collect();
    if parts.len() < 7 || parts.len() > 9 {
        return None;
    }
    let id = parts[0];
    let name = parts[1];
    let code = parts[2].to_ascii_uppercase();
    if id.is_empty() || name.is_empty() || code.len() != 2 || id.eq_ignore_ascii_case("auto") {
        return None;
    }
    let ip: Ipv4Addr = parts[3].parse().ok()?;
    let wg_port: u16 = parts[4].parse().ok()?;
    let cloak_port: u16 = parts[5].parse().ok()?;
    let decoded = STANDARD.decode(parts[6]).ok()?;
    let pub_key: [u8; 32] = decoded.try_into().ok()?;
    if wg_port == 0 {
        return None;
    }
    let cloak_psk = parts.get(7).and_then(|h| parse_hex32(h));
    let city = parts
        .get(8)
        .filter(|c| !c.is_empty())
        .map(|c| (*c).to_owned())
        .unwrap_or_else(|| "Европа".into());
    Some(Server {
        id: id.to_owned(),
        name: name.to_owned(),
        city,
        code,
        ip,
        wg_port,
        cloak_port,
        pub_key,
        cloak_psk,
    })
}

/// Saves the remote server catalog pushed from /api/sync or /api/activate (DPAPI-protected).
pub fn save_remote_cache(list: &[Server]) {
    let Some(path) = cache_path() else {
        return;
    };
    let mut text = String::new();
    for s in list {
        let pub_b64 = STANDARD.encode(s.pub_key);
        let psk_hex = s
            .cloak_psk
            .map(|k| crate::profile::hex_lower(&k))
            .unwrap_or_default();
        text.push_str(&format!(
            "{} | {} | {} | {} | {} | {} | {} | {} | {}\n",
            s.id, s.name, s.code, s.ip, s.wg_port, s.cloak_port, pub_b64, psk_hex, s.city
        ));
    }
    if let Ok(blob) = crate::identity::protect(text.as_bytes()) {
        let _ = crate::identity::write_atomic(&path, &blob);
    }
}

fn load_remote_cache() -> Vec<Server> {
    let Some(path) = cache_path() else {
        return Vec::new();
    };
    let Ok(raw) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(plain) = crate::identity::unprotect(&raw) else {
        return Vec::new();
    };
    let Ok(text) = std::str::from_utf8(&plain) else {
        return Vec::new();
    };
    text.lines().filter_map(parse_line).collect()
}

pub fn clear_remote_cache() {
    if let Some(path) = cache_path() {
        let _ = fs::remove_file(path);
    }
}

pub fn load_all() -> Vec<Server> {
    let mut list = load_remote_cache();
    if list.is_empty() {
        let mut def = default_server();
        if let Some(p) = crate::profile::load() {
            def.cloak_psk = p.cloak_psk;
        }
        list.push(def);
    }
    if let Some(path) = config_path()
        && let Ok(text) = fs::read_to_string(path)
    {
        for line in text.lines() {
            if let Some(srv) = parse_line(line)
                && !list.iter().any(|x| x.id.eq_ignore_ascii_case(&srv.id))
            {
                list.push(srv);
            }
        }
    }
    list
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn load_selected() -> String {
    let mut buf = [0u16; 64];
    let mut cb = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(REG_KEY).as_ptr(),
            wide(REG_SERVER).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut cb,
        )
    };
    if err == 0 && cb >= 2 {
        let len = (cb as usize / 2).saturating_sub(1);
        let s = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
        if !s.is_empty() {
            return s;
        }
    }
    "auto".into()
}

pub fn save_selected(id: &str) -> bool {
    let w = wide(id);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(REG_KEY).as_ptr(),
            wide(REG_SERVER).as_ptr(),
            REG_SZ,
            w.as_ptr().cast(),
            (w.len() * 2) as u32,
        ) == 0
    }
}

#[test]
fn parses_custom_server_lines() {
    assert!(parse_line("# comment").is_none());
    assert!(
        parse_line(
            "auto | Auto | NL | 1.2.3.4 | 51843 | 443 | AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        )
        .is_none()
    );
    let key = STANDARD.encode([7u8; 32]);
    let line = format!("de | Германия | de | 198.51.100.10 | 51843 | 443 | {key}");
    let s = parse_line(&line).unwrap();
    assert_eq!(s.id, "de");
    assert_eq!(s.name, "Германия");
    assert_eq!(s.code, "DE");
    assert_eq!(s.ip, Ipv4Addr::new(198, 51, 100, 10));
    assert_eq!(s.cloak_port, 443);
    assert_eq!(s.pub_key, [7u8; 32]);
}
