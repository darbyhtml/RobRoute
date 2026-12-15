//! Single-file native Windows 11 installer & uninstaller for RobRoute 2.0 (Midnight Aurora UI).
//! Extracts RobRoute.exe, verified WinDivert.dll + WinDivert64.sys, and licenses into
//! %LOCALAPPDATA%\Programs\RobRoute, creates Desktop & Start Menu shortcuts via native Win32 COM
//! (zero hidden PowerShell), and registers Windows Uninstall entry.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::HashMap,
    env,
    ffi::c_void,
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    ptr::{null, null_mut},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            LibraryLoader::GetModuleHandleW,
            Registry::*,
        },
        UI::{
            HiDpi::*,
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
                VK_RETURN,
            },
            Shell::{FOLDERID_Desktop, FOLDERID_Programs, SHGetKnownFolderPath},
            WindowsAndMessaging::*,
        },
    },
    core::GUID,
};

const WIDTH: i32 = 420;
const HEIGHT: i32 = 390;
const BG_BASE: u32 = 0x090c12;
const TEXT: u32 = 0xf3f7ff;
const MUTE: u32 = 0x8b9bb2;
const SUBTLE: u32 = 0x5c6b82;
const MINT: u32 = 0x52f6c8;
const CYAN: u32 = 0x3ec0ff;
const DARK: u32 = 0x062022;
const GOLD: u32 = 0xffbf69;

const WM_INSTALL_DONE: u32 = WM_APP + 2;

const WINDIVERT_DLL_SHA256: &str =
    "C1E060EE19444A259B2162F8AF0F3FE8C4428A1C6F694DCE20DE194AC8D7D9A2";
const WINDIVERT_SYS_SHA256: &str =
    "8DA085332782708D8767BCACE5327A6EC7283C17CFB85E40B03CD2323A90DDC2";

const PAYLOAD_EXE: &[u8] = include_bytes!("../../../outputs/RobRoute/RobRoute.exe");
const PAYLOAD_DLL: &[u8] = include_bytes!("../../../outputs/RobRoute/WinDivert.dll");
const PAYLOAD_SYS: &[u8] = include_bytes!("../../../outputs/RobRoute/WinDivert64.sys");
const PAYLOAD_README: &[u8] = include_bytes!("../../../outputs/RobRoute/Запуск.txt");
const PAYLOAD_LIC_WD: &[u8] = include_bytes!("../../../outputs/RobRoute/Licenses/WinDivert.txt");
const PAYLOAD_LIC_RS: &[u8] =
    include_bytes!("../../../outputs/RobRoute/Licenses/Rust-libraries.txt");

const UNINST_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RobRoute";

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_C000_000000000046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214F9_0000_0000_C000_000000000046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010B_0000_0000_C000_000000000046);

#[repr(C)]
struct ComObject {
    vtbl: *const *const c_void,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn colorref(rgb: u32) -> u32 {
    (rgb & 255) << 16 | rgb & 0xff00 | rgb >> 16
}
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = (t.clamp(0., 1.) * 256. + 0.5) as u32;
    let c = |mask| ((a & mask) * (256 - t) + (b & mask) * t) >> 8 & mask;
    c(0xff00ff) | c(0xff00)
}

fn system32_exe(name: &str) -> PathBuf {
    let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root).join("System32").join(name)
}

fn install_dir() -> io::Result<PathBuf> {
    let base = env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA"))?;
    Ok(PathBuf::from(base).join("Programs").join("RobRoute"))
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut ptr: *mut u16 = null_mut();
        if SHGetKnownFolderPath(id, 0, null_mut(), &mut ptr) != 0 || ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr.cast());
        Some(PathBuf::from(s))
    }
}

fn reg_set_str(name: &str, value: &str) {
    let w = wide(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(UNINST_KEY).as_ptr(),
            wide(name).as_ptr(),
            REG_SZ,
            w.as_ptr().cast(),
            (w.len() * 2) as u32,
        );
    }
}

/// Native Win32 COM IShellLinkW + IPersistFile shortcut creation (zero PowerShell spawned!).
unsafe fn create_lnk(lnk: &Path, target: &Path, workdir: &Path, desc: &str) -> bool {
    let mut sl_raw: *mut c_void = null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut sl_raw,
        )
    };
    if hr < 0 || sl_raw.is_null() {
        return false;
    }
    let sl = sl_raw as *mut ComObject;
    let vtbl = unsafe { (*sl).vtbl };

    type QueryInterfaceFn =
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type SetStrFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
    type SetIconFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
    type SaveFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;

    let qi: QueryInterfaceFn = unsafe { std::mem::transmute(*vtbl.add(0)) };
    let release: ReleaseFn = unsafe { std::mem::transmute(*vtbl.add(2)) };
    let set_desc: SetStrFn = unsafe { std::mem::transmute(*vtbl.add(7)) };
    let set_workdir: SetStrFn = unsafe { std::mem::transmute(*vtbl.add(9)) };
    let set_icon: SetIconFn = unsafe { std::mem::transmute(*vtbl.add(17)) };
    let set_path: SetStrFn = unsafe { std::mem::transmute(*vtbl.add(20)) };

    let w_target = wide(&target.to_string_lossy());
    let w_work = wide(&workdir.to_string_lossy());
    let w_desc = wide(desc);
    let w_lnk = wide(&lnk.to_string_lossy());

    let mut ok = false;
    unsafe {
        if set_path(sl_raw, w_target.as_ptr()) >= 0 {
            let _ = set_workdir(sl_raw, w_work.as_ptr());
            let _ = set_desc(sl_raw, w_desc.as_ptr());
            let _ = set_icon(sl_raw, w_target.as_ptr(), 0);
            let mut pf_raw: *mut c_void = null_mut();
            if qi(sl_raw, &IID_IPERSIST_FILE, &mut pf_raw) >= 0 && !pf_raw.is_null() {
                let pf = pf_raw as *mut ComObject;
                let pf_vtbl = (*pf).vtbl;
                let pf_release: ReleaseFn = std::mem::transmute(*pf_vtbl.add(2));
                let pf_save: SaveFn = std::mem::transmute(*pf_vtbl.add(6));
                ok = pf_save(pf_raw, w_lnk.as_ptr(), 1) >= 0;
                pf_release(pf_raw);
            }
        }
        release(sl_raw);
    }
    ok
}

fn create_shortcuts(exe: &Path, dir: &Path) {
    unsafe {
        let init = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        for folder in [
            known_folder(&FOLDERID_Desktop),
            known_folder(&FOLDERID_Programs),
        ]
        .into_iter()
        .flatten()
        {
            let _ = create_lnk(&folder.join("RobRoute.lnk"), exe, dir, "RobRoute");
        }
        if init >= 0 {
            CoUninitialize();
        }
    }
}

fn remove_shortcuts() {
    for folder in [
        known_folder(&FOLDERID_Desktop),
        known_folder(&FOLDERID_Programs),
    ]
    .into_iter()
    .flatten()
    {
        let _ = fs::remove_file(folder.join("RobRoute.lnk"));
    }
}

fn stop_running_robroute() {
    unsafe {
        let class = wide("RobRoute.Session");
        let wm_quit = RegisterWindowMessageW(wide("RobRoute.Quit").as_ptr());
        let hwnd = FindWindowW(class.as_ptr(), null());
        if !hwnd.is_null() && wm_quit != 0 {
            PostMessageW(hwnd, wm_quit, 0, 0);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if FindWindowW(class.as_ptr(), null()).is_null() {
                    thread::sleep(Duration::from_millis(150));
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let _ = Command::new(system32_exe("taskkill.exe"))
        .args(["/IM", "RobRoute.exe", "/T", "/F"])
        .creation_flags(0x0800_0000)
        .status();
}

fn verify_sha256(path: &Path, expected: &str) -> io::Result<()> {
    let bytes = fs::read(path)?;
    let got = format!("{:X}", Sha256::digest(&bytes));
    if got != expected {
        return Err(io::Error::other(format!(
            "Проверка целостности {} не прошла",
            path.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    Ok(())
}

fn write_safe(path: &Path, data: &[u8]) -> io::Result<()> {
    if fs::write(path, data).is_err() {
        let old = path.with_extension("old");
        let _ = fs::remove_file(&old);
        let _ = fs::rename(path, &old);
        fs::write(path, data)?;
    }
    Ok(())
}

fn do_install(target_dir: &Path, register_shell: bool) -> io::Result<PathBuf> {
    let lic_dir = target_dir.join("Licenses");
    fs::create_dir_all(&lic_dir)?;

    if register_shell {
        stop_running_robroute();
    }

    let exe_path = target_dir.join("RobRoute.exe");
    let dll_path = target_dir.join("WinDivert.dll");
    let sys_path = target_dir.join("WinDivert64.sys");
    write_safe(&exe_path, PAYLOAD_EXE)?;
    write_safe(&dll_path, PAYLOAD_DLL)?;
    write_safe(&sys_path, PAYLOAD_SYS)?;
    verify_sha256(&dll_path, WINDIVERT_DLL_SHA256)?;
    verify_sha256(&sys_path, WINDIVERT_SYS_SHA256)?;

    let _ = fs::write(target_dir.join("Запуск.txt"), PAYLOAD_README);
    let _ = fs::write(lic_dir.join("WinDivert.txt"), PAYLOAD_LIC_WD);
    let _ = fs::write(lic_dir.join("Rust-libraries.txt"), PAYLOAD_LIC_RS);

    // Copy setup itself safely as Uninstall.exe for Windows Apps & Features.
    let uninst = target_dir.join("Uninstall.exe");
    if let Ok(me) = env::current_exe()
        && !me.as_os_str().eq_ignore_ascii_case(uninst.as_os_str())
        && let Ok(bytes) = fs::read(&me)
    {
        let _ = write_safe(&uninst, &bytes);
    }

    if register_shell {
        reg_set_str("DisplayName", "RobRoute");
        reg_set_str("DisplayVersion", env!("CARGO_PKG_VERSION"));
        reg_set_str("Publisher", "RobRoute");
        reg_set_str("InstallLocation", &target_dir.to_string_lossy());
        reg_set_str("DisplayIcon", &exe_path.to_string_lossy());
        reg_set_str(
            "UninstallString",
            &format!("\"{}\" --uninstall", uninst.display()),
        );
        create_shortcuts(&exe_path, target_dir);
    }
    Ok(exe_path)
}

fn do_uninstall() {
    let msg = wide(
        "Удалить RobRoute с этого компьютера?\n\nКлюч активации в профиле можно будет восстановить на этом же ПК.",
    );
    let title = wide("Удаление RobRoute");
    let ans = unsafe {
        MessageBoxW(
            null_mut(),
            msg.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    if ans != IDYES {
        return;
    }
    stop_running_robroute();
    remove_shortcuts();
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, wide(UNINST_KEY).as_ptr());
    }
    if let Ok(dir) = install_dir() {
        let cmd = format!(
            "ping 127.0.0.1 -n 4 > nul & rmdir /S /Q \"{}\"",
            dir.display()
        );
        let _ = Command::new(system32_exe("cmd.exe"))
            .args(["/C", &cmd])
            .creation_flags(0x0800_0000)
            .spawn();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Ready,
    Installing,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    Btn,
    Close,
}

static INSTALL_RES: Mutex<Option<io::Result<PathBuf>>> = Mutex::new(None);

struct Ui {
    stage: Stage,
    status: String,
    installed_exe: Option<PathBuf>,
    hot: Hit,
    down: Hit,
    dc: HDC,
    dib: HBITMAP,
    orig: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
    s: f32,
    logo: HICON,
    bg: Vec<u32>,
    fonts: HashMap<(i32, i32), HFONT>,
}

impl Drop for Ui {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.orig);
            DeleteObject(self.dib);
            DeleteDC(self.dc);
            for (_, f) in self.fonts.drain() {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
            if !self.logo.is_null() {
                DestroyIcon(self.logo);
            }
        }
    }
}

impl Ui {
    fn new(dpi: u32) -> io::Result<Self> {
        let s = (dpi as f32 / 96.).clamp(1., 2.5);
        let px = |n: i32| (n as f32 * s).round() as i32;
        let (w, h) = (px(WIDTH), px(HEIGHT));
        let mut bg = vec![0u32; (w * h) as usize];
        for py in 0..h {
            let v = (py as f32 + 0.5) / s;
            let dy_b = (v - 130.) / 300.;
            for px_x in 0..w {
                let u = (px_x as f32 + 0.5) / s;
                let dx_b = (u - 210.) / 280.;
                let mut p = mix(
                    BG_BASE,
                    0x0e1420,
                    (1. - (dx_b * dx_b + dy_b * dy_b) * 0.6).max(0.),
                );
                // Top Aurora ribbon + centered badge halo
                let d_halo = ((u - 210.).powi(2) + (v - 102.).powi(2)).sqrt();
                let gh = (1. - d_halo / 120.).max(0.);
                let tint = mix(CYAN, MINT, ((u - 90.) / 240.).clamp(0., 1.));
                p = mix(p, tint, gh * gh * 0.24);
                let dy_a = v - 50.;
                if dy_a > -34. && dy_a < 110. {
                    let sy = if dy_a < 0. { 18. } else { 52. };
                    let fy = (-((dy_a / sy).powi(2))).exp();
                    let fx = (-(((u - 210.) / 125.).powi(2))).exp();
                    p = mix(p, tint, fy * fx * 0.22);
                }
                let ld = (v - 50.).abs();
                if ld < 1.1 {
                    let fx = (-(((u - 210.) / 108.).powi(2))).exp();
                    let lc = mix(0x161d2a, mix(tint, 0xe8fff8, 0.35), fx * 0.78);
                    p = mix(p, lc, (1.0 - ld).clamp(0., 1.));
                }
                if px_x == 0 || py == 0 || px_x == w - 1 || py == h - 1 {
                    p = 0x1c2434;
                }
                bg[(py * w + px_x) as usize] = p;
            }
        }
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw = null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut raw, null_mut(), 0);
            let orig = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as _);
            let logo = LoadImageW(
                GetModuleHandleW(null()),
                1usize as _,
                IMAGE_ICON,
                px(60),
                px(60),
                0,
            );
            Ok(Self {
                stage: Stage::Ready,
                status: format!(
                    "Папка: {}",
                    install_dir()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
                installed_exe: None,
                hot: Hit::None,
                down: Hit::None,
                dc,
                dib,
                orig,
                bits: raw.cast(),
                w,
                h,
                s,
                logo,
                bg,
                fonts: HashMap::new(),
            })
        }
    }
    fn px(&self, n: i32) -> i32 {
        (n as f32 * self.s).round() as i32
    }
    fn logical(&self, n: i32) -> i32 {
        (n as f32 / self.s).floor() as i32
    }
    fn hit(&self, lx: i32, ly: i32) -> Hit {
        if self.stage != Stage::Installing && (374..=408).contains(&lx) && (10..=44).contains(&ly) {
            Hit::Close
        } else if self.stage != Stage::Installing
            && (40..=380).contains(&lx)
            && (230..=282).contains(&ly)
        {
            Hit::Btn
        } else {
            Hit::None
        }
    }
    fn get_font(&mut self, size: i32, weight: i32) -> HFONT {
        if let Some(&f) = self.fonts.get(&(size, weight)) {
            return f;
        }
        let f = unsafe {
            CreateFontW(
                -self.px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            )
        };
        self.fonts.insert((size, weight), f);
        f
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        let s = self.s;
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) };
        let lo = |v: f32| ((v * s) as i32 - 1).max(0);
        let hi = |v: f32| (v * s) as i32 + 2;
        let left = lo(x);
        let right = hi(x + w).min(self.w);
        for py in lo(y)..hi(y + h).min(self.h) {
            let v = (py as f32 + 0.5) / s;
            let row = (py * self.w + left) as usize;
            for dx in 0..(right - left) as usize {
                let u = (left as f32 + dx as f32 + 0.5) / s;
                let rx = (u - x - w / 2.).abs() - w / 2. + r;
                let ry = (v - y - h / 2.).abs() - h / 2. + r;
                let d = if rx > 0. && ry > 0. {
                    (rx * rx + ry * ry).sqrt()
                } else {
                    rx.max(ry)
                };
                px[row + dx] = mix(px[row + dx], c, (r - d) * s + 0.5);
            }
        }
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), size: f32, c: u32) {
        let s = self.s;
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) };
        let r = size / 2.;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let inv_len2 = 1.0 / (dx * dx + dy * dy).max(1e-6);
        let lo = |v: f32| ((v * s) as i32 - 1).max(0);
        let hi = |v: f32| (v * s) as i32 + 2;
        let left = lo(a.0.min(b.0) - r);
        let right = hi(a.0.max(b.0) + r).min(self.w);
        for py in lo(a.1.min(b.1) - r)..hi(a.1.max(b.1) + r).min(self.h) {
            let v = (py as f32 + 0.5) / s;
            let row = (py * self.w + left) as usize;
            for i in 0..(right - left) as usize {
                let u = (left as f32 + i as f32 + 0.5) / s;
                let t = (((u - a.0) * dx + (v - a.1) * dy) * inv_len2).clamp(0., 1.);
                let (qx, qy) = (u - a.0 - dx * t, v - a.1 - dy * t);
                px[row + i] = mix(px[row + i], c, (r - (qx * qx + qy * qy).sqrt()) * s + 0.5);
            }
        }
    }
    fn text_align(
        &mut self,
        label: &str,
        area: (i32, i32, i32, i32),
        size: i32,
        weight: i32,
        rgb: u32,
        align: u32,
    ) {
        let (x, y, w, h) = area;
        let label = wide(label);
        let font = self.get_font(size, weight);
        unsafe {
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colorref(rgb));
            let mut rect = RECT {
                left: self.px(x),
                top: self.px(y),
                right: self.px(x + w),
                bottom: self.px(y + h),
            };
            DrawTextW(
                self.dc,
                label.as_ptr(),
                -1,
                &mut rect,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(self.dc, old);
        }
    }
    fn text(
        &mut self,
        label: &str,
        area: (i32, i32, i32, i32),
        size: i32,
        weight: i32,
        rgb: u32,
    ) {
        self.text_align(label, area, size, weight, rgb, DT_CENTER);
    }
    fn glass_card(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        ft: u32,
        fb: u32,
        bt: u32,
        bb: u32,
    ) {
        let s = self.s;
        let px = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) };
        let lo = |v: f32| ((v * s) as i32 - 1).max(0);
        let hi = |v: f32| (v * s) as i32 + 2;
        let left = lo(x);
        let right = hi(x + w).min(self.w);
        let inv_h = 1.0 / h.max(1.0);
        for py in lo(y)..hi(y + h).min(self.h) {
            let v = (py as f32 + 0.5) / s;
            let ty = ((v - y) * inv_h).clamp(0., 1.);
            let frow = mix(ft, fb, ty);
            let brow = mix(bt, bb, ty.powf(0.75));
            let row = (py * self.w + left) as usize;
            for dx in 0..(right - left) as usize {
                let u = (left as f32 + dx as f32 + 0.5) / s;
                let rx = (u - x - w * 0.5).abs() - w * 0.5 + r;
                let ry = (v - y - h * 0.5).abs() - h * 0.5 + r;
                let d = if rx > 0. && ry > 0. {
                    (rx * rx + ry * ry).sqrt()
                } else {
                    rx.max(ry)
                };
                let outer = ((r - d) * s + 0.5).clamp(0., 1.);
                if outer <= 0. {
                    continue;
                }
                let inner = ((r - 1.1 - d) * s + 0.5).clamp(0., 1.);
                px[row + dx] = mix(px[row + dx], mix(brow, frow, inner), outer);
            }
        }
    }
    fn draw(&mut self, dc: HDC) {
        unsafe {
            GdiFlush();
            let px = std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize);
            px.copy_from_slice(&self.bg);
        }
        if self.hot == Hit::Close {
            self.rect(375., 11., 32., 32., 9., 0xc43b57);
        }
        let close_col = if self.stage == Stage::Installing {
            0x455265
        } else {
            TEXT
        };
        self.line((386., 22.), (396., 32.), 1.45, close_col);
        self.line((386., 32.), (396., 22.), 1.45, close_col);

        // Frosted icon badge
        self.glass_card(174., 66., 72., 72., 20., 0x152732, 0x0d1722, 0x3ba89a, 0x182b37);

        // Frosted action Bento card
        self.glass_card(24., 214., 372., 116., 18., 0x141b28, 0x0e131e, 0x2b374d, 0x161d2a);

        let (bt, bb) = if self.stage == Stage::Installing {
            (0x1f4843, 0x153533)
        } else if self.hot == Hit::Btn {
            (0x88ffe0, 0x4bf0c4)
        } else {
            (0x69fad0, 0x35e0b3)
        };
        self.glass_card(40., 230., 340., 52., 13., bt, bb, bt, bb);

        if !self.logo.is_null() {
            unsafe {
                DrawIconEx(
                    self.dc,
                    self.px(180),
                    self.px(72),
                    self.logo,
                    self.px(60),
                    self.px(60),
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }
        }
        self.text_align("Установка RobRoute", (22, 10, 240, 32), 13, 600, MUTE, DT_LEFT);
        self.text(
            &format!("RobRoute {}", env!("CARGO_PKG_VERSION")),
            (24, 148, 372, 30),
            22,
            700,
            TEXT,
        );
        let sub = match self.stage {
            Stage::Ready => "Игровой маршрут для Windows 11  ·  1 клик",
            Stage::Installing => "Распаковываем и проверяем файлы…",
            Stage::Done => "Готово! Ярлык создан на рабочем столе",
            Stage::Failed => "Ошибка установки",
        };
        self.text(
            sub,
            (24, 180, 372, 22),
            13,
            400,
            match self.stage {
                Stage::Done | Stage::Installing => MINT,
                Stage::Failed => GOLD,
                Stage::Ready => MUTE,
            },
        );
        let btn_txt = match self.stage {
            Stage::Ready => "Установить RobRoute",
            Stage::Installing => "Устанавливаем…",
            Stage::Done => "Запустить RobRoute",
            Stage::Failed => "Повторить",
        };
        let btn_fg = if self.stage == Stage::Installing {
            MINT
        } else {
            DARK
        };
        self.text(btn_txt, (40, 230, 340, 52), 15, 600, btn_fg);
        let st = self.status.clone();
        self.text(&st, (36, 294, 348, 22), 11, 400, MUTE);
        self.text(
            "Удалить можно через «Установленные приложения»",
            (24, 348, 372, 20),
            11,
            400,
            SUBTLE,
        );
        unsafe {
            BitBlt(dc, 0, 0, self.w, self.h, self.dc, 0, 0, SRCCOPY);
        }
    }
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

unsafe fn trigger_primary(hwnd: HWND) {
    let (launch, start_bg) = UI.with_borrow_mut(|u| {
        let u = u.as_mut().unwrap();
        if u.stage == Stage::Done {
            return (u.installed_exe.clone(), false);
        }
        if u.stage == Stage::Installing {
            return (None, false);
        }
        u.stage = Stage::Installing;
        u.status = "Копируем файлы и проверяем SHA-256…".into();
        u.hot = Hit::None;
        (None, true)
    });
    if let Some(exe) = launch {
        let _ = Command::new(exe).spawn();
        unsafe {
            DestroyWindow(hwnd);
        }
        return;
    }
    if start_bg {
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
        let hwnd_val = hwnd as usize;
        thread::spawn(move || {
            let res = install_dir().and_then(|d| do_install(&d, true));
            *INSTALL_RES.lock().unwrap() = Some(res);
            unsafe {
                PostMessageW(hwnd_val as HWND, WM_INSTALL_DONE, 0, 0);
            }
        });
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                UI.with_borrow_mut(|u| {
                    if let Some(u) = u.as_mut() {
                        u.draw(dc);
                    }
                });
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_MOUSEMOVE => {
                let target = UI.with_borrow(|u| {
                    let u = u.as_ref().unwrap();
                    let raw = u.hit(
                        u.logical(l as i16 as i32),
                        u.logical((l >> 16) as i16 as i32),
                    );
                    if u.down != Hit::None && raw != u.down {
                        Hit::None
                    } else {
                        raw
                    }
                });
                let changed = UI.with_borrow_mut(|u| {
                    let u = u.as_mut().unwrap();
                    let c = u.hot != target;
                    u.hot = target;
                    c
                });
                if changed {
                    if target != Hit::None {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        });
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
                SetCursor(LoadCursorW(
                    null_mut(),
                    if target != Hit::None { IDC_HAND } else { IDC_ARROW },
                ));
                0
            }
            0x02a3 => {
                let changed = UI.with_borrow_mut(|u| {
                    let u = u.as_mut().unwrap();
                    let c = u.hot != Hit::None;
                    u.hot = Hit::None;
                    c
                });
                if changed {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_SETCURSOR if l as u16 == HTCLIENT as u16 => {
                let mut pt = POINT::default();
                let over = if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 {
                    UI.with_borrow(|u| {
                        let u = u.as_ref().unwrap();
                        u.hit(u.logical(pt.x), u.logical(pt.y)) != Hit::None
                    })
                } else {
                    false
                };
                SetCursor(LoadCursorW(
                    null_mut(),
                    if over { IDC_HAND } else { IDC_ARROW },
                ));
                1
            }
            WM_INSTALL_DONE => {
                if let Some(res) = INSTALL_RES.lock().unwrap().take() {
                    UI.with_borrow_mut(|u| {
                        let u = u.as_mut().unwrap();
                        match res {
                            Ok(exe) => {
                                u.stage = Stage::Done;
                                u.status = format!("Установлено: {}", exe.parent().unwrap().display());
                                u.installed_exe = Some(exe);
                            }
                            Err(e) => {
                                u.stage = Stage::Failed;
                                u.status = format!("Ошибка: {e}");
                            }
                        }
                    });
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONDOWN => {
                let (target, ly) = UI.with_borrow(|u| {
                    let u = u.as_ref().unwrap();
                    let lx = u.logical(l as i16 as i32);
                    let ly = u.logical((l >> 16) as i16 as i32);
                    (u.hit(lx, ly), ly)
                });
                if target == Hit::None && ly < 52 {
                    return DefWindowProcW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        HTCAPTION as _,
                        GetMessagePos() as _,
                    );
                }
                if target != Hit::None {
                    SetCapture(hwnd);
                    UI.with_borrow_mut(|u| u.as_mut().unwrap().down = target);
                }
                0
            }
            WM_LBUTTONUP => {
                let at = UI.with_borrow(|u| {
                    let u = u.as_ref().unwrap();
                    u.hit(
                        u.logical(l as i16 as i32),
                        u.logical((l >> 16) as i16 as i32),
                    )
                });
                let was = UI.with_borrow_mut(|u| {
                    let u = u.as_mut().unwrap();
                    let prev = u.down;
                    u.down = Hit::None;
                    prev
                });
                if was != Hit::None {
                    ReleaseCapture();
                }
                if at == was {
                    match at {
                        Hit::Close => {
                            DestroyWindow(hwnd);
                        }
                        Hit::Btn => trigger_primary(hwnd),
                        Hit::None => (),
                    }
                }
                0
            }
            WM_CAPTURECHANGED => {
                UI.with_borrow_mut(|u| {
                    if let Some(u) = u.as_mut() {
                        u.down = Hit::None;
                    }
                });
                0
            }
            WM_KEYDOWN if l & (1 << 30) == 0 => {
                let busy = UI.with_borrow(|u| u.as_ref().unwrap().stage == Stage::Installing);
                if !busy {
                    match w as u16 {
                        VK_RETURN => trigger_primary(hwnd),
                        VK_ESCAPE => {
                            DestroyWindow(hwnd);
                        }
                        _ => (),
                    }
                }
                0
            }
            WM_CLOSE => {
                let busy = UI.with_borrow(|u| u.as_ref().unwrap().stage == Stage::Installing);
                if !busy {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

fn main() -> ExitCode {
    let arg = env::args().nth(1).unwrap_or_default();
    if arg == "--uninstall" {
        do_uninstall();
        return ExitCode::SUCCESS;
    }
    if arg == "--silent" {
        let custom = env::args().nth(2).map(PathBuf::from);
        let register = custom.is_none();
        let dir = custom.unwrap_or_else(|| install_dir().unwrap());
        return match do_install(&dir, register) {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let ui = match Ui::new(GetDpiForSystem()) {
            Ok(u) => u,
            Err(_) => return ExitCode::FAILURE,
        };
        let (w, h) = (ui.w, ui.h);
        UI.set(Some(ui));
        let class = wide("RobRoute.Setup");
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            lpszClassName: class.as_ptr(),
            hInstance: inst,
            hIcon: LoadIconW(inst, 1usize as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            wide("Установка RobRoute").as_ptr(),
            WS_POPUP | WS_SYSMENU,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - h) / 2,
            w,
            h,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        for (attr, val) in [(33, 2u32), (20, 1), (34, 0x443329)] {
            DwmSetWindowAttribute(hwnd, attr, (&val as *const u32).cast(), 4);
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UI.set(None);
    }
    ExitCode::SUCCESS
}
