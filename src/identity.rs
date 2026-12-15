use base64::{Engine, engine::general_purpose::STANDARD};
use boringtun::x25519::{PublicKey, StaticSecret};
use rand_core::OsRng;
use std::{
    env, fs, io,
    io::Write,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
        CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
};
use zeroize::Zeroizing;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn dir() -> io::Result<PathBuf> {
    let d =
        PathBuf::from(env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA"))?)
            .join("RobRoute");
    fs::create_dir_all(&d)?;
    Ok(d)
}

/// Atomic file replacement on Windows using MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH).
pub fn write_atomic(dst: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dst.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    let ok = unsafe {
        MoveFileExW(
            wide(&tmp.to_string_lossy()).as_ptr(),
            wide(&dst.to_string_lossy()).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        let err = io::Error::last_os_error();
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Keeps a 5-entry timestamped ring buffer of recent errors for 1-click support diagnostics.
pub fn log_error(step: &str, err: &io::Error) {
    if let Ok(d) = dir() {
        let log_path = d.join("errors.log");
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|x| x.as_secs())
            .unwrap_or(0);
        let mut lines: Vec<String> = fs::read_to_string(&log_path)
            .unwrap_or_default()
            .lines()
            .map(ToOwned::to_owned)
            .collect();
        lines.push(format!("[{ts}] {step}: {err}"));
        if lines.len() > 5 {
            let drain = lines.len() - 5;
            lines.drain(..drain);
        }
        let body = format!("{}\n", lines.join("\n"));
        let _ = fs::write(&log_path, &body);
        let _ = fs::write(d.join("last_error.txt"), format!("{step}: {err}\n"));
    }
}

pub fn recent_errors() -> Vec<String> {
    let Ok(d) = dir() else {
        return Vec::new();
    };
    fs::read_to_string(d.join("errors.log"))
        .unwrap_or_default()
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

pub fn clear_error() {
    if let Ok(d) = dir() {
        let _ = fs::remove_file(d.join("last_error.txt"));
    }
}

fn crypt(data: &[u8], encrypt: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut _,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // Machine-scoped DPAPI survives Windows 11 user-DPAPI masterkey rotations on reboot;
    // file access is restricted to owner/admins via NTFS ACLs on %LOCALAPPDATA%\RobRoute.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN | CRYPTPROTECT_LOCAL_MACHINE,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(buf.to_vec());
        zeroize::Zeroize::zeroize(buf);
        LocalFree(out.pbData.cast());
        Ok(copy)
    }
}

pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    Ok(crypt(data, true)?.to_vec())
}
pub fn unprotect(data: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    crypt(data, false)
}
pub fn public_key_b64() -> io::Result<String> {
    Ok(STANDARD.encode(PublicKey::from(&key()?).as_bytes()))
}
pub fn key() -> io::Result<StaticSecret> {
    let data = crypt(&fs::read(dir()?.join("client.dpapi"))?, false)?;
    let mut bytes = Zeroizing::new([0u8; 32]);
    if data.len() != 32 {
        return Err(io::Error::other("Повреждён ключ"));
    }
    bytes.copy_from_slice(&data);
    Ok(StaticSecret::from(*bytes))
}
fn write_fresh_key(overwrite: bool) -> io::Result<String> {
    let d = dir()?;
    let path = d.join("client.dpapi");
    if overwrite || !path.try_exists()? {
        let private = StaticSecret::random_from_rng(OsRng);
        let data = crypt(private.as_bytes(), true)?;
        let check = crypt(&data, false)?;
        if check.as_slice() != private.as_bytes() {
            return Err(io::Error::other("Проверка ключа не прошла"));
        }
        write_atomic(&path, &data)?;
    }
    Ok(STANDARD.encode(PublicKey::from(&key()?).as_bytes()))
}
pub fn init() -> io::Result<String> {
    write_fresh_key(false)
}
pub fn rotate() -> io::Result<String> {
    write_fresh_key(true)
}

#[test]
fn local_machine_dpapi_roundtrip() {
    let sample = [0x5au8; 32];
    let blob = crypt(&sample, true).unwrap();
    let plain = crypt(&blob, false).unwrap();
    assert_eq!(plain.as_slice(), &sample);
}
