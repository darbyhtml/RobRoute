//! System tray icon (dynamic gray/green/orange state icons), Windows notifications,
//! quick game submenu, and context menu via Shell_NotifyIconW.
use super::*;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};

pub(super) const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;
const IDM_SHOW: u32 = 1001;
const IDM_TOGGLE: u32 = 1002;
const IDM_EXIT: u32 = 1003;
const IDM_EU: u32 = 1004;
const IDM_CLOAK: u32 = 1005;
const IDM_AUTOCONN: u32 = 1006;
const IDM_REDUND: u32 = 1007;
const IDM_DISCORD: u32 = 1008;
const IDM_GAME_BASE: u32 = 1100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TrayState {
    Idle,
    Active,
    Warn,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TrayCmd {
    ToggleVisible,
    ToggleConnect,
    ToggleEu,
    ToggleCloak,
    ToggleRedund,
    ToggleDiscord,
    ToggleAutoConn,
    SelectGame(usize),
    Exit,
}

pub(super) struct Tray {
    hwnd: HWND,
    icon_idle: HICON,
    icon_active: HICON,
    icon_warn: HICON,
    owned_icons: [bool; 3],
    state: TrayState,
    added: bool,
    tip: String,
}

fn fill_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    for (slot, unit) in dst.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *slot = unit;
    }
}

fn inside(x: f32, y: f32, path: &[(u8, u8)]) -> bool {
    let (mut a, mut b) = *path.last().unwrap();
    let mut hit = false;
    for &(c, d) in path {
        let (x0, y0, x1, y1) = (a as f32, b as f32, c as f32, d as f32);
        if (y0 > y) != (y1 > y) && x < (x1 - x0) * (y - y0) / (y1 - y0) + x0 {
            hit = !hit;
        }
        (a, b) = (c, d);
    }
    hit
}

fn tray_pixel(x: f32, y: f32, state: TrayState) -> Option<[f32; 3]> {
    let dx = ((x - 50.).abs() - 25.).max(0.);
    let dy = ((y - 50.).abs() - 25.).max(0.);
    let r = (dx * dx + dy * dy).sqrt();
    if r > 24. {
        return None;
    }
    const TOP: &[(u8, u8)] = &[
        (22, 21),
        (73, 21),
        (84, 32),
        (78, 50),
        (62, 59),
        (76, 80),
        (55, 80),
        (37, 50),
        (60, 44),
        (64, 37),
        (34, 37),
    ];
    const STEM: &[(u8, u8)] = &[(25, 43), (40, 43), (27, 80), (11, 80)];
    let t = (x * 0.42 + y * 0.58) / 100.;
    let rim = if r > 22.0 || x < 3.0 || x > 97.0 || y < 3.0 || y > 97.0 {
        26.
    } else {
        0.
    };
    let glyph = inside(x, y, TOP) || inside(x, y, STEM);
    match state {
        TrayState::Idle => {
            if glyph {
                Some([175. - 20. * t, 186. - 20. * t, 200. - 20. * t])
            } else {
                Some([
                    (32. + 12. * (1. - t) + rim).min(255.),
                    (38. + 14. * (1. - t) + rim).min(255.),
                    (48. + 16. * (1. - t) + rim).min(255.),
                ])
            }
        }
        TrayState::Active => {
            if glyph {
                Some([7., 32., 34.])
            } else {
                Some([
                    (44. + 48. * (1. - t) + rim * 0.6).min(255.),
                    (226. + 24. * (1. - t) + rim * 0.4).min(255.),
                    (176. - 12. * t + rim * 0.5).min(255.),
                ])
            }
        }
        TrayState::Warn => {
            if glyph {
                Some([36., 20., 6.])
            } else {
                Some([
                    (246. + 8. * (1. - t)).min(255.),
                    (158. + 32. * (1. - t) + rim * 0.4).min(255.),
                    (44. + 22. * (1. - t) + rim * 0.3).min(255.),
                ])
            }
        }
    }
}

fn make_state_icon(size: i32, state: TrayState) -> HICON {
    let n = size.clamp(16, 64);
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return null_mut();
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: n,
                biHeight: -n,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw = null_mut();
        let color = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut raw, null_mut(), 0);
        DeleteDC(dc);
        if color.is_null() || raw.is_null() {
            return null_mut();
        }
        let px = std::slice::from_raw_parts_mut(raw.cast::<u8>(), (n * n * 4) as usize);
        for y in 0..n as u32 {
            for x in 0..n as u32 {
                let mut bgr = [0f32; 3];
                let mut a = 0f32;
                for i in 0..4u32 {
                    for j in 0..4u32 {
                        let sample = |k: u32| (k as f32 + 0.5) * 25. / n as f32;
                        if let Some(rgb) = tray_pixel(sample(4 * x + i), sample(4 * y + j), state) {
                            a += 1.;
                            bgr[0] += rgb[2];
                            bgr[1] += rgb[1];
                            bgr[2] += rgb[0];
                        }
                    }
                }
                let off = ((y * n as u32 + x) * 4) as usize;
                let denom = a.max(1.0);
                px[off] = (bgr[0] / denom).round().clamp(0., 255.) as u8;
                px[off + 1] = (bgr[1] / denom).round().clamp(0., 255.) as u8;
                px[off + 2] = (bgr[2] / denom).round().clamp(0., 255.) as u8;
                px[off + 3] = (a * 255. / 16. + 0.5).clamp(0., 255.) as u8;
            }
        }
        let stride = (((n as usize) + 15) / 16) * 2;
        let mask_bits = vec![0u8; stride * (n as usize)];
        let mask = CreateBitmap(n, n, 1, 1, mask_bits.as_ptr().cast());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(color);
        if !mask.is_null() {
            DeleteObject(mask);
        }
        hicon
    }
}

pub(super) fn state_for(v: &View) -> TrayState {
    match v.mode {
        Mode::Running if v.ping == u64::MAX => TrayState::Warn,
        Mode::Running => TrayState::Active,
        Mode::WaitingVpn | Mode::Reconnecting | Mode::Error => TrayState::Warn,
        Mode::Idle | Mode::Checking | Mode::Stopping => TrayState::Idle,
    }
}

pub(super) fn tooltip_for(v: &View) -> String {
    match v.mode {
        Mode::Idle => {
            if v.prefs & 32 != 0 {
                format!("RobRoute: ожидание {}", v.game_name())
            } else {
                "RobRoute: отключено".into()
            }
        }
        Mode::Checking => "RobRoute: проверка маршрута…".into(),
        Mode::WaitingVpn => "RobRoute: ожидание отключения другого VPN".into(),
        Mode::Reconnecting => "RobRoute: переподключение…".into(),
        Mode::Stopping => "RobRoute: отключение…".into(),
        Mode::Error => format!("RobRoute: {}", v.status),
        Mode::Running => {
            let show_ping = v.prefs & 1 != 0 && v.ping > 0 && v.ping != u64::MAX;
            let disc = v.discord_enabled();
            let base = if v.ping == u64::MAX {
                "Сервер не отвечает"
            } else if v.sent == 0 && v.direct == 0 {
                if disc { "Ожидание игры · Discord" } else { "Ожидание игры" }
            } else if v.received == 0 && v.direct == 0 {
                "Ожидание трафика"
            } else if disc {
                "Подключено · Discord"
            } else {
                "Подключено"
            };
            if show_ping {
                if v.loss_pct > 0 {
                    format!("RobRoute: {base} ({} мс, {}% потерь)", v.ping, v.loss_pct)
                } else {
                    format!("RobRoute: {base} ({} мс, ±{} мс)", v.ping, v.jitter)
                }
            } else {
                format!("RobRoute: {base}")
            }
        }
    }
}

impl Tray {
    pub fn new(hwnd: HWND, tip: &str, state: TrayState) -> Self {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON).max(16) };
        let fallback = || unsafe { LoadIconW(GetModuleHandleW(null()), 1usize as _) };
        let build = |st| -> (HICON, bool) {
            let h = make_state_icon(size, st);
            if h.is_null() { (fallback(), false) } else { (h, true) }
        };
        let (icon_idle, o0) = build(TrayState::Idle);
        let (icon_active, o1) = build(TrayState::Active);
        let (icon_warn, o2) = build(TrayState::Warn);
        let mut tray = Self {
            hwnd,
            icon_idle,
            icon_active,
            icon_warn,
            owned_icons: [o0, o1, o2],
            state,
            added: false,
            tip: String::new(),
        };
        tray.add(tip);
        tray
    }

    fn current_icon(&self) -> HICON {
        match self.state {
            TrayState::Idle => self.icon_idle,
            TrayState::Active => self.icon_active,
            TrayState::Warn => self.icon_warn,
        }
    }

    fn data(&self, flags: u32, tip: Option<&str>) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: flags,
            uCallbackMessage: WM_TRAY,
            hIcon: self.current_icon(),
            ..Default::default()
        };
        if let Some(t) = tip {
            fill_wide(&mut nid.szTip, t);
        }
        nid
    }

    pub fn add(&mut self, tip: &str) {
        let nid = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP, Some(tip));
        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
        self.tip = tip.to_owned();
    }

    pub fn readd(&mut self) {
        let tip = self.tip.clone();
        self.add(&tip);
    }

    pub fn sync(&mut self, tip: &str, state: TrayState) {
        let tip_changed = self.tip != tip;
        let state_changed = self.state != state;
        if !tip_changed && !state_changed {
            return;
        }
        self.tip = tip.to_owned();
        self.state = state;
        if !self.added {
            return;
        }
        let mut flags = 0;
        if tip_changed {
            flags |= NIF_TIP;
        }
        if state_changed {
            flags |= NIF_ICON;
        }
        let nid = self.data(flags, tip_changed.then_some(tip));
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn notify(&self, title: &str, body: &str, warn: bool) {
        if !self.added {
            return;
        }
        let mut nid = self.data(NIF_INFO, None);
        fill_wide(&mut nid.szInfoTitle, title);
        fill_wide(&mut nid.szInfo, body);
        nid.dwInfoFlags = (if warn { NIIF_WARNING } else { NIIF_INFO }) | NIIF_NOSOUND;
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if !self.added {
            return;
        }
        let nid = self.data(0, None);
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }
}

pub(super) fn show_menu(
    hwnd: HWND,
    visible: bool,
    activated: bool,
    mode: Mode,
    prefs: u32,
    can_pick_game: bool,
    allow_discord: bool,
    update_busy: bool,
    active_game: &Path,
    games_list: &[PathBuf],
) -> Option<TrayCmd> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let show_label = if visible {
            "Скрыть в трей"
        } else {
            "Открыть"
        };
        AppendMenuW(menu, MF_STRING, IDM_SHOW as usize, wide(show_label).as_ptr());
        SetMenuDefaultItem(menu, IDM_SHOW, 0);

        let (toggle_label, mut toggle_flags) = match mode {
            Mode::Running => ("Отключить", MF_STRING),
            Mode::WaitingVpn | Mode::Reconnecting => ("Отменить", MF_STRING),
            Mode::Idle | Mode::Error => ("Подключить", MF_STRING),
            Mode::Checking => ("Отменить", MF_STRING),
            Mode::Stopping => ("Отключение…", MF_STRING | MF_GRAYED),
        };
        if !activated || update_busy {
            toggle_flags |= MF_GRAYED;
        }
        AppendMenuW(
            menu,
            toggle_flags,
            IDM_TOGGLE as usize,
            wide(toggle_label).as_ptr(),
        );

        let sub = CreatePopupMenu();
        if !sub.is_null() {
            for (i, g) in games_list.iter().take(5).enumerate() {
                let checked = g.as_os_str().eq_ignore_ascii_case(active_game.as_os_str());
                let mut flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
                if !can_pick_game || !activated {
                    flags |= MF_GRAYED;
                }
                let name = games::display_name(g);
                AppendMenuW(sub, flags, (IDM_GAME_BASE as usize) + i, wide(&name).as_ptr());
            }
            let title = format!("Игра: {}", games::display_name(active_game));
            AppendMenuW(menu, MF_POPUP, sub as usize, wide(&title).as_ptr());
        }

        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let chk = |bit: u32| {
            let mut f = MF_STRING | if prefs & bit != 0 { MF_CHECKED } else { MF_UNCHECKED };
            if !activated {
                f |= MF_GRAYED;
            }
            f
        };
        AppendMenuW(
            menu,
            chk(8),
            IDM_EU as usize,
            wide("Только Европа").as_ptr(),
        );
        if allow_discord {
            AppendMenuW(
                menu,
                chk(128),
                IDM_DISCORD as usize,
                wide("Discord").as_ptr(),
            );
        }
        AppendMenuW(
            menu,
            chk(16),
            IDM_CLOAK as usize,
            wide("Маскировка DPI").as_ptr(),
        );
        AppendMenuW(
            menu,
            chk(64),
            IDM_REDUND as usize,
            wide("Анти-потери ×2").as_ptr(),
        );
        AppendMenuW(
            menu,
            chk(32),
            IDM_AUTOCONN as usize,
            wide("Подключать при запуске игры").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let exit_flags = if update_busy {
            MF_STRING | MF_GRAYED
        } else {
            MF_STRING
        };
        AppendMenuW(menu, exit_flags, IDM_EXIT as usize, wide("Закрыть").as_ptr());

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        ) as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            IDM_SHOW => Some(TrayCmd::ToggleVisible),
            IDM_TOGGLE => Some(TrayCmd::ToggleConnect),
            IDM_EU => Some(TrayCmd::ToggleEu),
            IDM_CLOAK => Some(TrayCmd::ToggleCloak),
            IDM_REDUND => Some(TrayCmd::ToggleRedund),
            IDM_DISCORD => Some(TrayCmd::ToggleDiscord),
            IDM_AUTOCONN => Some(TrayCmd::ToggleAutoConn),
            IDM_EXIT => Some(TrayCmd::Exit),
            c if (IDM_GAME_BASE..IDM_GAME_BASE + 5).contains(&c) => {
                Some(TrayCmd::SelectGame((c - IDM_GAME_BASE) as usize))
            }
            _ => None,
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        for (h, owned) in [
            (self.icon_idle, self.owned_icons[0]),
            (self.icon_active, self.owned_icons[1]),
            (self.icon_warn, self.owned_icons[2]),
        ] {
            if owned && !h.is_null() {
                unsafe {
                    DestroyIcon(h);
                }
            }
        }
    }
}

#[test]
fn dynamic_tray_state_icons_create_cleanly() {
    for st in [TrayState::Idle, TrayState::Active, TrayState::Warn] {
        let h = make_state_icon(32, st);
        assert!(!h.is_null());
        unsafe {
            DestroyIcon(h);
        }
    }
}
