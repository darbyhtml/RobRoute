//! Ed25519 cryptographically signed auto-updater for RobRoute 1.1.
//! - Signs version + sha256 + size + sha256(notes) (prevents note spoofing)
//! - Launches new binary with `--updated <old_pid>` so there is ZERO FindWindowW race!
//! - Updates Windows Uninstall DisplayVersion registry entry cleanly.
use crate::{identity, profile};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use sha2::{Digest, Sha256};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
        Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    },
};

const RELEASE_PUB_B64: &str = env!("RR_RELEASE_PUB");
const UNINST_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RobRoute";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ReleaseInfo {
    pub version: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
    pub sig: String,
}

fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let parts: Vec<&str> = s.trim().trim_start_matches('v').split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    Some((
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ))
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    matches!(
        (parse_semver(remote), parse_semver(current)),
        (Some(r), Some(c)) if r > c
    )
}

fn canonical_msg_v2(version: &str, sha256: &str, size: u64, notes: &str) -> String {
    let notes_hash = profile::hex_lower(&Sha256::digest(notes.as_bytes()));
    format!("robroute-release-v2|{version}|{sha256}|{size}|{notes_hash}")
}

fn canonical_msg_v1(version: &str, sha256: &str, size: u64) -> String {
    format!("robroute-release-v1|{version}|{sha256}|{size}")
}

fn verify_sig_with(pub_bytes: &[u8], rel: &ReleaseInfo) -> bool {
    if pub_bytes.len() != 32 || pub_bytes.iter().all(|&b| b == 0) {
        return false;
    }
    let Ok(sig_bytes) = STANDARD.decode(rel.sig.trim()) else {
        return false;
    };
    let key = UnparsedPublicKey::new(&ED25519, pub_bytes);
    let m2 = canonical_msg_v2(&rel.version, &rel.sha256, rel.size, &rel.notes);
    if key.verify(m2.as_bytes(), &sig_bytes).is_ok() {
        return true;
    }
    let m1 = canonical_msg_v1(&rel.version, &rel.sha256, rel.size);
    key.verify(m1.as_bytes(), &sig_bytes).is_ok()
}

pub fn verify_signature(rel: &ReleaseInfo) -> bool {
    let Ok(pub_bytes) = STANDARD.decode(RELEASE_PUB_B64.trim()) else {
        return false;
    };
    verify_sig_with(&pub_bytes, rel)
}

/// Waits for the old RobRoute PID to exit after self-update so cleanup & single-instance never race.
pub fn wait_for_old_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 6000);
            CloseHandle(h);
        }
    }
}

pub fn cleanup_old() {
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let _ = fs::remove_file(dir.join("RobRoute.old.exe"));
        let _ = fs::remove_file(dir.join("RobRoute.new.exe"));
    }
}

pub fn check_update() -> Option<ReleaseInfo> {
    let (status, body) = profile::https_request("GET", "/api/version", None, 16384, 5000).ok()?;
    if status != 200 {
        return None;
    }
    let text = std::str::from_utf8(&body).ok()?;
    let rel = ReleaseInfo {
        version: profile::json_str(text, "version")?,
        sha256: profile::json_str(text, "sha256")?.to_ascii_lowercase(),
        size: profile::json_u64(text, "size")?,
        notes: profile::json_str(text, "notes").unwrap_or_default(),
        sig: profile::json_str(text, "sig")?,
    };
    if !is_newer(&rel.version, env!("CARGO_PKG_VERSION")) {
        return None;
    }
    if rel.sha256.len() != 64 || rel.size < 100_000 || rel.size > 32 * 1024 * 1024 {
        return None;
    }
    verify_signature(&rel).then_some(rel)
}

fn update_uninstall_version(ver: &str) {
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let v = wide(ver);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(UNINST_KEY).as_ptr(),
            wide("DisplayVersion").as_ptr(),
            REG_SZ,
            v.as_ptr().cast(),
            (v.len() * 2) as u32,
        );
    }
}

pub fn download_and_apply(rel: &ReleaseInfo) -> Result<(), String> {
    if !verify_signature(rel) {
        return Err("Подпись обновления не прошла проверку".into());
    }
    let exe = env::current_exe().map_err(|e| format!("Путь к программе: {e}"))?;
    let dir = exe.parent().ok_or("Неизвестная папка установки")?;
    let (status, bytes) =
        profile::https_request("GET", "/downloads/RobRoute.exe", None, 32 * 1024 * 1024, 60000)
            .map_err(|e| format!("Ошибка загрузки: {e}"))?;
    if status != 200 {
        return Err(format!("Сервер вернул код {status}"));
    }
    if bytes.len() as u64 != rel.size {
        return Err("Размер обновления не совпадает".into());
    }
    let actual_hash = profile::hex_lower(&Sha256::digest(&bytes));
    if actual_hash != rel.sha256 {
        return Err("Контрольная сумма обновления не совпадает".into());
    }
    let new_path = dir.join("RobRoute.new.exe");
    let old_path = dir.join("RobRoute.old.exe");
    fs::write(&new_path, &bytes).map_err(|e| format!("Нет прав записи в папку: {e}"))?;
    let _ = fs::remove_file(&old_path);
    fs::rename(&exe, &old_path).map_err(|e| {
        let _ = fs::remove_file(&new_path);
        format!("Не удалось заменить файл: {e}")
    })?;
    if let Err(e) = fs::rename(&new_path, &exe) {
        let _ = fs::rename(&old_path, &exe);
        return Err(format!("Не удалось завершить обновление: {e}"));
    }
    let my_pid = std::process::id().to_string();
    if let Err(e) = Command::new(&exe).args(["--updated", &my_pid]).spawn() {
        let _ = fs::remove_file(&exe);
        let _ = fs::rename(&old_path, &exe);
        return Err(format!("Не удалось запустить новую версию: {e}"));
    }
    update_uninstall_version(&rel.version);
    Ok(())
}

fn signing_key_path() -> io::Result<PathBuf> {
    Ok(identity::dir()?.join("release-signing.dpapi"))
}

pub fn gen_release_key() -> io::Result<String> {
    let path = signing_key_path()?;
    if path.exists() {
        let raw = identity::unprotect(&fs::read(&path)?)?;
        let kp = Ed25519KeyPair::from_pkcs8(&raw)
            .map_err(|_| io::Error::other("Неверный ключ подписи"))?;
        return Ok(STANDARD.encode(kp.public_key().as_ref()));
    }
    let rng = SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| io::Error::other("Не удалось создать ключ Ed25519"))?;
    let kp = Ed25519KeyPair::from_pkcs8(doc.as_ref())
        .map_err(|_| io::Error::other("Ошибка проверки Ed25519"))?;
    let protected = identity::protect(doc.as_ref())?;
    identity::write_atomic(&path, &protected)?;
    Ok(STANDARD.encode(kp.public_key().as_ref()))
}

pub fn sign_release(exe_path: &Path, version: &str, notes: &str) -> io::Result<String> {
    if parse_semver(version).is_none() {
        return Err(io::Error::other("Версия должна быть вида X.Y.Z"));
    }
    let raw_key = identity::unprotect(&fs::read(signing_key_path()?)?)?;
    let kp = Ed25519KeyPair::from_pkcs8(&raw_key)
        .map_err(|_| io::Error::other("Не удалось прочитать ключ подписи"))?;
    let bytes = fs::read(exe_path)?;
    let size = bytes.len() as u64;
    let sha256 = profile::hex_lower(&Sha256::digest(&bytes));
    let clean_notes: String = notes
        .chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c })
        .collect();
    let msg = canonical_msg_v2(version, &sha256, size, &clean_notes);
    let sig = STANDARD.encode(kp.sign(msg.as_bytes()).as_ref());
    let esc_notes = clean_notes.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!(
        "{{\n  \"version\": \"{version}\",\n  \"sha256\": \"{sha256}\",\n  \"size\": {size},\n  \"notes\": \"{esc_notes}\",\n  \"sig\": \"{sig}\"\n}}\n"
    ))
}

#[test]
fn ed25519_release_signature_v2_and_semver_work() {
    assert!(is_newer("1.1.0", "1.0.0"));
    assert!(is_newer("1.0.2", "1.0.1"));
    assert!(!is_newer("1.0.0", "1.0.0"));
    assert!(!is_newer("1.0.1.9", "1.0.0"));

    let rng = SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
    let sha = "a".repeat(64);
    let notes = "Анимации и админка";
    let msg = canonical_msg_v2("1.1.0", &sha, 1_234_567, notes);
    let sig = STANDARD.encode(kp.sign(msg.as_bytes()).as_ref());
    let mut rel = ReleaseInfo {
        version: "1.1.0".into(),
        sha256: sha,
        size: 1_234_567,
        notes: notes.into(),
        sig,
    };
    assert!(verify_sig_with(kp.public_key().as_ref(), &rel));
    // Tampering with release notes must invalidate the Ed25519 signature!
    rel.notes = "Фишинговый текст".into();
    assert!(!verify_sig_with(kp.public_key().as_ref(), &rel));
}
