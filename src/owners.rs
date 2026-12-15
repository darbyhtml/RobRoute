use crate::packet::Flow;
use std::{
    env,
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE},
    NetworkManagement::IpHelper::*,
    System::{
        Com::CoTaskMemFree,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::*,
    },
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    None,
    Game,
    Discord,
}

fn local_app_data() -> Option<PathBuf> {
    let mut ptr = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut ptr) };
    if !ptr.is_null() {
        let res = if hr == 0 {
            let mut len = 0usize;
            unsafe {
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                Some(PathBuf::from(OsString::from_wide(
                    std::slice::from_raw_parts(ptr, len),
                )))
            }
        } else {
            None
        };
        unsafe {
            CoTaskMemFree(ptr.cast());
        }
        if res.is_some() {
            return res;
        }
    }
    env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// Normalized lowercase directory prefixes (with trailing `\`) for Discord & Vesktop installs.
/// Matches auto-updating `app-1.0.xxxx\Discord.exe` and `Update.exe` without matching `DiscordEvil\`.
pub fn discord_dirs() -> Vec<String> {
    let Some(base_raw) = local_app_data() else {
        return Vec::new();
    };
    let canon = base_raw.canonicalize().unwrap_or(base_raw);
    let s = canon.to_string_lossy();
    let base = s.strip_prefix(r"\\?\").unwrap_or(&s).trim_end_matches('\\').to_lowercase();
    [
        format!(r"{base}\discord\"),
        format!(r"{base}\discordptb\"),
        format!(r"{base}\discordcanary\"),
        format!(r"{base}\vesktop\"),
        format!(r"{base}\programs\vesktop\"),
    ]
    .into_iter()
    .collect()
}

pub(crate) fn is_discord_image(img_path: &str, dirs: &[String]) -> bool {
    if dirs.is_empty() {
        return false;
    }
    let clean = img_path.strip_prefix(r"\\?\").unwrap_or(img_path).to_lowercase();
    if !dirs.iter().any(|d| clean.starts_with(d)) {
        return false;
    }
    let fname = clean.rsplit('\\').next().unwrap_or("");
    matches!(
        fname,
        "discord.exe"
            | "discordptb.exe"
            | "discordcanary.exe"
            | "vesktop.exe"
            | "update.exe"
            | "updater_bootstrap.exe"
            | "updater_launcher.exe"
    )
}

pub fn classify(pid: u32, game: Option<&Path>, discord_dirs: &[String]) -> MatchKind {
    if pid == 0 {
        return MatchKind::None;
    }
    let Some(img) = image(pid) else {
        return MatchKind::None;
    };
    if game.is_some_and(|g| img.eq_ignore_ascii_case(g.as_os_str())) {
        return MatchKind::Game;
    }
    if !discord_dirs.is_empty() && is_discord_image(&img.to_string_lossy(), discord_dirs) {
        return MatchKind::Discord;
    }
    MatchKind::None
}

pub fn image(pid: u32) -> Option<OsString> {
    let mut path = [0u16; 2048];
    let mut len = path.len() as u32;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        (ok != 0).then(|| OsString::from_wide(&path[..len as usize]))
    }
}
pub fn matches(pid: u32, target: &Path) -> bool {
    pid > 0 && image(pid).is_some_and(|p| p.eq_ignore_ascii_case(target.as_os_str()))
}
/// Fast process check: scans TH32CS_SNAPPROCESS by filename first (0-1 OpenProcess instead of ~250).
pub fn is_running(target: &Path) -> bool {
    let Some(want_name) = target.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let want_u16: Vec<u16> = want_name.encode_utf16().collect();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                if len == want_u16.len()
                    && pe.szExeFile[..len]
                        .iter()
                        .zip(&want_u16)
                        .all(|(&a, &b)| (a as u32).eq_ignore_ascii_case_u16(b))
                    && matches(pe.th32ProcessID, target)
                {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}
trait AsciiU16 {
    fn eq_ignore_ascii_case_u16(self, other: u16) -> bool;
}
impl AsciiU16 for u32 {
    #[inline]
    fn eq_ignore_ascii_case_u16(self, other: u16) -> bool {
        let a = self as u16;
        if a == other {
            return true;
        }
        if a < 128 && other < 128 {
            return (a as u8).eq_ignore_ascii_case(&(other as u8));
        }
        false
    }
}
// On Windows, ports are in network order in the low WORD of each table field.
// A shared port is never enough to claim that a packet belongs to the game.
fn unique(pids: impl Iterator<Item = u32>) -> Option<u32> {
    let mut one = None;
    for pid in pids {
        if pid == 0 || one.is_some_and(|p| p != pid) {
            return None;
        }
        one = Some(pid);
    }
    one
}

/// Short-lived snapshot cache of Windows TCP/UDP owner tables (single-threaded, zero mutexes).
/// Cuts kernel NSI table dumps dramatically during background SYN / UDP bursts while still
/// refreshing immediately on cache misses so brand-new game sockets are never missed.
#[derive(Default)]
pub struct OwnerTables {
    tcp4: Vec<u32>,
    tcp4_at: Option<std::time::Instant>,
    tcp6: Vec<u32>,
    tcp6_at: Option<std::time::Instant>,
    udp4: Vec<u32>,
    udp4_at: Option<std::time::Instant>,
    udp6: Vec<u32>,
    udp6_at: Option<std::time::Instant>,
}

const TABLE_TTL: std::time::Duration = std::time::Duration::from_millis(80);

impl OwnerTables {
    pub fn owner(&mut self, f: Flow, now: std::time::Instant) -> Option<u32> {
        if f.proto == 6 {
            let a = lookup_cached(f, false, true, &mut self.tcp4, &mut self.tcp4_at, now)?;
            if a.is_some() {
                return a;
            }
            let b = lookup_cached(f, true, true, &mut self.tcp6, &mut self.tcp6_at, now)
                .unwrap_or(None);
            return unique(a.into_iter().chain(b));
        }
        let a = lookup_cached(f, false, false, &mut self.udp4, &mut self.udp4_at, now)?;
        let b = lookup_cached(f, true, false, &mut self.udp6, &mut self.udp6_at, now)
            .unwrap_or(None);
        unique(a.into_iter().chain(b))
    }
}

fn fetch_table(buf: &mut Vec<u32>, v6: bool, tcp: bool) -> bool {
    let family = if v6 { 23 } else { 2 };
    if buf.is_empty() {
        buf.resize(4096, 0);
    }
    for _ in 0..3 {
        let mut len = (buf.len() * 4) as u32;
        let error = unsafe {
            if tcp {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut len,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            } else {
                GetExtendedUdpTable(
                    buf.as_mut_ptr().cast(),
                    &mut len,
                    0,
                    family,
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            }
        };
        if error == ERROR_INSUFFICIENT_BUFFER && len <= 4_194_304 {
            buf.resize(len as usize / 4 + 256, 0);
            continue;
        }
        return error == 0;
    }
    false
}

fn scan_table(f: Flow, buf: &[u32], v6: bool, tcp: bool) -> Option<Option<u32>> {
    let entry = match (v6, tcp) {
        (true, true) => 14,
        (true, false) => 7,
        (false, true) => 6,
        (false, false) => 3,
    };
    let count = *buf.first()? as usize;
    let rows = buf.get(1..1 + count * entry)?.chunks_exact(entry);
    let local = u32::from_ne_bytes(f.local);
    let port = f.port.to_be() as u32;
    let mut candidates = rows.filter_map(|r| {
        if v6 {
            let mapped = r[..3] == [0, 0, 0xffff0000] && r[3] == local;
            if r[5] & 0xffff != port {
                return None;
            }
            if tcp {
                (mapped
                    && r[6..9] == [0, 0, 0xffff0000]
                    && r[9] == u32::from_ne_bytes(f.remote)
                    && r[11] & 0xffff == f.peer.to_be() as u32
                    && r[12] != 11)
                    .then_some(r[13])
            } else {
                (mapped || r[..4] == [0; 4]).then_some(r[6])
            }
        } else if tcp {
            (r[1] == local
                && r[2] & 0xffff == port
                && r[3] == u32::from_ne_bytes(f.remote)
                && r[4] & 0xffff == f.peer.to_be() as u32
                && r[0] != 11)
                .then_some(r[5])
        } else {
            ((r[0] == 0 || r[0] == local) && r[1] & 0xffff == port).then_some(r[2])
        }
    });
    let Some(pid) = candidates.next() else {
        return Some(None);
    };
    if pid == 0 || candidates.any(|other| other != pid) {
        return None;
    }
    Some(Some(pid))
}

fn lookup_cached(
    f: Flow,
    v6: bool,
    tcp: bool,
    buf: &mut Vec<u32>,
    fetched_at: &mut Option<std::time::Instant>,
    now: std::time::Instant,
) -> Option<Option<u32>> {
    let fresh = fetched_at.is_some_and(|t| now.saturating_duration_since(t) < TABLE_TTL);
    if fresh {
        match scan_table(f, buf, v6, tcp) {
            Some(Some(pid)) => return Some(Some(pid)),
            None => return None,
            Some(None) => {} // Miss: refresh once so brand-new game sockets are never missed.
        }
    }
    if !fetch_table(buf, v6, tcp) {
        *fetched_at = None;
        return None;
    }
    *fetched_at = Some(now);
    scan_table(f, buf, v6, tcp)
}
#[cfg(test)]
pub fn owner(f: Flow, _buf: &mut Vec<u32>) -> Option<u32> {
    OwnerTables::default().owner(f, std::time::Instant::now())
}
#[test]
fn shared_udp_is_not_attributed() {
    assert_eq!(unique([8, 3].into_iter()), None);
    assert_eq!(unique([7, 7].into_iter()), Some(7));
    assert_eq!(unique([0].into_iter()), None)
}
