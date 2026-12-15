use super::*;
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, Receiver},
    },
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
        },
        LibraryLoader::GetModuleHandleW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        ProcessStatus::{
            K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
        },
        Registry::*,
        Threading::{CreateMutexW, GetCurrentProcess},
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};
mod paint;
mod picker;
mod tray;
use paint::Canvas;
const WIDTH: i32 = 420;
const HEIGHT: i32 = 610;
const ADMIN_PER_PAGE: usize = 3;
const CLASS_NAME: &str = "RobRoute.Session";

// Local, read-only status for GameLens. One integer per window property,
// never a pointer. No disk log, extra packets or access to the game.
#[cfg(target_pointer_width = "64")]
fn publish_rtt(hwnd: HWND, values: [u64; 4]) {
    use windows_sys::core::w;
    let keys = [w!("RobRoute.RTT1.0"), w!("RobRoute.RTT1.1"),
                w!("RobRoute.RTT1.2"), w!("RobRoute.RTT1.3")];
    for (key, value) in keys.into_iter().zip(values) {
        // SAFETY: hwnd belongs to this window procedure. Keys are static.
        unsafe {
            if GetPropW(hwnd, key) as u64 == value { continue; }
            if value == 0 { RemovePropW(hwnd, key); }
            else { SetPropW(hwnd, key, value as HANDLE); }
        }
    }
}
const VPN_WARNING: &str = "Обнаружен другой VPN. Отключите его.";
const STEAM_ICON: &str =
    r"C:\Program Files (x86)\Steam\steam\games\6925066dc70cf9453455a8c1db9539521a116f63.ico";
const PREFS: &str = r"Software\RobRoute";
const CF_UNICODETEXT: u32 = 13;
const TIMER_LOGIC: usize = 1;
const TIMER_ANIM: usize = 2;
const WM_WAKE: u32 = WM_APP + 3;
static MSG_TASKBAR: AtomicU32 = AtomicU32::new(0);
static MSG_SHOW: AtomicU32 = AtomicU32::new(0);
static MSG_QUIT: AtomicU32 = AtomicU32::new(0);
static ANIM_RUNNING: AtomicBool = AtomicBool::new(false);
static MAIN_HWND: AtomicUsize = AtomicUsize::new(0);

fn wake_ui() {
    let h = MAIN_HWND.load(Relaxed);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_WAKE, 0, 0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn memory() -> f64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
    }
    m.PrivateUsage as f64 / 1048576.
}
fn read_clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return None;
        }
        let mut out = None;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 4096 && *ptr.add(len) != 0 {
                    len += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)));
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        out
    }
}
fn write_clipboard_text(hwnd: HWND, text: &str) -> bool {
    let w = wide(text);
    let bytes = w.len() * 2;
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return false;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(mem) as *mut u16;
        if dst.is_null() {
            GlobalFree(mem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(w.as_ptr(), dst, w.len());
        GlobalUnlock(mem);
        let ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
        if !ok {
            GlobalFree(mem);
        }
        CloseClipboard();
        ok
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Home,
    Activate,
    Settings,
    Admin,
    Servers,
    Games,
    Files,
}
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Item {
    #[default]
    None,
    Power,
    HomeServer,
    Game,
    Dock(u8),
    Refresh,
    Minimize,
    Close,
    Back,
    UpdateBanner,
    CodeBox,
    PasteCode,
    ActivateBtn,
    CopyDiag,
    ChangeKey,
    Ping,
    Mini,
    AutoConn,
    Auto,
    Eu,
    Cloak,
    Redund,
    Discord,
    Bench,
    ServerAuto,
    ServerPick(usize),
    EditServers,
    GamePick(usize),
    Browse,
    AdminName,
    AdminCreate,
    AdminDays(u32),
    AdminFilter(u8),
    AdminCopy(usize),
    AdminExtend(usize),
    AdminReset(usize),
    AdminRevoke(usize),
    AdminConfirm,
    AdminCancel,
    AdminPrev,
    AdminNext,
    Up,
    Drives,
    Entry(usize),
    Prev,
    Next,
}
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Mode {
    #[default]
    Idle,
    Checking,
    WaitingVpn,
    Reconnecting,
    Running,
    Stopping,
    Error,
}

#[derive(Clone, PartialEq, Eq)]
enum AdminPendingConfirm {
    Reset(String),
    Revoke(String),
}

/// Demand-driven 60 FPS animation state. Timer #2 runs ONLY while needs_tick() is true!
#[derive(Clone, PartialEq)]
struct Anim {
    toggle: [f32; 8],
    power_t: f32,
    spin: f32,
    caret_on: bool,
    last_step: Instant,
    last_caret: Instant,
    inline_toast: String,
    inline_toast_warn: bool,
    inline_toast_until: Option<Instant>,
}
fn dock_index_for(page: Page) -> Option<usize> {
    match page {
        Page::Home => Some(0),
        Page::Games => Some(1),
        Page::Servers => Some(2),
        Page::Settings => Some(3),
        Page::Admin => Some(4),
        _ => None,
    }
}
impl Anim {
    fn new(prefs: u32) -> Self {
        let bits = [1u32, 2, 32, 4, 8, 16, 64, 128];
        let mut toggle = [0f32; 8];
        for (i, &b) in bits.iter().enumerate() {
            toggle[i] = if prefs & b != 0 { 1.0 } else { 0.0 };
        }
        let now = Instant::now();
        Self {
            toggle,
            power_t: 0.0,
            spin: 0.0,
            caret_on: true,
            last_step: now,
            last_caret: now,
            inline_toast: String::new(),
            inline_toast_warn: false,
            inline_toast_until: None,
        }
    }
    fn flash_toast(&mut self, msg: impl Into<String>, warn: bool) {
        self.inline_toast = msg.into();
        self.inline_toast_warn = warn;
        self.inline_toast_until = Some(Instant::now() + Duration::from_millis(2200));
    }
    fn needs_tick(
        &self,
        prefs: u32,
        mode: Mode,
        page: Page,
        ping_servers_busy: bool,
        admin_busy: bool,
    ) -> bool {
        let bits = [1u32, 2, 32, 4, 8, 16, 64, 128];
        for (i, &b) in bits.iter().enumerate() {
            let target = if prefs & b != 0 { 1.0 } else { 0.0 };
            if (self.toggle[i] - target).abs() > 0.005 {
                return true;
            }
        }
        let p_target = if mode == Mode::Running { 1.0 } else { 0.0 };
        if (self.power_t - p_target).abs() > 0.005 {
            return true;
        }
        if matches!(
            mode,
            Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
        ) && page == Page::Home
        {
            return true;
        }
        if page == Page::Servers && ping_servers_busy {
            return true;
        }
        if page == Page::Admin && admin_busy {
            return true;
        }
        false
    }
    fn step(
        &mut self,
        prefs: u32,
        mode: Mode,
        page: Page,
        ping_servers_busy: bool,
        admin_busy: bool,
    ) -> bool {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_step)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_step = now;
        let mut changed = false;

        let bits = [1u32, 2, 32, 4, 8, 16, 64, 128];
        let step_tog = dt / 0.15;
        for (i, &b) in bits.iter().enumerate() {
            let target = if prefs & b != 0 { 1.0 } else { 0.0 };
            let cur = self.toggle[i];
            if (cur - target).abs() > 0.001 {
                self.toggle[i] = if cur < target {
                    (cur + step_tog).min(target)
                } else {
                    (cur - step_tog).max(target)
                };
                changed = true;
            }
        }
        let p_target = if mode == Mode::Running { 1.0 } else { 0.0 };
        if (self.power_t - p_target).abs() > 0.001 {
            let step_p = dt / 0.15;
            self.power_t = if self.power_t < p_target {
                (self.power_t + step_p).min(p_target)
            } else {
                (self.power_t - step_p).max(p_target)
            };
            changed = true;
        }
        let spinning = (matches!(
            mode,
            Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
        ) && page == Page::Home)
            || (page == Page::Servers && ping_servers_busy)
            || (page == Page::Admin && admin_busy);
        if spinning {
            self.spin = (self.spin + dt * 0.85) % 1.0;
            changed = true;
        }
        if let Some(until) = self.inline_toast_until
            && now >= until
        {
            self.inline_toast_until = None;
            self.inline_toast.clear();
            changed = true;
        }
        if now.saturating_duration_since(self.last_caret) >= Duration::from_millis(530) {
            self.last_caret = now;
            if matches!(page, Page::Activate | Page::Admin) {
                self.caret_on = !self.caret_on;
                changed = true;
            }
        }
        changed
    }
}

#[derive(Clone, PartialEq)]
struct View {
    page: Page,
    mode: Mode,
    status: String,
    path: PathBuf,
    games: Vec<PathBuf>,
    hot: Item,
    focus: Item,
    down: Item,
    prefs: u32,
    ping: u64,
    jitter: u64,
    loss_pct: u64,
    sent: u64,
    received: u64,
    direct: u64,
    lost: u64,
    rescued: u64,
    ram: String,
    cloaked: bool,
    redundant: bool,
    is_admin: bool,
    allow_discord: bool,
    profile_code: String,
    profile_label: String,
    days_left: i64,
    code_input: String,
    activate_busy: bool,
    activate_err: String,
    update: Option<updater::ReleaseInfo>,
    update_busy: bool,
    update_err: String,
    servers: Vec<servers::Server>,
    server_pings: Vec<Option<u64>>,
    ping_servers_busy: bool,
    selected_server: String,
    active_server: servers::Server,
    history: [u16; 30],
    history_len: usize,
    bench_busy: bool,
    bench_text: String,
    folder: picker::Folder,
    // Owner-only Admin panel state
    admin_busy: bool,
    admin_err: String,
    admin_data: Option<profile::AdminOverview>,
    admin_name: String,
    admin_days: u32,
    admin_filter: u8,
    admin_page: usize,
    admin_confirm: Option<AdminPendingConfirm>,
    servers_return: Page,
    admin_return: Page,
    page_changed_at: Instant,
    wheel_accum: i32,
    anim: Anim,
}
/// Single source of truth for right-aligned Admin row action buttons (shared by hit() and paint.rs).
fn admin_row_buttons(row: &profile::AdminKeyRow, idx: usize) -> Vec<(Item, i32, i32)> {
    let mut specs: Vec<(Item, i32)> = Vec::with_capacity(4);
    specs.push((Item::AdminCopy(idx), 28));
    if row.status != "revoked" && row.days_left >= 0 {
        specs.push((Item::AdminExtend(idx), 48));
    }
    if row.status == "active" {
        specs.push((Item::AdminReset(idx), 28));
    }
    if matches!(row.status.as_str(), "new" | "active") {
        specs.push((Item::AdminRevoke(idx), 28));
    }
    let mut right = 388i32;
    let mut out = Vec::with_capacity(specs.len());
    for (item, w) in specs.into_iter().rev() {
        right -= w;
        out.push((item, right, w));
        right -= 4;
    }
    out.reverse();
    out
}

impl View {
    fn dock_count(&self) -> usize {
        if self.is_admin { 5 } else { 4 }
    }
    fn has_dock(&self) -> bool {
        !matches!(self.page, Page::Activate | Page::Files)
    }
    fn games_browse_y(&self) -> i32 {
        let shown = self.games.len().min(5) as i32;
        (64 + 72 * shown).min(424)
    }
    fn servers_bench_y(&self) -> i32 {
        let shown = self.servers.len().clamp(1, 3) as i32;
        136 + 72 * shown
    }
    fn clamp_admin_page(&mut self) {
        let len = self.admin_filtered_keys().len();
        let max_page = len.saturating_sub(1) / ADMIN_PER_PAGE;
        if self.admin_page > max_page {
            self.admin_page = max_page;
        }
    }
    fn new(path: PathBuf) -> Self {
        let list = servers::load_all();
        let active = list
            .first()
            .cloned()
            .unwrap_or_else(servers::default_server);
        let mut game_list = games::load_list();
        if !game_list
            .iter()
            .any(|g| g.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            game_list.insert(0, path.clone());
            game_list.truncate(5);
        }
        let srv_len = list.len();
        Self {
            path,
            games: game_list,
            page: Page::Home,
            mode: Mode::Idle,
            status: "Отключено".into(),
            hot: Item::None,
            focus: Item::None,
            down: Item::None,
            prefs: 5,
            ping: 0,
            jitter: 0,
            loss_pct: 0,
            sent: 0,
            received: 0,
            direct: 0,
            lost: 0,
            rescued: 0,
            ram: String::new(),
            cloaked: false,
            redundant: false,
            is_admin: false,
            allow_discord: false,
            profile_code: String::new(),
            profile_label: String::new(),
            days_left: -1,
            code_input: String::new(),
            activate_busy: false,
            activate_err: String::new(),
            update: None,
            update_busy: false,
            update_err: String::new(),
            servers: list,
            server_pings: vec![None; srv_len],
            ping_servers_busy: false,
            selected_server: "auto".into(),
            active_server: active,
            history: [0; 30],
            history_len: 0,
            bench_busy: false,
            bench_text: String::new(),
            folder: picker::Folder::default(),
            admin_busy: false,
            admin_err: String::new(),
            admin_data: None,
            admin_name: String::new(),
            admin_days: 30,
            admin_filter: 0,
            admin_page: 0,
            admin_confirm: None,
            servers_return: Page::Home,
            admin_return: Page::Settings,
            page_changed_at: Instant::now() - Duration::from_secs(1),
            wheel_accum: 0,
            anim: Anim::new(5),
        }
    }
    fn anim_needs_tick(&self) -> bool {
        self.anim.needs_tick(
            self.prefs,
            self.mode,
            self.page,
            self.ping_servers_busy,
            self.admin_busy,
        )
    }
    fn anim_step(&mut self) -> bool {
        self.anim.step(
            self.prefs,
            self.mode,
            self.page,
            self.ping_servers_busy,
            self.admin_busy,
        )
    }
    fn can_select(&self) -> bool {
        matches!(self.mode, Mode::Idle | Mode::Error)
    }
    fn can_pick_game(&self) -> bool {
        self.can_select() || (self.mode == Mode::Running && !self.update_busy)
    }
    fn can_use_discord(&self) -> bool {
        self.is_admin && self.allow_discord
    }
    fn discord_enabled(&self) -> bool {
        self.can_use_discord() && (self.prefs & 128 != 0)
    }
    fn power_enabled(&self) -> bool {
        !self.update_busy
            && (self.can_select()
                || matches!(
                    self.mode,
                    Mode::Checking | Mode::Running | Mode::WaitingVpn | Mode::Reconnecting
                ))
    }
    fn rob(&self) -> bool {
        games::is_rob_run(&self.path)
    }
    fn game_name(&self) -> String {
        games::display_name(&self.path)
    }
    fn chosen_server(&self) -> &servers::Server {
        if self.selected_server != "auto"
            && let Some(s) = self
                .servers
                .iter()
                .find(|s| s.id.eq_ignore_ascii_case(&self.selected_server))
        {
            return s;
        }
        &self.active_server
    }
    fn admin_filtered_keys(&self) -> Vec<&profile::AdminKeyRow> {
        let Some(data) = &self.admin_data else {
            return Vec::new();
        };
        data.keys
            .iter()
            .filter(|k| match self.admin_filter {
                1 => k.online,
                2 => k.status == "new",
                _ => true,
            })
            .collect()
    }
    fn page(&mut self, p: Page) {
        if self.page != p {
            self.page_changed_at = Instant::now();
            self.wheel_accum = 0;
            self.anim.inline_toast.clear();
            self.anim.inline_toast_until = None;
        }
        self.page = p;
        if p != Page::Files {
            self.folder = picker::Folder::default();
        }
        if p == Page::Servers {
            self.servers = servers::load_all();
            self.server_pings.resize(self.servers.len(), None);
        }
        if p != Page::Admin {
            self.admin_confirm = None;
        }
        self.hot = Item::None;
        self.focus = match p {
            Page::Activate => Item::CodeBox,
            Page::Admin => Item::AdminName,
            _ => Item::None,
        };
        self.down = Item::None;
        self.anim.caret_on = true;
        self.anim.last_caret = Instant::now();
    }
    fn idle(&mut self) {
        self.mode = Mode::Idle;
        self.status = if self.prefs & 32 != 0 {
            "Автоподключение".into()
        } else {
            "Отключено".into()
        };
        self.ping = 0;
        self.jitter = 0;
        self.loss_pct = 0;
        self.sent = 0;
        self.received = 0;
        self.direct = 0;
        self.lost = 0;
        self.rescued = 0;
        self.cloaked = false;
        self.redundant = false;
        self.history = [0; 30];
        self.history_len = 0;
    }
    fn fail(&mut self, s: &str) {
        self.idle();
        self.page(Page::Home);
        self.mode = Mode::Error;
        self.status = s.into();
    }
    fn targets(&self) -> Vec<Item> {
        use Item::*;
        let mut v = match self.page {
            Page::Activate => {
                let mut v = vec![CodeBox];
                if !self.activate_busy {
                    v.push(PasteCode);
                    v.push(ActivateBtn);
                }
                v
            }
            Page::Home => {
                let mut v = vec![];
                if self.update.is_some() && !self.update_busy {
                    v.push(UpdateBanner);
                }
                if self.power_enabled() {
                    v.push(Power);
                }
                if self.can_pick_game() {
                    v.push(Game);
                }
                if self.can_select() {
                    v.push(HomeServer);
                }
                v.extend([Cloak, Redund, Eu]);
                if self.can_use_discord() {
                    v.push(Discord);
                }
                v
            }
            Page::Settings => {
                let mut v = vec![Ping, Mini, AutoConn, Auto, CopyDiag];
                if self.can_select() && !self.is_admin {
                    v.push(ChangeKey);
                }
                v
            }
            Page::Admin => {
                let mut v = vec![
                    AdminFilter(1),
                    AdminFilter(0),
                    AdminFilter(2),
                    AdminName,
                    AdminDays(7),
                    AdminDays(30),
                    AdminDays(0),
                ];
                if !self.admin_busy {
                    v.push(Refresh);
                    v.push(AdminCreate);
                }
                let list = self.admin_filtered_keys();
                let start = self.admin_page * ADMIN_PER_PAGE;
                let shown = list.len().saturating_sub(start).min(ADMIN_PER_PAGE);
                for i in 0..shown {
                    if let Some(row) = list.get(start + i) {
                        let confirming = self.admin_confirm.as_ref().is_some_and(|c| match c {
                            AdminPendingConfirm::Reset(code)
                            | AdminPendingConfirm::Revoke(code) => code == &row.code,
                        });
                        if confirming {
                            if !self.admin_busy {
                                v.push(AdminConfirm);
                            }
                            v.push(AdminCancel);
                        } else {
                            for (item, _, _) in admin_row_buttons(row, i) {
                                if matches!(item, AdminCopy(_)) || !self.admin_busy {
                                    v.push(item);
                                }
                            }
                        }
                    }
                }
                if self.admin_page > 0 {
                    v.push(AdminPrev);
                }
                if start + ADMIN_PER_PAGE < list.len() {
                    v.push(AdminNext);
                }
                v
            }
            Page::Servers => {
                let mut v = vec![];
                if !self.ping_servers_busy {
                    v.push(Refresh);
                }
                if self.can_select() {
                    v.push(ServerAuto);
                    let shown = self.servers.len().min(3);
                    v.extend((0..shown).map(ServerPick));
                }
                if !self.bench_busy {
                    v.push(Bench);
                }
                if self.is_admin {
                    v.push(EditServers);
                }
                v
            }
            Page::Games => {
                let mut v = vec![];
                if self.can_pick_game() {
                    let shown = self.games.len().min(5);
                    v.extend((0..shown).map(GamePick));
                    v.push(Browse);
                }
                v
            }
            Page::Files => self.folder.targets(),
        };
        if self.has_dock() {
            v.extend((0..self.dock_count() as u8).map(Dock));
        }
        v.extend([Minimize, Close]);
        v
    }
    fn hit(&self, x: i32, y: i32) -> Item {
        use Item::*;
        match (x, y) {
            // Native Win11 titlebar controls (420x610, header height 48)
            (374..=420, 0..=36) => Close,
            (330..=373, 0..=36) => Minimize,
            (294..=329, 0..=36)
                if (self.page == Page::Servers && !self.ping_servers_busy)
                    || (self.page == Page::Admin && !self.admin_busy) =>
            {
                Refresh
            }
            (8..=44, 6..=42) if self.page == Page::Files => Back,
            // Flush native bottom tab bar
            (16..=404, 536..=610) if self.has_dock() => {
                let n = self.dock_count() as i32;
                let idx = (((x - 16) * n) / 388).clamp(0, n - 1) as u8;
                Dock(idx)
            }
            // Activate page
            (300..=382, 270..=306) if self.page == Page::Activate && !self.activate_busy => {
                PasteCode
            }
            (32..=388, 264..=312) if self.page == Page::Activate => CodeBox,
            (32..=388, 328..=376) if self.page == Page::Activate && !self.activate_busy => {
                ActivateBtn
            }
            // Home page (unified 16px margin & 12px gaps)
            (156..=292, 10..=38)
                if self.page == Page::Home && self.update.is_some() && !self.update_busy =>
            {
                UpdateBanner
            }
            (296..=392, 90..=146) if self.page == Page::Home && self.power_enabled() => Power,
            (16..=204, 252..=340) if self.page == Page::Home && self.can_pick_game() => Game,
            (216..=404, 252..=340) if self.page == Page::Home && self.can_select() => HomeServer,
            (16..=204, 352..=440) if self.page == Page::Home => Cloak,
            (216..=404, 352..=440) if self.page == Page::Home => Redund,
            (16..=204, 452..=520) if self.page == Page::Home && self.can_use_discord() => Eu,
            (216..=404, 452..=520) if self.page == Page::Home && self.can_use_discord() => Discord,
            (16..=404, 452..=510) if self.page == Page::Home && !self.can_use_discord() => Eu,
            // Settings page (4x52px behavior rows + telemetry/profile + action)
            (16..=404, 64..=115) if self.page == Page::Settings => Ping,
            (16..=404, 116..=167) if self.page == Page::Settings => Mini,
            (16..=404, 168..=219) if self.page == Page::Settings => AutoConn,
            (16..=404, 220..=272) if self.page == Page::Settings => Auto,
            (16..=404, 452..=512)
                if self.page == Page::Settings && !(self.can_select() && !self.is_admin) =>
            {
                CopyDiag
            }
            (16..=204, 452..=512) if self.page == Page::Settings => CopyDiag,
            (216..=404, 452..=512)
                if self.page == Page::Settings && self.can_select() && !self.is_admin =>
            {
                ChangeKey
            }
            // Admin page (summary + 3-segment filter + create card + 3 friend cards)
            (16..=145, 98..=130) if self.page == Page::Admin => AdminFilter(0),
            (146..=274, 98..=130) if self.page == Page::Admin => AdminFilter(1),
            (275..=404, 98..=130) if self.page == Page::Admin => AdminFilter(2),
            (32..=276, 156..=188) if self.page == Page::Admin => AdminName,
            (284..=388, 156..=188) if self.page == Page::Admin && !self.admin_busy => AdminCreate,
            (32..=150, 200..=232) if self.page == Page::Admin => AdminDays(7),
            (151..=269, 200..=232) if self.page == Page::Admin => AdminDays(30),
            (270..=388, 200..=232) if self.page == Page::Admin => AdminDays(0),
            (16..=404, 256..=482) if self.page == Page::Admin => {
                let idx = ((y - 256) / 76) as usize;
                let rem = (y - 256) % 76;
                let list = self.admin_filtered_keys();
                let start = self.admin_page * ADMIN_PER_PAGE;
                if (34..=62).contains(&rem) && idx < ADMIN_PER_PAGE && start + idx < list.len() {
                    let row = list[start + idx];
                    let confirming = self.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    if confirming {
                        if (236..=350).contains(&x) && !self.admin_busy {
                            AdminConfirm
                        } else if (354..=388).contains(&x) {
                            AdminCancel
                        } else {
                            None
                        }
                    } else {
                        let mut found = None;
                        for (item, bx, bw) in admin_row_buttons(row, idx) {
                            if x >= bx
                                && x <= bx + bw
                                && (matches!(item, AdminCopy(_)) || !self.admin_busy)
                            {
                                found = item;
                                break;
                            }
                        }
                        found
                    }
                } else {
                    None
                }
            }
            (16..=102, 488..=520) if self.page == Page::Admin && self.admin_page > 0 => AdminPrev,
            (318..=404, 488..=520)
                if self.page == Page::Admin
                    && (self.admin_page + 1) * ADMIN_PER_PAGE < self.admin_filtered_keys().len() =>
            {
                AdminNext
            }
            // Servers page (Auto + servers + EU Bench directly below + Admin edit)
            (16..=404, 64..=124) if self.page == Page::Servers && self.can_select() => ServerAuto,
            (16..=404, 136..=516) if self.page == Page::Servers => {
                let by = self.servers_bench_y();
                if y >= by && y <= by + 84 && !self.bench_busy {
                    Bench
                } else if self.is_admin && y >= by + 96 && y <= by + 152 {
                    EditServers
                } else if self.can_select() && y < by {
                    let idx = ((y - 136) / 72) as usize;
                    let rem = (y - 136) % 72;
                    if rem <= 60 && idx < self.servers.len().min(3) {
                        ServerPick(idx)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            // Games page
            (16..=404, 64..=484) if self.page == Page::Games && self.can_pick_game() => {
                let shown = self.games.len().min(5);
                let by = self.games_browse_y();
                if y >= by && y <= by + 60 {
                    Browse
                } else if y < by {
                    let idx = ((y - 64) / 72) as usize;
                    let rem = (y - 64) % 72;
                    if rem <= 60 && idx < shown {
                        GamePick(idx)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ if self.page == Page::Files => self.folder.hit(x, y),
            _ => None,
        }
    }
    fn tab(&mut self, back: bool) {
        let t = self.targets();
        let n = t.len();
        self.focus = t
            .iter()
            .position(|&i| i == self.focus)
            .map(|p| t[(p + if back { n - 1 } else { 1 }) % n])
            .unwrap_or(t[if back { n - 1 } else { 0 }]);
    }
    fn update_status(&mut self) {
        let disc = self.discord_enabled();
        let text = if self.ping == u64::MAX {
            "Сервер не отвечает"
        } else if self.sent == 0 && self.direct == 0 {
            if disc { "Ожидание игры · Discord" } else { "Ожидание игры" }
        } else if self.received == 0 && self.direct == 0 {
            "Ожидание трафика"
        } else if disc {
            "Подключено · Discord"
        } else {
            "Подключено"
        };
        self.status = if self.prefs & 1 != 0 && self.ping != 0 && self.ping != u64::MAX {
            if self.loss_pct > 0 {
                format!("{text} ({} мс, {}%)", self.ping, self.loss_pct)
            } else {
                format!("{text} ({} мс, ±{})", self.ping, self.jitter)
            }
        } else {
            text.into()
        };
    }
}

fn load_prefs() -> u32 {
    let mut value = 0u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(PREFS).as_ptr(),
            wide("Preferences").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut 4,
        )
    };
    if err == 0 { value & 255 } else { 5 }
}
fn save_prefs(value: u32) -> bool {
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(PREFS).as_ptr(),
            wide("Preferences").as_ptr(),
            REG_DWORD,
            (&value as *const u32).cast(),
            4,
        ) == 0
    }
}

struct ConnectionLock(usize);
impl Drop for ConnectionLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as HANDLE);
        }
    }
}
struct Session {
    st: Arc<route::Route>,
    _lock: ConnectionLock,
    last: Instant,
    last_sent: u64,
    exit: bool,
    stop_at: Option<Instant>,
    notified_down: bool,
    down_since: Option<Instant>,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.st.stop();
    }
}
enum Ready {
    Elevate,
    Active {
        session: Session,
        server: servers::Server,
        cloaked: bool,
        redundant: bool,
        auto_cloaked: bool,
    },
}

fn has_foreign_vpn(list: &[servers::Server], target_ip: Ipv4Addr, has_cloak: bool) -> bool {
    if check::local_vpn_route_for(target_ip) {
        return true;
    }
    match check::public_ip() {
        Ok(ip) => check::known_vpn_ip(ip) || list.iter().any(|s| s.ip == ip),
        Err(_) => !has_cloak,
    }
}

fn pick_best_server(
    list: &[servers::Server],
    selected: &str,
    prefer_cloak: bool,
    redundancy: bool,
) -> servers::Server {
    if selected != "auto"
        && let Some(s) = list.iter().find(|s| s.id.eq_ignore_ascii_case(selected))
    {
        return s.clone();
    }
    if list.len() <= 1 {
        return list
            .first()
            .cloned()
            .unwrap_or_else(servers::default_server);
    }
    let (tx, rx) = mpsc::channel();
    for srv in list.iter().cloned() {
        let tx = tx.clone();
        thread::spawn(move || {
            let prefer = (prefer_cloak || redundancy) && srv.cloak_port != 0 && srv.cloak_psk.is_some();
            if let Ok((ms, _)) = vpn::ping_via_temp(&srv, prefer, packet::GW) {
                let _ = tx.send((srv, ms as u128));
            }
        });
    }
    drop(tx);
    let mut best: Option<(servers::Server, u128)> = None;
    let deadline = Instant::now() + Duration::from_secs(4);
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(rem) {
            Ok((srv, ms)) => {
                if best.as_ref().is_none_or(|b| ms < b.1) {
                    best = Some((srv, ms));
                }
            }
            Err(_) => break,
        }
    }
    best.map(|b| b.0).unwrap_or_else(|| list[0].clone())
}

fn connect(
    path: PathBuf,
    list: Vec<servers::Server>,
    selected: String,
    eu_only: bool,
    prefer_cloak: bool,
    redundancy: bool,
    discord: bool,
    cancel: Arc<AtomicBool>,
) -> Result<Ready, &'static str> {
    if cancel.load(Relaxed) {
        return Err("Отменено");
    }
    let app = match validated(path) {
        Ok(p) => Some(p),
        Err(_) if discord => None,
        Err(e) => {
            identity::log_error("validated", &e);
            return Err("Выбери доступный .exe игры");
        }
    };
    let target_srv = if selected != "auto" {
        list.iter()
            .find(|s| s.id.eq_ignore_ascii_case(&selected))
            .cloned()
            .unwrap_or_else(|| list[0].clone())
    } else {
        list[0].clone()
    };
    if check::local_vpn_route_for(target_srv.ip) {
        return Err(VPN_WARNING);
    }
    match check::public_ip() {
        Ok(ip) if check::known_vpn_ip(ip) || list.iter().any(|s| s.ip == ip) => {
            return Err(VPN_WARNING);
        }
        Ok(_) => (),
        Err(e) => {
            identity::log_error("public_ip", &e);
            // Allow connecting via Cloak even if 1.1.1.1 trace is blocked by ISP, as long as local route has no VPN.
            if target_srv.cloak_psk.is_none() {
                return Err("Не удалось проверить сеть");
            }
        }
    }
    if cancel.load(Relaxed) {
        return Err("Отменено");
    }
    if unsafe { IsUserAnAdmin() } == 0 {
        return Ok(Ready::Elevate);
    }
    let mutex = unsafe { CreateMutexW(null(), 0, wide(r"Local\RobRoute.Connection").as_ptr()) };
    if mutex.is_null() {
        identity::log_error("mutex", &io::Error::last_os_error());
        return Err("Нет доступа к сетевому фильтру");
    }
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let lock = ConnectionLock(mutex as usize);
    if exists {
        return Err("Уже подключено в другом окне");
    }
    let srv = pick_best_server(&list, &selected, prefer_cloak, redundancy);
    if cancel.load(Relaxed) {
        return Err("Отменено");
    }
    let st = Arc::new(route::Route::default());
    st.eu_only.store(eu_only, Relaxed);
    st.is_rob_run
        .store(app.as_deref().is_some_and(games::is_rob_run), Relaxed);
    st.set_discord(discord);
    let mut auto_cloaked = false;
    let want_cloak = (prefer_cloak || redundancy) && srv.cloak_psk.is_some();
    let wg = {
        let state = st.clone();
        let primary = vpn::Vpn::connect(&srv, want_cloak, redundancy).map_err(|e| {
            identity::log_error("vpn_new", &e);
            if e.kind() == io::ErrorKind::NotFound {
                "Нет файла ключа RobRoute"
            } else {
                "Проверь доступ к профилю RobRoute"
            }
        })?;
        match vpn::verify(&primary, move |p| state.incoming(p)) {
            Ok(_) => primary,
            Err(first_err) if !want_cloak && srv.cloak_port != 0 && srv.cloak_psk.is_some() => {
                identity::log_error("vpn_plain_fallback", &first_err);
                if cancel.load(Relaxed) {
                    return Err("Отменено");
                }
                let fallback = vpn::Vpn::connect(&srv, true, redundancy).map_err(|e| {
                    identity::log_error("vpn_cloak_new", &e);
                    "Проверь доступ к профилю RobRoute"
                })?;
                let state2 = st.clone();
                vpn::verify(&fallback, move |p| state2.incoming(p)).map_err(|e| {
                    identity::log_error("vpn_cloak_verify", &e);
                    "Нет ответа от сервера"
                })?;
                auto_cloaked = true;
                fallback
            }
            Err(e) => {
                identity::log_error("vpn_verify", &e);
                return Err("Нет ответа от сервера");
            }
        }
    };
    if cancel.load(Relaxed) {
        return Err("Отменено");
    }
    let cloaked = wg.is_cloaked();
    let redundant = wg.is_redundant();
    st.start(wg, app, false).map_err(|e| {
        identity::log_error("driver_start", &e);
        "Не удалось запустить WinDivert"
    })?;
    identity::clear_error();
    Ok(Ready::Active {
        session: Session {
            st,
            _lock: lock,
            last: Instant::now(),
            last_sent: 0,
            exit: false,
            stop_at: None,
            notified_down: false,
            down_since: None,
        },
        server: srv,
        cloaked,
        redundant,
        auto_cloaked,
    })
}

struct Toast {
    title: String,
    body: String,
    warn: bool,
}

enum AdminMsg {
    Overview(Result<profile::AdminOverview, String>),
    Created(Result<String, String>),
    ActionDone(Result<String, String>),
}

struct App {
    v: View,
    profile: Option<profile::Profile>,
    pending: Option<Receiver<Result<Ready, &'static str>>>,
    connect_cancel: Option<Arc<AtomicBool>>,
    bench_rx: Option<Receiver<String>>,
    vpn_probe_rx: Option<Receiver<bool>>,
    vpn_wait_at: Option<Instant>,
    reconnecting: bool,
    reconnect_attempt: u32,
    reconnect_at: Option<Instant>,
    ping_servers_rx: Option<Receiver<(usize, u64)>>,
    ping_servers_left: usize,
    activate_rx: Option<Receiver<Result<profile::Profile, String>>>,
    sync_rx: Option<Receiver<profile::SyncResult>>,
    last_sync: Instant,
    update_check_rx: Option<Receiver<Option<updater::ReleaseInfo>>>,
    last_update_check: Instant,
    update_apply_rx: Option<Receiver<Result<(), String>>>,
    admin_rx: Option<Receiver<AdminMsg>>,
    session: Option<Session>,
    auto_seen_game: bool,
    expiry_notified: bool,
    tray_hint_shown: bool,
    last_logic_tick: Instant,
    toasts: Vec<Toast>,
    canvas: Canvas,
}
#[derive(PartialEq, Debug)]
enum Action {
    None,
    Show,
    Hide,
    Minimize,
    Elevate,
    PasteClipboard,
    CopyText(String, String),
    OpenServersFile,
    Exit,
}
impl App {
    fn push_toast(&mut self, title: impl Into<String>, body: impl Into<String>, warn: bool) {
        self.toasts.push(Toast {
            title: title.into(),
            body: body.into(),
            warn,
        });
    }
    fn open_games(&mut self) {
        let mut list = games::load_list();
        if !list
            .iter()
            .any(|g| g.as_os_str().eq_ignore_ascii_case(self.v.path.as_os_str()))
        {
            list.insert(0, self.v.path.clone());
            list.truncate(5);
        }
        self.v.games = list;
        self.canvas.refresh_game_icons(&self.v);
        self.v.page(Page::Games);
    }
    fn open_home(&mut self) {
        self.v.page(Page::Home);
        if let Some(s) = &self.session {
            let (hist, hlen) = s.st.history();
            self.v.history = hist;
            self.v.history_len = hlen;
        }
    }
    fn open_settings(&mut self) {
        self.v.page(Page::Settings);
        self.v.ram = format!("{:.1} МБ", memory());
        if let Some(s) = &self.session {
            let (hist, hlen) = s.st.history();
            self.v.history = hist;
            self.v.history_len = hlen;
        }
    }
    fn start_sync(&mut self) {
        if self.sync_rx.is_some() {
            return;
        }
        let Some(prof) = self.profile.clone() else {
            return;
        };
        self.last_sync = Instant::now();
        let (tx, rx) = mpsc::channel();
        self.sync_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(profile::sync_profile(&prof));
            wake_ui();
        });
    }
    fn start_admin_overview(&mut self) {
        if !self.v.is_admin || self.v.admin_busy {
            return;
        }
        self.v.admin_busy = true;
        self.v.admin_err.clear();
        let (tx, rx) = mpsc::channel();
        self.admin_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(AdminMsg::Overview(profile::admin_overview()));
            wake_ui();
        });
    }
    fn start_admin_create(&mut self) {
        if !self.v.is_admin || self.v.admin_busy {
            return;
        }
        let name = self.v.admin_name.trim().to_owned();
        if name.is_empty() {
            self.v.anim.flash_toast("Введите имя", true);
            return;
        }
        let days = self.v.admin_days;
        self.v.admin_busy = true;
        self.v.admin_err.clear();
        let (tx, rx) = mpsc::channel();
        self.admin_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(AdminMsg::Created(profile::admin_create(&name, days)));
            wake_ui();
        });
    }
    fn start_admin_op(&mut self, op: impl FnOnce() -> Result<String, String> + Send + 'static) {
        if !self.v.is_admin || self.v.admin_busy {
            return;
        }
        self.v.admin_busy = true;
        self.v.admin_confirm = None;
        let (tx, rx) = mpsc::channel();
        self.admin_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(AdminMsg::ActionDone(op()));
            wake_ui();
        });
    }
    fn start_activate(&mut self) {
        if self.v.activate_busy {
            return;
        }
        let code = profile::extract_code(&self.v.code_input);
        self.v.code_input = code.clone();
        if code.len() < 8 {
            self.v.activate_err = "Введите ключ вида ROB-XXXX-XXXX".into();
            return;
        }
        self.v.activate_busy = true;
        self.v.activate_err = "Проверка ключа…".into();
        let (tx, rx) = mpsc::channel();
        self.activate_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(profile::activate(&code));
            wake_ui();
        });
    }
    fn start_update_check(&mut self) {
        if self.update_check_rx.is_some() {
            return;
        }
        self.last_update_check = Instant::now();
        let (tx, rx) = mpsc::channel();
        self.update_check_rx = Some(rx);
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(2));
            let _ = tx.send(updater::check_update());
            wake_ui();
        });
    }
    fn start_update_apply(&mut self) {
        if self.v.update_busy {
            return;
        }
        let Some(rel) = self.v.update.clone() else {
            return;
        };
        self.auto_seen_game = true;
        if let Some(c) = self.connect_cancel.take() {
            c.store(true, Relaxed);
        }
        self.reconnecting = false;
        self.reconnect_attempt = 0;
        self.reconnect_at = None;
        self.vpn_wait_at = None;
        self.vpn_probe_rx = None;
        self.pending = None;
        let active_st = if let Some(s) = self.session.as_mut() {
            s.stop_at = Some(Instant::now());
            let _ = s.st.stop();
            self.v.mode = Mode::Stopping;
            self.v.status = "Обновление…".into();
            Some(s.st.clone())
        } else {
            self.v.idle();
            None
        };
        self.v.update_busy = true;
        self.v.update_err.clear();
        let (tx, rx) = mpsc::channel();
        self.update_apply_rx = Some(rx);
        thread::spawn(move || {
            if let Some(st) = active_st {
                let deadline = Instant::now() + Duration::from_secs(3);
                while !st.finished() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(50));
                }
            }
            let _ = tx.send(updater::download_and_apply(&rel));
            wake_ui();
        });
    }
    fn start(&mut self) {
        if self.v.page == Page::Activate || self.v.update_busy {
            return;
        }
        if !self.v.can_select()
            && !matches!(self.v.mode, Mode::WaitingVpn | Mode::Reconnecting)
        {
            return;
        }
        self.vpn_wait_at = None;
        self.vpn_probe_rx = None;
        if let Some(old) = self.connect_cancel.take() {
            old.store(true, Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.connect_cancel = Some(cancel.clone());
        if !self.reconnecting {
            self.v.page(Page::Home);
            self.v.mode = Mode::Checking;
            self.v.status = "Проверка маршрута…".into();
        } else {
            self.v.mode = Mode::Reconnecting;
            self.v.status = "Переподключение…".into();
            self.v.hot = Item::None;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let path = self.v.path.clone();
        let list = servers::load_all();
        self.v.servers = list.clone();
        let selected = self.v.selected_server.clone();
        let eu_only = self.v.prefs & 8 != 0;
        let prefer_cloak = self.v.prefs & 16 != 0;
        let redundancy = self.v.prefs & 64 != 0;
        let discord = self.v.discord_enabled();
        thread::spawn(move || {
            let _ = tx.send(connect(
                path,
                list,
                selected,
                eu_only,
                prefer_cloak,
                redundancy,
                discord,
                cancel,
            ));
            wake_ui();
        });
    }
    fn start_server_pings(&mut self) {
        if self.v.ping_servers_busy {
            return;
        }
        self.v.servers = servers::load_all();
        let count = self.v.servers.len().min(4);
        self.v.server_pings = vec![Some(0); self.v.servers.len()];
        if count == 0 {
            return;
        }
        self.v.ping_servers_busy = true;
        self.ping_servers_left = count;
        let (tx, rx) = mpsc::channel();
        self.ping_servers_rx = Some(rx);
        let active_route = self.session.as_ref().map(|s| s.st.clone());
        let active_ip = active_route.as_ref().and_then(|st| st.server_ip());
        for (idx, srv) in self.v.servers.iter().take(count).cloned().enumerate() {
            let tx = tx.clone();
            let active = if active_ip == Some(srv.ip) {
                active_route.clone()
            } else {
                None
            };
            thread::spawn(move || {
                // If already connected to this server, NEVER open a second WG handshake (it would hijack the live session!).
                // Measure true 1x RTT through the active tunnel or via warm 3-probe median when disconnected.
                let rtt = if let Some(st) = active {
                    st.ping_target(packet::GW).or_else(|| {
                        let ms = st.latency.load(Relaxed);
                        (1..10_000).contains(&ms).then_some(ms)
                    })
                } else {
                    vpn::ping_server(&srv).or_else(|| check::direct_ping(srv.ip.octets()))
                };
                let _ = tx.send((idx, rtt.unwrap_or(u64::MAX)));
                wake_ui();
            });
        }
    }
    fn start_bench(&mut self) {
        if self.v.bench_busy {
            return;
        }
        self.v.bench_busy = true;
        self.v.bench_text = "Замер…".into();
        let (tx, rx) = mpsc::channel();
        self.bench_rx = Some(rx);
        let active_route = self.session.as_ref().map(|s| s.st.clone());
        let srv = self.v.chosen_server().clone();
        let prefer_cloak =
            (self.v.prefs & 16 != 0 || self.v.prefs & 64 != 0) && srv.cloak_psk.is_some();
        thread::spawn(move || {
            let direct = check::direct_ping(check::EU_BENCH);
            let via_vps = if let Some(st) = active_route {
                st.ping_target(check::EU_BENCH)
            } else {
                vpn::ping_via_temp(&srv, prefer_cloak, check::EU_BENCH)
                    .ok()
                    .map(|v| v.0)
            };
            let text = match (direct, via_vps) {
                (Some(d), Some(v)) => format!("Напрямую {d} мс, сервер {v} мс"),
                (None, Some(v)) => format!("Напрямую —, сервер {v} мс"),
                (Some(d), None) => format!("Напрямую {d} мс, сервер —"),
                (None, None) => "Нет ответа".into(),
            };
            let _ = tx.send(text);
            wake_ui();
        });
    }
    fn toggle_pref_bit(&mut self, bit: u32) {
        if bit == 128 && !self.v.can_use_discord() {
            return;
        }
        let flags = self.v.prefs ^ bit;
        if save_prefs(flags) {
            self.v.prefs = flags;
            if bit == 8
                && let Some(s) = self.session.as_ref()
            {
                s.st.eu_only.store(flags & 8 != 0, Relaxed);
            }
            if bit == 128 {
                let on = flags & 128 != 0;
                if let Some(s) = self.session.as_mut() {
                    s.st.set_discord(on);
                    if !on {
                        // Calm 12s grace window before game-exit auto-disconnect can trigger
                        s.last = Instant::now();
                    }
                } else if on {
                    self.v
                        .anim
                        .flash_toast("Включите маршрут для работы Discord", false);
                }
            }
            if bit == 16 && self.session.is_some() {
                self.v
                    .anim
                    .flash_toast("Применится при следующем подключении", false);
            }
            if bit == 64 {
                let on = flags & 64 != 0;
                if let Some(s) = self.session.as_ref() {
                    if self.v.cloaked {
                        s.st.set_redundancy(on);
                        self.v.redundant = on;
                    } else if on {
                        self.v
                            .anim
                            .flash_toast("Применится при следующем подключении", false);
                    }
                }
            }
            if bit == 32 && self.v.mode == Mode::Idle {
                self.auto_seen_game = owners::is_running(&self.v.path);
                self.v.idle();
            }
        } else {
            self.v.ram = "Ошибка".into();
        }
        if self.v.mode == Mode::Running {
            self.v.update_status();
        }
    }
    fn cancel_waiting(&mut self) {
        if let Some(c) = self.connect_cancel.take() {
            c.store(true, Relaxed);
        }
        self.reconnecting = false;
        self.reconnect_attempt = 0;
        self.reconnect_at = None;
        self.vpn_wait_at = None;
        self.vpn_probe_rx = None;
        self.pending = None;
        self.v.idle();
    }
    fn toggle_power(&mut self) -> Action {
        if self.v.page == Page::Activate {
            return Action::Show;
        }
        if self.v.update_busy {
            return Action::None;
        }
        match self.v.mode {
            Mode::Running => {
                self.reconnecting = false;
                self.auto_seen_game = true;
                self.stop(false)
            }
            Mode::Checking | Mode::WaitingVpn | Mode::Reconnecting => {
                self.auto_seen_game = true;
                self.cancel_waiting();
                Action::None
            }
            _ => {
                self.reconnecting = false;
                self.start();
                Action::None
            }
        }
    }
    fn stop(&mut self, exit: bool) -> Action {
        if exit {
            self.reconnecting = false;
            self.vpn_wait_at = None;
        }
        if let Some(s) = self.session.as_mut() {
            s.exit |= exit;
            if s.stop_at.is_none() {
                if s.st.stop().is_err() {
                    return if s.exit { Action::Exit } else { Action::None };
                }
                s.stop_at = Some(Instant::now());
                self.v.mode = Mode::Stopping;
                self.v.status = "Отключение…".into();
                self.v.hot = Item::None;
                self.v.focus = Item::None;
            }
            Action::None
        } else if exit {
            Action::Exit
        } else {
            Action::None
        }
    }
    fn activate(&mut self, item: Item) -> Action {
        use Item::*;
        if !self.v.targets().contains(&item) {
            return Action::None;
        }
        match item {
            Close => {
                if self.v.page == Page::Activate {
                    return Action::Exit;
                }
                if !self.tray_hint_shown {
                    self.tray_hint_shown = true;
                    self.push_toast(
                        "RobRoute свёрнут в трей",
                        "Кликни по значку рядом с часами, чтобы вернуть окно",
                        false,
                    );
                }
                return Action::Hide;
            }
            Minimize => return Action::Minimize,
            CodeBox => self.v.focus = Item::CodeBox,
            PasteCode => return Action::PasteClipboard,
            ActivateBtn => self.start_activate(),
            UpdateBanner => self.start_update_apply(),
            Dock(0) => self.open_home(),
            Dock(1) => self.open_games(),
            Dock(2) => {
                self.v.servers_return = Page::Servers;
                self.v.page(Page::Servers);
                self.start_server_pings();
            }
            Dock(3) => self.open_settings(),
            Dock(4) if self.v.is_admin => {
                self.v.admin_return = Page::Home;
                self.v.page(Page::Admin);
                self.start_admin_overview();
            }
            Dock(_) => (),
            CopyDiag => {
                let report = profile::build_diagnostics(
                    &self.v.profile_code,
                    self.v.days_left,
                    &self.v.chosen_server().name,
                    &self.v.game_name(),
                    &self.v.status,
                    self.v.prefs,
                    self.v.ping,
                    self.v.jitter,
                    self.v.loss_pct,
                    self.v.sent,
                    self.v.received,
                    self.v.rescued,
                    self.v.can_use_discord().then(|| self.v.discord_enabled()),
                );
                return Action::CopyText(report, "Диагностика скопирована".into());
            }
            ChangeKey => {
                profile::clear();
                servers::clear_remote_cache();
                self.sync_rx = Option::None;
                self.profile = Option::None;
                self.v.profile_code.clear();
                self.v.profile_label.clear();
                self.v.allow_discord = false;
                self.v.prefs &= !128;
                self.v.days_left = -1;
                self.v.code_input.clear();
                self.v.activate_err.clear();
                self.v.page(Page::Activate);
            }
            Refresh if self.v.page == Page::Admin => self.start_admin_overview(),
            Refresh => self.start_server_pings(),
            Back if self.v.page == Page::Files => self.v.page(Page::Games),
            Back => self.open_home(),
            Game => self.open_games(),
            HomeServer => {
                self.v.servers_return = Page::Home;
                self.v.page(Page::Servers);
                self.start_server_pings();
            }
            Bench => self.start_bench(),
            ServerAuto => {
                if servers::save_selected("auto") {
                    self.v.selected_server = "auto".into();
                    let best = self
                        .v
                        .servers
                        .iter()
                        .enumerate()
                        .filter_map(|(i, s)| {
                            let ms = self.v.server_pings.get(i).copied().flatten()?;
                            (ms > 0 && ms != u64::MAX).then_some((ms, s))
                        })
                        .min_by_key(|(ms, _)| *ms)
                        .map(|(_, s)| s.clone())
                        .or_else(|| self.v.servers.first().cloned());
                    if let Some(s) = best {
                        self.v.active_server = s;
                    }
                }
                if self.v.servers_return == Page::Home {
                    self.open_home();
                } else {
                    self.v.anim.flash_toast("Выбран автовыбор", false);
                }
            }
            ServerPick(idx) => {
                if let Some(srv) = self.v.servers.get(idx).cloned() {
                    let name = srv.name.clone();
                    if servers::save_selected(&srv.id) {
                        self.v.selected_server = srv.id.clone();
                        self.v.active_server = srv;
                    }
                    if self.v.servers_return == Page::Home {
                        self.open_home();
                    } else {
                        self.v.anim.flash_toast(format!("Сервер: {name}"), false);
                    }
                }
            }
            EditServers => {
                servers::ensure_sample_config();
                return Action::OpenServersFile;
            }
            // Admin panel actions
            AdminName => self.v.focus = Item::AdminName,
            AdminDays(d) => self.v.admin_days = d,
            AdminCreate => self.start_admin_create(),
            AdminFilter(f) => {
                self.v.admin_filter = f;
                self.v.admin_page = 0;
                self.v.admin_confirm = Option::None;
            }
            AdminPrev => {
                self.v.admin_page = self.v.admin_page.saturating_sub(1);
                self.v.admin_confirm = Option::None;
            }
            AdminNext => {
                self.v.admin_page += 1;
                self.v.admin_confirm = Option::None;
            }
            AdminCopy(idx) => {
                let list = self.v.admin_filtered_keys();
                if let Some(row) = list.get(self.v.admin_page * ADMIN_PER_PAGE + idx) {
                    let code = row.code.clone();
                    return Action::CopyText(code.clone(), format!("Скопирован: {code}"));
                }
            }
            AdminExtend(idx) => {
                let list = self.v.admin_filtered_keys();
                if let Some(row) = list.get(self.v.admin_page * ADMIN_PER_PAGE + idx) {
                    let code = row.code.clone();
                    let label = row.label.clone();
                    self.start_admin_op(move || {
                        profile::admin_extend(&code, 30)?;
                        Ok(format!("{label}: +30 дн."))
                    });
                }
            }
            AdminReset(idx) => {
                let list = self.v.admin_filtered_keys();
                if let Some(row) = list.get(self.v.admin_page * ADMIN_PER_PAGE + idx) {
                    self.v.admin_confirm = Some(AdminPendingConfirm::Reset(row.code.clone()));
                }
            }
            AdminRevoke(idx) => {
                let list = self.v.admin_filtered_keys();
                if let Some(row) = list.get(self.v.admin_page * ADMIN_PER_PAGE + idx) {
                    self.v.admin_confirm = Some(AdminPendingConfirm::Revoke(row.code.clone()));
                }
            }
            AdminCancel => self.v.admin_confirm = Option::None,
            AdminConfirm => {
                if let Some(conf) = self.v.admin_confirm.take() {
                    match conf {
                        AdminPendingConfirm::Reset(code) => self.start_admin_op(move || {
                            profile::admin_reset_pc(&code)?;
                            Ok(format!("Привязка ПК сброшена ({code})"))
                        }),
                        AdminPendingConfirm::Revoke(code) => self.start_admin_op(move || {
                            profile::admin_revoke(&code)?;
                            Ok(format!("Отозван ({code})"))
                        }),
                    }
                }
            }
            Power => return self.toggle_power(),
            GamePick(idx) => {
                if let Some(path) = self.v.games.get(idx).cloned() {
                    self.select(path);
                }
            }
            Browse | Up | Drives | Entry(_) | Prev | Next => self.browse(item),
            Ping => self.toggle_pref_bit(1),
            Mini => self.toggle_pref_bit(2),
            Auto => self.toggle_pref_bit(4),
            Eu => self.toggle_pref_bit(8),
            Cloak => self.toggle_pref_bit(16),
            AutoConn => self.toggle_pref_bit(32),
            Redund => self.toggle_pref_bit(64),
            Discord => self.toggle_pref_bit(128),
            None => (),
        }
        Action::None
    }
    fn select(&mut self, path: PathBuf) {
        let gname = games::display_name(&path);
        self.v.games = games::remember(&path);
        self.v.path = path.clone();
        self.auto_seen_game = false;
        if let Some(s) = self.session.as_mut() {
            let valid_app = validated(path).ok();
            let is_rr = valid_app.as_deref().is_some_and(games::is_rob_run);
            s.st.set_game(valid_app, is_rr);
            s.last = Instant::now();
            self.open_home();
            self.v.anim.flash_toast(format!("Игра: {gname}"), false);
        } else {
            if self.v.can_select() {
                self.v.idle();
            }
            self.open_home();
        }
        self.canvas.select_icon(&self.v);
        self.canvas.refresh_game_icons(&self.v);
    }
    fn tick(&mut self, visible: bool) -> (Action, bool) {
        self.last_logic_tick = Instant::now();
        let mut dirty = false;
        if let Some(until) = self.v.anim.inline_toast_until
            && Instant::now() >= until
        {
            self.v.anim.inline_toast_until = None;
            self.v.anim.inline_toast.clear();
            dirty = true;
        }
        if visible && self.v.page == Page::Settings {
            let r = format!("{:.1} МБ", memory());
            if self.v.ram != r {
                self.v.ram = r;
                dirty = true;
            }
        }
        // Periodic background sync (every 15 min) & update check (every 6 hours) for tray users.
        if self.profile.is_some()
            && self.last_sync.elapsed() >= Duration::from_secs(900)
        {
            self.start_sync();
        }
        if self.last_update_check.elapsed() >= Duration::from_secs(21600) {
            self.start_update_check();
        }
        // Admin panel async responses
        if let Some(rx) = &self.admin_rx {
            match rx.try_recv() {
                Ok(AdminMsg::Overview(Ok(ov))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    self.v.admin_err.clear();
                    self.v.admin_data = Some(ov);
                    self.v.clamp_admin_page();
                    dirty = true;
                }
                Ok(AdminMsg::Overview(Err(e))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    if self.v.admin_data.is_some() && self.v.page == Page::Admin {
                        self.v.anim.flash_toast(e.clone(), true);
                    }
                    self.v.admin_err = e;
                    dirty = true;
                }
                Ok(AdminMsg::Created(Ok(code))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    self.v.admin_name.clear();
                    if self.v.page == Page::Admin {
                        self.start_admin_overview();
                    }
                    return (
                        Action::CopyText(code.clone(), format!("Создан и скопирован: {code}")),
                        true,
                    );
                }
                Ok(AdminMsg::Created(Err(e))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    if self.v.page == Page::Admin {
                        self.v.anim.flash_toast(e, true);
                    }
                    dirty = true;
                }
                Ok(AdminMsg::ActionDone(Ok(msg))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    if self.v.page == Page::Admin {
                        self.v.anim.flash_toast(msg, false);
                        self.start_admin_overview();
                    }
                    dirty = true;
                }
                Ok(AdminMsg::ActionDone(Err(e))) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    if self.v.page == Page::Admin {
                        self.v.anim.flash_toast(e, true);
                    }
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.admin_rx = None;
                    self.v.admin_busy = false;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        // Live subscription /api/sync result
        if let Some(rx) = &self.sync_rx {
            match rx.try_recv() {
                Ok(profile::SyncResult::Active { profile: p, days_left }) => {
                    self.sync_rx = None;
                    self.v.profile_label = p.label.clone();
                    self.v.profile_code = p.code.clone();
                    self.v.allow_discord = p.allow_discord;
                    if !self.v.can_use_discord() {
                        self.v.prefs &= !128;
                        if let Some(s) = self.session.as_ref() {
                            s.st.set_discord(false);
                        }
                    }
                    self.v.days_left = days_left;
                    self.profile = Some(p);
                    self.v.servers = servers::load_all();
                    self.v.server_pings.resize(self.v.servers.len(), None);
                    if let Some(s) = self
                        .v
                        .servers
                        .iter()
                        .find(|x| x.id.eq_ignore_ascii_case(&self.v.active_server.id))
                        .cloned()
                    {
                        self.v.active_server = s;
                    }
                    if days_left > 0 && days_left <= 3 && !self.expiry_notified {
                        self.expiry_notified = true;
                        self.push_toast(
                            format!("Ключ истекает через {days_left} дн."),
                            "Попроси владельца продлить доступ",
                            true,
                        );
                    }
                    if self.v.mode == Mode::Idle {
                        unsafe {
                            K32EmptyWorkingSet(GetCurrentProcess());
                        }
                    }
                    dirty = true;
                }
                Ok(profile::SyncResult::Rejected(reason)) => {
                    self.sync_rx = None;
                    self.cancel_waiting();
                    if let Some(s) = self.session.as_mut() {
                        let _ = s.st.stop();
                    }
                    self.session = None;
                    profile::clear();
                    servers::clear_remote_cache();
                    self.profile = None;
                    self.v.profile_code.clear();
                    self.v.profile_label.clear();
                    self.v.allow_discord = false;
                    self.v.prefs &= !128;
                    self.v.days_left = -1;
                    self.v.idle();
                    self.v.activate_err = reason.clone();
                    self.v.page(Page::Activate);
                    self.push_toast("Доступ закрыт", reason, true);
                    return (Action::Show, true);
                }
                Ok(profile::SyncResult::Offline) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.sync_rx = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(rx) = &self.activate_rx {
            match rx.try_recv() {
                Ok(Ok(prof)) => {
                    self.activate_rx = None;
                    self.v.activate_busy = false;
                    self.v.activate_err.clear();
                    self.v.profile_code = prof.code.clone();
                    self.v.profile_label = prof.label.clone();
                    self.v.allow_discord = prof.allow_discord;
                    if !self.v.can_use_discord() {
                        self.v.prefs &= !128;
                    }
                    self.v.days_left = profile::days_left(prof.expires_at);
                    self.profile = Some(prof.clone());
                    self.v.servers = servers::load_all();
                    if let Some(s) = self.v.servers.first().cloned() {
                        self.v.active_server = s;
                    }
                    self.v.page(Page::Home);
                    self.v.idle();
                    self.push_toast(
                        "RobRoute активирован",
                        format!("Профиль: {}", prof.label),
                        false,
                    );
                    dirty = true;
                }
                Ok(Err(msg)) => {
                    self.activate_rx = None;
                    self.v.activate_busy = false;
                    self.v.activate_err = msg;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.activate_rx = None;
                    self.v.activate_busy = false;
                    self.v.activate_err = "Ошибка активации".into();
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(rx) = &self.update_check_rx {
            match rx.try_recv() {
                Ok(Some(rel)) => {
                    self.update_check_rx = None;
                    if self.v.page != Page::Activate {
                        self.push_toast(
                            format!("Доступна версия {}", rel.version),
                            "Открой RobRoute и нажми «Обновить»",
                            false,
                        );
                    }
                    self.v.update = Some(rel);
                    self.v.update_err.clear();
                    dirty = true;
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.update_check_rx = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(rx) = &self.update_apply_rx {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    self.update_apply_rx = None;
                    return (Action::Exit, true);
                }
                Ok(Err(msg)) => {
                    self.update_apply_rx = None;
                    self.v.update_busy = false;
                    self.v.update_err = msg.clone();
                    self.v.anim.flash_toast(msg.clone(), true);
                    self.push_toast("Ошибка обновления", msg, true);
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.update_apply_rx = None;
                    self.v.update_busy = false;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(rx) = &self.ping_servers_rx {
            let mut done = false;
            loop {
                match rx.try_recv() {
                    Ok((idx, ms)) => {
                        if let Some(slot) = self.v.server_pings.get_mut(idx) {
                            *slot = Some(ms);
                        }
                        self.ping_servers_left = self.ping_servers_left.saturating_sub(1);
                        dirty = true;
                        if self.ping_servers_left == 0 {
                            done = true;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
            if done {
                self.v.ping_servers_busy = false;
                self.ping_servers_rx = None;
                dirty = true;
            }
        }
        if let Some(rx) = &self.bench_rx {
            match rx.try_recv() {
                Ok(text) => {
                    self.v.bench_text = text;
                    self.v.bench_busy = false;
                    self.bench_rx = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.v.bench_text = "Ошибка замера".into();
                    self.v.bench_busy = false;
                    self.bench_rx = None;
                    dirty = true;
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        if let Some(rx) = &self.pending {
            let r = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return (Action::None, dirty),
                Err(_) => Err("Подключение прервано"),
            };
            self.pending = None;
            dirty = true;
            match r {
                Err(VPN_WARNING) => {
                    let was_waiting = self.v.mode == Mode::WaitingVpn;
                    self.reconnecting = false;
                    self.v.idle();
                    self.v.page(Page::Home);
                    self.v.mode = Mode::WaitingVpn;
                    self.v.status = "Отключите другой VPN".into();
                    self.vpn_wait_at = Some(Instant::now() + Duration::from_secs(3));
                    if !was_waiting {
                        self.push_toast(
                            "Отключите другой VPN",
                            "Подключение начнётся автоматически",
                            true,
                        );
                        return (Action::Show, true);
                    }
                }
                Err(_) if self.reconnecting => {
                    self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
                    let wait = (3 * self.reconnect_attempt as u64).min(15);
                    self.v.mode = Mode::Reconnecting;
                    self.v.status = format!("Переподключение ({wait} с)…");
                    self.reconnect_at = Some(Instant::now() + Duration::from_secs(wait));
                    if self.reconnect_attempt == 2 {
                        self.start_sync();
                    }
                }
                Err("Отменено") => {
                    self.connect_cancel = None;
                    self.v.idle();
                }
                Err(e) => {
                    self.connect_cancel = None;
                    self.v.fail(e);
                    if e == "Нет ответа от сервера" {
                        self.start_sync();
                    }
                    self.push_toast("RobRoute", e, true);
                    return (Action::Show, true);
                }
                Ok(Ready::Elevate) => return (Action::Elevate, true),
                Ok(Ready::Active {
                    session,
                    server,
                    cloaked,
                    redundant,
                    auto_cloaked,
                }) => {
                    let was_reconn = self.reconnecting;
                    self.reconnecting = false;
                    self.reconnect_attempt = 0;
                    self.reconnect_at = None;
                    self.v.mode = Mode::Running;
                    self.v.active_server = server.clone();
                    self.v.cloaked = cloaked;
                    self.v.redundant = redundant;
                    self.session = Some(session);
                    self.v.update_status();
                    if was_reconn {
                        self.push_toast("Связь восстановлена", server.name, false);
                    } else if auto_cloaked {
                        self.push_toast(
                            "Включена маскировка",
                            format!("{} · переход на защищённый UDP 443", server.name),
                            false,
                        );
                    } else {
                        let extra = if redundant {
                            " · Анти-потери"
                        } else if cloaked {
                            " · Анти-DPI"
                        } else if self.v.prefs & 8 != 0 {
                            " · Только Европа"
                        } else {
                            ""
                        };
                        let disc_tag = if self.v.discord_enabled() {
                            " · Discord"
                        } else {
                            ""
                        };
                        self.push_toast(
                            "RobRoute подключён",
                            format!("{}{extra}{disc_tag}", server.name),
                            false,
                        );
                    }
                    if !was_reconn && self.v.prefs & 2 != 0 {
                        return (Action::Hide, true);
                    }
                }
            }
        }
        if self.v.mode == Mode::WaitingVpn && self.pending.is_none() {
            if let Some(rx) = &self.vpn_probe_rx {
                match rx.try_recv() {
                    Ok(false) => {
                        self.vpn_probe_rx = None;
                        self.vpn_wait_at = None;
                        self.push_toast("VPN отключён", "Подключаем игровой маршрут…", false);
                        self.start();
                        return (Action::None, true);
                    }
                    Ok(true) | Err(mpsc::TryRecvError::Disconnected) => {
                        self.vpn_probe_rx = None;
                        self.vpn_wait_at = Some(Instant::now() + Duration::from_secs(3));
                    }
                    Err(mpsc::TryRecvError::Empty) => (),
                }
            } else if self.vpn_wait_at.is_some_and(|t| Instant::now() >= t) {
                let (tx, rx) = mpsc::channel();
                self.vpn_probe_rx = Some(rx);
                let list = self.v.servers.clone();
                let chosen = self.v.chosen_server().clone();
                thread::spawn(move || {
                    let _ = tx.send(has_foreign_vpn(&list, chosen.ip, chosen.cloak_psk.is_some()));
                    wake_ui();
                });
            }
        }
        if self.v.mode == Mode::Reconnecting
            && self.reconnecting
            && self.session.is_none()
            && self.pending.is_none()
            && self.reconnect_at.is_some_and(|t| Instant::now() >= t)
        {
            self.reconnect_at = None;
            self.start();
            return (Action::None, true);
        }
        if let Some(s) = self.session.as_mut() {
            if s.st.finished() {
                let exit = s.exit;
                let was_stop = s.stop_at.is_some();
                self.session = None;
                if exit {
                    return (Action::Exit, true);
                }
                if self.reconnecting {
                    self.v.idle();
                    self.v.mode = Mode::Reconnecting;
                    self.v.status = "Переподключение…".into();
                    self.reconnect_at = Some(Instant::now() + Duration::from_secs(1));
                } else if was_stop {
                    self.v.idle();
                    if self.v.update_busy {
                        self.v.status = "Обновление…".into();
                    }
                } else {
                    self.v.fail("Сетевой фильтр остановлен");
                    self.push_toast("RobRoute", "Сетевой фильтр остановлен", true);
                }
                dirty = true;
            } else if let Some(time) = s.stop_at {
                if time.elapsed() >= Duration::from_secs(3) {
                    let exit = s.exit;
                    self.session = None;
                    if exit {
                        return (Action::Exit, true);
                    }
                    if self.reconnecting {
                        self.v.idle();
                        self.v.mode = Mode::Reconnecting;
                        self.v.status = "Переподключение…".into();
                        self.reconnect_at = Some(Instant::now() + Duration::from_secs(2));
                    } else {
                        self.v.fail("Тайм-аут остановки фильтра");
                    }
                    dirty = true;
                }
            } else {
                let old_ping = self.v.ping;
                let old_loss = self.v.loss_pct;
                let old_sent = self.v.sent;
                let old_recv = self.v.received;
                let old_lost = self.v.lost;
                self.v.ping = s.st.latency.load(Relaxed);
                self.v.jitter = s.st.jitter.load(Relaxed);
                self.v.loss_pct = s.st.loss_pct.load(Relaxed);
                self.v.sent = s.st.sent.load(Relaxed);
                self.v.received = s.st.received.load(Relaxed);
                self.v.direct = s.st.direct.load(Relaxed);
                self.v.lost = s.st.dropped.load(Relaxed);
                self.v.rescued = s.st.rescued();
                if visible && matches!(self.v.page, Page::Home | Page::Settings) {
                    let (hist, hlen) = s.st.history();
                    if self.v.history_len != hlen || self.v.history != hist {
                        self.v.history = hist;
                        self.v.history_len = hlen;
                        dirty = true;
                    }
                }
                let prev_status = self.v.status.clone();
                self.v.update_status();
                if self.v.status != prev_status
                    || (visible
                        && matches!(self.v.page, Page::Home | Page::Settings)
                        && (old_ping != self.v.ping
                            || old_loss != self.v.loss_pct
                            || old_sent != self.v.sent
                            || old_recv != self.v.received
                            || old_lost != self.v.lost))
                {
                    dirty = true;
                }
                if self.v.ping == u64::MAX {
                    let since = *s.down_since.get_or_insert_with(Instant::now);
                    if !s.notified_down {
                        s.notified_down = true;
                        self.toasts.push(Toast {
                            title: "Связь пропала".into(),
                            body: "Пробую переподключиться автоматически…".into(),
                            warn: true,
                        });
                    }
                    if since.elapsed() >= Duration::from_secs(6) {
                        self.reconnecting = true;
                        self.reconnect_attempt = 1;
                        return (self.stop(false), true);
                    }
                } else if self.v.ping > 0 {
                    s.notified_down = false;
                    s.down_since = None;
                }
                if self.v.prefs & 4 != 0 && !self.v.discord_enabled() {
                    let activity = self.v.sent.saturating_add(self.v.direct);
                    if activity != s.last_sent
                        || (activity > 0
                            && owners::matches(s.st.pid.load(Relaxed) as u32, &self.v.path))
                    {
                        s.last = Instant::now();
                    }
                    s.last_sent = activity;
                    if s.last.elapsed().as_secs() >= if activity > 0 { 12 } else { 300 } {
                        self.auto_seen_game = false;
                        self.reconnecting = false;
                        self.push_toast(
                            "Маршрут отключён",
                            "Игра закрыта. RobRoute свёрнут в трей.",
                            false,
                        );
                        return (self.stop(false), true);
                    }
                }
            }
        } else if self.v.page != Page::Activate
            && !self.v.update_busy
            && self.v.prefs & 32 != 0
            && self.v.can_select()
        {
            let running = owners::is_running(&self.v.path);
            if running && !self.auto_seen_game {
                self.auto_seen_game = true;
                let gname = self.v.game_name();
                self.push_toast(
                    format!("Запущена {gname}"),
                    "Подключаем игровой маршрут…",
                    false,
                );
                self.start();
                dirty = true;
            } else if !running {
                self.auto_seen_game = false;
            }
        }
        (Action::None, dirty)
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TRAY: RefCell<Option<tray::Tray>> = const { RefCell::new(None) };
}
fn app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|a| f(a.as_mut().unwrap()))
}
fn flush_toasts() {
    let items = app(|a| std::mem::take(&mut a.toasts));
    if items.is_empty() {
        return;
    }
    TRAY.with_borrow(|t| {
        if let Some(t) = t.as_ref() {
            for toast in items {
                t.notify(&toast.title, &toast.body, toast.warn);
            }
        }
    });
}
fn tray_sync() {
    let (tip, state) = app(|a| (tray::tooltip_for(&a.v), tray::state_for(&a.v)));
    TRAY.with_borrow_mut(|t| {
        if let Some(t) = t.as_mut() {
            t.sync(&tip, state);
        }
    });
}
fn tray_remove() {
    TRAY.with_borrow_mut(|t| {
        if let Some(t) = t.as_mut() {
            t.remove();
        }
    });
}
fn restore_window(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
    }
    app(|a| {
        if a.v.page == Page::Settings {
            a.v.ram = format!("{:.1} МБ", memory());
        }
    });
}
fn redraw(hwnd: HWND) {
    unsafe {
        if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}
fn sync_anim_timer(hwnd: HWND) {
    unsafe {
        let vis = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
        let active = vis && app(|a| a.v.anim_needs_tick());
        if active {
            if !ANIM_RUNNING.swap(true, Relaxed) {
                app(|a| a.v.anim.last_step = Instant::now());
                SetTimer(hwnd, TIMER_ANIM, 16, None);
            }
        } else if ANIM_RUNNING.swap(false, Relaxed) {
            KillTimer(hwnd, TIMER_ANIM);
        }
    }
}
fn elevate(hwnd: HWND) -> bool {
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    let params = app(|a| wide(&format!("--play \"{}\"", a.v.path.display())));
    unsafe {
        ShellExecuteW(
            hwnd,
            wide("runas").as_ptr(),
            wide(&exe.to_string_lossy()).as_ptr(),
            params.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        ) as usize
            > 32
    }
}
fn handle(hwnd: HWND, action: Action) {
    unsafe {
        match action {
            Action::Elevate => {
                if elevate(hwnd) {
                    tray_remove();
                    DestroyWindow(hwnd);
                    return;
                }
                app(|a| a.v.fail("Запуск отменён"));
                restore_window(hwnd);
            }
            Action::Show => {
                restore_window(hwnd);
            }
            Action::Hide => {
                let is_idle = app(|a| {
                    a.v.hot = Item::None;
                    a.v.down = Item::None;
                    a.canvas.trim_cache();
                    a.v.mode == Mode::Idle
                });
                KillTimer(hwnd, TIMER_ANIM);
                ANIM_RUNNING.store(false, Relaxed);
                ShowWindow(hwnd, SW_HIDE);
                if is_idle {
                    K32EmptyWorkingSet(GetCurrentProcess());
                }
            }
            Action::Minimize => {
                KillTimer(hwnd, TIMER_ANIM);
                ANIM_RUNNING.store(false, Relaxed);
                ShowWindow(hwnd, SW_MINIMIZE);
            }
            Action::PasteClipboard => {
                if let Some(clip) = read_clipboard_text(hwnd) {
                    app(|a| {
                        if a.v.page == Page::Activate && !a.v.activate_busy {
                            let extracted = profile::extract_code(&clip);
                            if extracted.len() >= 8 {
                                a.v.code_input = extracted;
                                a.v.activate_err.clear();
                                a.v.anim.flash_toast("Ключ вставлен", false);
                            } else {
                                a.v.anim.flash_toast("В буфере нет ключа ROB-XXXX-XXXX", true);
                            }
                        } else if a.v.page == Page::Admin && !a.v.admin_busy {
                            let clean: String = clip
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(24)
                                .collect();
                            if !clean.trim().is_empty() {
                                a.v.admin_name = clean;
                                a.v.focus = Item::AdminName;
                            }
                        }
                    });
                } else {
                    app(|a| {
                        if a.v.page == Page::Activate && !a.v.activate_busy {
                            a.v.anim.flash_toast("Буфер обмена пуст", true);
                        }
                    });
                }
            }
            Action::CopyText(text, toast) => {
                if write_clipboard_text(hwnd, &text) {
                    app(|a| a.v.anim.flash_toast(toast, false));
                }
            }
            Action::OpenServersFile => {
                if let Some(p) = servers::config_path() {
                    let arg = format!("\"{}\"", p.display());
                    ShellExecuteW(
                        hwnd,
                        wide("open").as_ptr(),
                        wide("notepad.exe").as_ptr(),
                        wide(&arg).as_ptr(),
                        null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
            Action::Exit => {
                KillTimer(hwnd, TIMER_LOGIC);
                KillTimer(hwnd, TIMER_ANIM);
                tray_remove();
                DestroyWindow(hwnd);
                return;
            }
            Action::None => (),
        }
        flush_toasts();
        tray_sync();
        let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
        let delay = app(|a| match a.v.mode {
            Mode::Checking | Mode::Stopping => 100,
            _ if a.v.bench_busy
                || a.v.ping_servers_busy
                || a.v.activate_busy
                || a.v.update_busy
                || a.v.admin_busy =>
            {
                150
            }
            _ if a.v.anim.inline_toast_until.is_some() => 250,
            Mode::WaitingVpn | Mode::Reconnecting => 500,
            Mode::Running => 750,
            _ if a.update_check_rx.is_some() || a.sync_rx.is_some() => 400,
            _ if visible && matches!(a.v.page, Page::Activate | Page::Admin) => 530,
            _ if visible && a.v.page == Page::Settings => 1200,
            _ if a.v.prefs & 32 != 0 && a.v.page != Page::Activate => 2000,
            _ if a.profile.is_some() => 60_000,
            _ => 0,
        });
        if delay == 0 {
            KillTimer(hwnd, TIMER_LOGIC);
        } else {
            SetTimer(hwnd, TIMER_LOGIC, delay, None);
        }
        // Re-evaluate hover item under current cursor after any page/state transition
        if visible {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 {
                let target = app(|a| {
                    if pt.x >= 0 && pt.y >= 0 && pt.x < a.canvas.width && pt.y < a.canvas.height {
                        a.v.hit(a.canvas.logical(pt.x), a.canvas.logical(pt.y))
                    } else {
                        Item::None
                    }
                });
                app(|a| {
                    if a.v.down == Item::None {
                        a.v.hot = target;
                    }
                });
            }
        }
        sync_anim_timer(hwnd);
        redraw(hwnd);
    }
}
fn cursor_for_item(item: Item) -> *const u16 {
    match item {
        Item::None => IDC_ARROW,
        Item::CodeBox | Item::AdminName => IDC_IBEAM,
        _ => IDC_HAND,
    }
}
fn live_cursor_hit(hwnd: HWND) -> Item {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 {
            return Item::None;
        }
        app(|a| {
            if pt.x >= 0 && pt.y >= 0 && pt.x < a.canvas.width && pt.y < a.canvas.height {
                a.v.hit(a.canvas.logical(pt.x), a.canvas.logical(pt.y))
            } else {
                Item::None
            }
        })
    }
}
fn point(l: LPARAM) -> (i32, i32) {
    (l as i16 as i32, (l >> 16) as i16 as i32)
}
fn hit(l: LPARAM) -> Item {
    let (x, y) = point(l);
    app(|a| a.v.hit(a.canvas.logical(x), a.canvas.logical(y)))
}
unsafe extern "system" fn handler(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                app(|a| a.canvas.blit(dc, &a.v));
                EndPaint(hwnd, &ps);
                0
            }
            WM_ERASEBKGND => 1,
            WM_WAKE => {
                let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
                let (action, dirty, has_toasts) = app(|a| {
                    let (action, dirty) = a.tick(visible);
                    #[cfg(target_pointer_width = "64")]
                    if let Some(values) = match a.session.as_ref() {
                        Some(s) if a.v.mode == Mode::Running => s.st.recent_rtt(),
                        _ => Some([0; 4]),
                    } {
                        publish_rtt(hwnd, values);
                    }
                    (action, dirty, !a.toasts.is_empty())
                });
                if action != Action::None || dirty || has_toasts {
                    handle(hwnd, action);
                }
                0
            }
            WM_SIZE => {
                if w == 0 {
                    // SIZE_RESTORED from taskbar: restore timers & redraw immediately!
                    handle(hwnd, Action::None);
                }
                0
            }
            WM_ACTIVATE => {
                if (w & 0xffff) == 0 {
                    // WA_INACTIVE: clear stuck hover state when losing focus
                    if app(|a| std::mem::take(&mut a.v.hot)) != Item::None {
                        redraw(hwnd);
                    }
                } else {
                    sync_anim_timer(hwnd);
                }
                0
            }
            WM_TIMER if w == TIMER_ANIM => {
                let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
                let (changed, keep, run_logic) = app(|a| {
                    let c = a.v.anim_step();
                    let k = a.v.anim_needs_tick();
                    let rl = a.last_logic_tick.elapsed() >= Duration::from_millis(120);
                    (c, k, rl)
                });
                if run_logic {
                    let (action, dirty, has_toasts) = app(|a| {
                        let (action, dirty) = a.tick(visible);
                        (action, dirty, !a.toasts.is_empty())
                    });
                    if action != Action::None || dirty || has_toasts {
                        handle(hwnd, action);
                        return 0;
                    }
                }
                if changed {
                    redraw(hwnd);
                }
                if !keep || !visible {
                    KillTimer(hwnd, TIMER_ANIM);
                    ANIM_RUNNING.store(false, Relaxed);
                }
                0
            }
            WM_TIMER => {
                let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
                let (action, dirty, has_toasts, caret_flip) = app(|a| {
                    let (action, dirty) = a.tick(visible);
                    let caret_flip = visible
                        && matches!(a.v.page, Page::Activate | Page::Admin)
                        && a.v.anim.last_caret.elapsed() >= Duration::from_millis(500);
                    if caret_flip {
                        a.v.anim.last_caret = Instant::now();
                        a.v.anim.caret_on = !a.v.anim.caret_on;
                    }
                    (action, dirty, !a.toasts.is_empty(), caret_flip)
                });
                if action != Action::None || dirty || has_toasts {
                    handle(hwnd, action);
                } else if caret_flip {
                    redraw(hwnd);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((w >> 16) as i16) as i32;
                let act = app(|a| {
                    if !matches!(a.v.page, Page::Files | Page::Admin) {
                        return None;
                    }
                    a.v.wheel_accum += delta;
                    if a.v.wheel_accum >= 120 {
                        a.v.wheel_accum %= 120;
                        Some(if a.v.page == Page::Files {
                            Item::Prev
                        } else {
                            Item::AdminPrev
                        })
                    } else if a.v.wheel_accum <= -120 {
                        a.v.wheel_accum %= 120;
                        Some(if a.v.page == Page::Files {
                            Item::Next
                        } else {
                            Item::AdminNext
                        })
                    } else {
                        None
                    }
                });
                if let Some(item) = act {
                    handle(hwnd, app(|a| a.activate(item)));
                }
                0
            }
            WM_LBUTTONDOWN => {
                let target = hit(l);
                if target == Item::None && app(|a| a.canvas.logical(point(l).1)) < 48 {
                    return DefWindowProcW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        HTCAPTION as _,
                        GetMessagePos() as _,
                    );
                }
                // Double-click click-through guard right after switching pages (non-chrome/dock buttons)
                let blocked_clickthrough = !matches!(
                    target,
                    Item::None | Item::Back | Item::Minimize | Item::Close | Item::Dock(_)
                ) && app(|a| a.v.page_changed_at.elapsed() < Duration::from_millis(230));
                if blocked_clickthrough {
                    return 0;
                }
                let mut need_redraw = false;
                app(|a| {
                    // Clicking outside AdminConfirm/AdminCancel dismisses pending confirmation
                    if a.v.page == Page::Admin
                        && a.v.admin_confirm.is_some()
                        && !matches!(target, Item::AdminConfirm | Item::AdminCancel)
                    {
                        a.v.admin_confirm = None;
                        need_redraw = true;
                    }
                    if target != Item::None {
                        a.v.down = target;
                        if matches!(target, Item::CodeBox | Item::AdminName) {
                            a.v.focus = target;
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        } else {
                            a.v.focus = Item::None;
                        }
                        need_redraw = true;
                    } else if a.v.focus != Item::None {
                        a.v.focus = Item::None;
                        need_redraw = true;
                    }
                });
                if target != Item::None {
                    SetCapture(hwnd);
                }
                if need_redraw {
                    redraw(hwnd);
                }
                0
            }
            WM_LBUTTONUP => {
                let at = hit(l);
                let was = app(|a| std::mem::take(&mut a.v.down));
                if was != Item::None {
                    ReleaseCapture();
                }
                if at == was && at != Item::None {
                    handle(hwnd, app(|a| a.activate(at)))
                } else if was != Item::None {
                    redraw(hwnd)
                }
                0
            }
            WM_CAPTURECHANGED => {
                if app(|a| std::mem::take(&mut a.v.down)) != Item::None {
                    redraw(hwnd)
                }
                0
            }
            WM_MOUSEMOVE | 0x02a3 => {
                let raw_at = if msg == WM_MOUSEMOVE {
                    hit(l)
                } else {
                    Item::None
                };
                // While holding a pressed button, don't highlight unrelated buttons under drag
                let at = app(|a| {
                    if a.v.down != Item::None && raw_at != a.v.down {
                        Item::None
                    } else {
                        raw_at
                    }
                });
                if app(|a| std::mem::replace(&mut a.v.hot, at)) != at {
                    if at != Item::None {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        });
                    }
                    redraw(hwnd);
                }
                if msg == WM_MOUSEMOVE {
                    SetCursor(LoadCursorW(null_mut(), cursor_for_item(at)));
                }
                0
            }
            WM_SETCURSOR if l as u16 == HTCLIENT as u16 => {
                let item = live_cursor_hit(hwnd);
                SetCursor(LoadCursorW(null_mut(), cursor_for_item(item)));
                1
            }
            WM_CHAR => {
                let (page, focus) = app(|a| (a.v.page, a.v.focus));
                let ch = w as u32;
                if page == Page::Activate && app(|a| !a.v.activate_busy) {
                    if ch == 22 {
                        handle(hwnd, Action::PasteClipboard);
                    } else if ch == 1 {
                        // Ctrl+A clears code box for quick re-entry
                        app(|a| {
                            a.v.code_input.clear();
                            a.v.activate_err.clear();
                            a.v.focus = Item::CodeBox;
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    } else if ch == 8 {
                        app(|a| {
                            let mut clean: String = a
                                .v
                                .code_input
                                .chars()
                                .filter(|c| c.is_ascii_alphanumeric())
                                .collect();
                            clean.pop();
                            a.v.code_input = profile::format_code(&clean);
                            a.v.activate_err.clear();
                            a.v.focus = Item::CodeBox;
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    } else if let Some(c) = char::from_u32(ch)
                        && c.is_ascii_alphanumeric()
                    {
                        app(|a| {
                            let mut raw = a.v.code_input.clone();
                            raw.push(c);
                            a.v.code_input = profile::format_code(&raw);
                            a.v.activate_err.clear();
                            a.v.focus = Item::CodeBox;
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    }
                } else if page == Page::Admin && app(|a| !a.v.admin_busy) {
                    if ch == 22 {
                        handle(hwnd, Action::PasteClipboard);
                    } else if ch == 1 {
                        app(|a| {
                            a.v.admin_name.clear();
                            a.v.focus = Item::AdminName;
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    } else if ch == 8 && focus == Item::AdminName {
                        app(|a| {
                            a.v.admin_name.pop();
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    } else if let Some(c) = char::from_u32(ch)
                        && !c.is_control()
                    {
                        // Don't let Space type into AdminName when another button is focused!
                        if c == ' ' && focus != Item::AdminName {
                            return 0;
                        }
                        app(|a| {
                            a.v.focus = Item::AdminName;
                            if a.v.admin_name.chars().count() < 24 {
                                a.v.admin_name.push(c);
                            }
                            a.v.anim.caret_on = true;
                            a.v.anim.last_caret = Instant::now();
                        });
                        redraw(hwnd);
                    }
                }
                0
            }
            WM_KEYDOWN if l & (1 << 30) == 0 => {
                let (page, is_admin, focus, has_confirm) = app(|a| {
                    (
                        a.v.page,
                        a.v.is_admin,
                        a.v.focus,
                        a.v.admin_confirm.is_some(),
                    )
                });
                let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                let shift = GetKeyState(VK_SHIFT as i32) < 0;
                match w as u16 {
                    // Ctrl+Shift+A opens owner-only Admin panel immediately!
                    0x41 if is_admin && ctrl && shift && page != Page::Activate => {
                        app(|a| {
                            a.v.admin_return = a.v.page;
                            a.v.page(Page::Admin);
                            a.start_admin_overview();
                        });
                        handle(hwnd, Action::None);
                    }
                    VK_DELETE if page == Page::Activate && app(|a| !a.v.activate_busy) => {
                        app(|a| {
                            a.v.code_input.clear();
                            a.v.activate_err.clear();
                            a.v.focus = Item::CodeBox;
                        });
                        redraw(hwnd);
                    }
                    VK_DELETE
                        if page == Page::Admin
                            && focus == Item::AdminName
                            && app(|a| !a.v.admin_busy) =>
                    {
                        app(|a| a.v.admin_name.clear());
                        redraw(hwnd);
                    }
                    VK_RETURN if page == Page::Activate => {
                        let target = if matches!(focus, Item::None | Item::CodeBox) {
                            Item::ActivateBtn
                        } else {
                            focus
                        };
                        handle(hwnd, app(|a| a.activate(target)))
                    }
                    VK_RETURN if page == Page::Admin => {
                        let target = if has_confirm && matches!(focus, Item::None | Item::AdminConfirm) {
                            Item::AdminConfirm
                        } else if matches!(focus, Item::None | Item::AdminName) {
                            Item::AdminCreate
                        } else {
                            focus
                        };
                        handle(hwnd, app(|a| a.activate(target)))
                    }
                    VK_SPACE
                        if matches!(page, Page::Activate | Page::Admin)
                            && !matches!(focus, Item::None | Item::CodeBox | Item::AdminName) =>
                    {
                        handle(hwnd, app(|a| a.activate(focus)))
                    }
                    VK_PRIOR | VK_NEXT | VK_BACK if page == Page::Files => {
                        let key = match w as u16 {
                            VK_PRIOR => Item::Prev,
                            VK_NEXT => Item::Next,
                            _ => Item::Up,
                        };
                        handle(hwnd, app(|a| a.activate(key)))
                    }
                    VK_TAB => {
                        app(|a| a.v.tab(shift));
                        redraw(hwnd)
                    }
                    VK_RETURN | VK_SPACE if !matches!(page, Page::Activate | Page::Admin) => {
                        if focus != Item::None {
                            handle(hwnd, app(|a| a.activate(focus)))
                        }
                    }
                    VK_ESCAPE if page == Page::Admin && has_confirm => {
                        app(|a| a.v.admin_confirm = None);
                        redraw(hwnd);
                    }
                    VK_ESCAPE if page == Page::Files => {
                        handle(hwnd, app(|a| a.activate(Item::Back)))
                    }
                    VK_ESCAPE if !matches!(page, Page::Home | Page::Activate) => {
                        handle(hwnd, app(|a| a.activate(Item::Dock(0))))
                    }
                    _ => return DefWindowProcW(hwnd, msg, w, l),
                }
                0
            }
            WM_CLOSE => {
                let act = if app(|a| a.v.page == Page::Activate) {
                    Action::Exit
                } else {
                    Action::Hide
                };
                handle(hwnd, act);
                0
            }
            WM_ENDSESSION => {
                if w != 0 {
                    if let Some(s) = app(|a| a.session.take()) {
                        let _ = s.st.stop();
                    }
                    tray_remove();
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                #[cfg(target_pointer_width = "64")]
                publish_rtt(hwnd, [0; 4]);
                MAIN_HWND.store(0, Relaxed);
                ANIM_RUNNING.store(false, Relaxed);
                KillTimer(hwnd, TIMER_LOGIC);
                KillTimer(hwnd, TIMER_ANIM);
                tray_remove();
                PostQuitMessage(0);
                0
            }
            m if m == tray::WM_TRAY => {
                match l as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        handle(hwnd, Action::Show);
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
                        let (
                            activated,
                            mode,
                            prefs,
                            can_pick,
                            allow_disc,
                            upd_busy,
                            active_game,
                            games_list,
                        ) = app(|a| {
                            (
                                a.v.page != Page::Activate,
                                a.v.mode,
                                a.v.prefs,
                                a.v.can_pick_game() && a.v.page != Page::Activate,
                                a.v.can_use_discord(),
                                a.v.update_busy,
                                a.v.path.clone(),
                                a.v.games.clone(),
                            )
                        });
                        if let Some(cmd) = tray::show_menu(
                            hwnd,
                            visible,
                            activated,
                            mode,
                            prefs,
                            can_pick,
                            allow_disc,
                            upd_busy,
                            &active_game,
                            &games_list,
                        ) {
                            let action = match cmd {
                                tray::TrayCmd::ToggleVisible => {
                                    if visible {
                                        Action::Hide
                                    } else {
                                        Action::Show
                                    }
                                }
                                tray::TrayCmd::ToggleConnect => app(App::toggle_power),
                                tray::TrayCmd::ToggleEu => {
                                    app(|a| a.toggle_pref_bit(8));
                                    Action::None
                                }
                                tray::TrayCmd::ToggleCloak => {
                                    app(|a| a.toggle_pref_bit(16));
                                    Action::None
                                }
                                tray::TrayCmd::ToggleRedund => {
                                    app(|a| a.toggle_pref_bit(64));
                                    Action::None
                                }
                                tray::TrayCmd::ToggleDiscord => {
                                    app(|a| a.toggle_pref_bit(128));
                                    Action::None
                                }
                                tray::TrayCmd::ToggleAutoConn => {
                                    app(|a| a.toggle_pref_bit(32));
                                    Action::None
                                }
                                tray::TrayCmd::SelectGame(idx) => {
                                    app(|a| {
                                        if a.v.can_pick_game()
                                            && let Some(p) = a.v.games.get(idx).cloned()
                                        {
                                            a.select(p);
                                        }
                                    });
                                    Action::None
                                }
                                tray::TrayCmd::Exit => app(|a| {
                                    if a.v.update_busy {
                                        Action::None
                                    } else {
                                        a.stop(true)
                                    }
                                }),
                            };
                            handle(hwnd, action);
                        }
                    }
                    _ => (),
                }
                0
            }
            m if m != 0 && m == MSG_TASKBAR.load(Relaxed) => {
                TRAY.with_borrow_mut(|t| {
                    if let Some(t) = t.as_mut() {
                        t.readd();
                    }
                });
                0
            }
            m if m != 0 && m == MSG_SHOW.load(Relaxed) => {
                handle(hwnd, Action::Show);
                0
            }
            m if m != 0 && m == MSG_QUIT.load(Relaxed) => {
                handle(hwnd, app(|a| a.stop(true)));
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}
pub fn diagnostic_frame() -> io::Result<impl Drop> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
    }
    let mut v = View::new(GAME.into());
    let mut c = Canvas::new(unsafe { GetDpiForSystem() }, &v)?;
    c.draw(&v);
    v.page(Page::Settings);
    c.draw(&v);
    Ok(c)
}
pub fn show(path: PathBuf, play: bool, skip_existing: bool) -> io::Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let class = wide(CLASS_NAME);
        let wm_show = RegisterWindowMessageW(wide("RobRoute.ShowWindow").as_ptr());
        let wm_taskbar = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let wm_quit = RegisterWindowMessageW(wide("RobRoute.Quit").as_ptr());
        MSG_SHOW.store(wm_show, Relaxed);
        MSG_TASKBAR.store(wm_taskbar, Relaxed);
        MSG_QUIT.store(wm_quit, Relaxed);
        if !play && !skip_existing {
            let existing = FindWindowW(class.as_ptr(), null());
            if !existing.is_null() {
                if wm_show != 0 {
                    PostMessageW(existing, wm_show, 0, 0);
                }
                return Ok(());
            }
        }
        let loaded_profile = profile::load();
        let mut v = View::new(path);
        v.is_admin = profile::has_admin_token();
        v.allow_discord = loaded_profile.as_ref().is_some_and(|p| p.allow_discord);
        v.prefs = load_prefs();
        if !v.can_use_discord() {
            v.prefs &= !128;
        }
        v.anim = Anim::new(v.prefs);
        v.selected_server = servers::load_selected();
        if let Some(srv) = v
            .servers
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(&v.selected_server))
            .cloned()
        {
            v.active_server = srv;
        }
        if let Some(prof) = &loaded_profile {
            v.profile_code = prof.code.clone();
            v.profile_label = prof.label.clone();
            v.days_left = profile::days_left(prof.expires_at);
            v.idle();
        } else {
            v.page(Page::Activate);
        }
        let canvas = Canvas::new(GetDpiForSystem(), &v)?;
        let (width, height) = (canvas.width, canvas.height);
        let inst = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(handler),
            lpszClassName: class.as_ptr(),
            hInstance: inst,
            hIcon: LoadIconW(inst, 1usize as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(io::Error::last_os_error());
        }
        let initial_tip = tray::tooltip_for(&v);
        let initial_state = tray::state_for(&v);
        let is_activated = v.page != Page::Activate;
        let now = Instant::now();
        let app_state = App {
            v,
            profile: loaded_profile,
            pending: None,
            connect_cancel: None,
            bench_rx: None,
            vpn_probe_rx: None,
            vpn_wait_at: None,
            reconnecting: false,
            reconnect_attempt: 0,
            reconnect_at: None,
            ping_servers_rx: None,
            ping_servers_left: 0,
            activate_rx: None,
            sync_rx: None,
            last_sync: now,
            update_check_rx: None,
            last_update_check: now,
            update_apply_rx: None,
            admin_rx: None,
            session: None,
            auto_seen_game: false,
            expiry_notified: false,
            tray_hint_shown: false,
            last_logic_tick: now,
            toasts: Vec::new(),
            canvas,
        };
        APP.set(Some(app_state));
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            wide("RobRoute").as_ptr(),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        MAIN_HWND.store(hwnd as usize, Relaxed);
        for m in [wm_show, wm_taskbar, wm_quit] {
            if m != 0 {
                ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, null_mut());
            }
        }
        TRAY.set(Some(tray::Tray::new(hwnd, &initial_tip, initial_state)));
        for (attr, value) in [(33, 2u32), (20, 1), (34, 0x323232)] {
            DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
        }
        if is_activated {
            app(App::start_sync);
        }
        app(App::start_update_check);
        if play && is_activated {
            app(App::start);
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        handle(hwnd, Action::None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        TRAY.set(None);
        APP.set(None);
        Ok(())
    }
}
#[test]
fn routing_locked_while_busy() {
    let mut v = View::new(PathBuf::from(GAME));
    v.is_admin = true;
    v.allow_discord = true;
    assert!(v.rob());
    v.tab(false);
    assert_eq!(v.focus, Item::Power);
    for mode in [
        Mode::Checking,
        Mode::WaitingVpn,
        Mode::Reconnecting,
        Mode::Running,
        Mode::Stopping,
    ] {
        v.mode = mode;
        // Live game hot-swap is enabled during Running, locked during transitions
        assert_eq!(v.targets().contains(&Item::Game), mode == Mode::Running);
        assert_eq!(
            v.hit(110, 300),
            if mode == Mode::Running { Item::Game } else { Item::None }
        );
        assert_eq!(v.hit(300, 300), Item::None);
        assert_eq!(
            v.targets().contains(&Item::Power),
            matches!(
                mode,
                Mode::Checking | Mode::Running | Mode::WaitingVpn | Mode::Reconnecting
            )
        );
        // Bento toggles and bottom dock stay accessible while running; Row 3 splits for owner
        assert_eq!(v.hit(110, 400), Item::Cloak);
        assert_eq!(v.hit(300, 400), Item::Redund);
        assert_eq!(v.hit(110, 485), Item::Eu);
        assert_eq!(v.hit(210, 485), Item::None);
        assert_eq!(v.hit(300, 485), Item::Discord);
        assert_eq!(v.hit(280, 560), Item::Dock(3));
        assert_eq!(v.hit(360, 560), Item::Dock(4));
    }
    // Non-admin friend NEVER sees Discord tile and gets full-width Eu row
    v.is_admin = false;
    v.allow_discord = false;
    v.idle();
    assert!(!v.targets().contains(&Item::Discord));
    assert_eq!(v.hit(210, 485), Item::Eu);
    assert_eq!(v.hit(300, 485), Item::Eu);

    v.is_admin = true;
    v.allow_discord = true;
    v.idle();
    assert!(v.targets().contains(&Item::Game));
    assert_eq!(v.hit(340, 120), Item::Power);
    assert_eq!(v.hit(110, 300), Item::Game);
    assert_eq!(v.hit(300, 300), Item::HomeServer);
    v.page(Page::Activate);
    assert_eq!(v.hit(120, 286), Item::CodeBox);
    assert_eq!(v.hit(330, 286), Item::PasteCode);
    assert_eq!(v.hit(210, 356), Item::ActivateBtn);
    v.page(Page::Settings);
    assert_eq!(v.hit(100, 95), Item::Ping);
    assert_eq!(v.hit(310, 148), Item::Mini);
    assert_eq!(v.hit(100, 200), Item::AutoConn);
    assert_eq!(v.hit(100, 255), Item::Auto);
    assert_eq!(v.hit(100, 485), Item::CopyDiag);
    v.page(Page::Admin);
    assert_eq!(v.hit(312, 18), Item::Refresh);
    assert_eq!(v.hit(80, 114), Item::AdminFilter(0));
    assert_eq!(v.hit(210, 114), Item::AdminFilter(1));
    assert_eq!(v.hit(340, 114), Item::AdminFilter(2));
    assert_eq!(v.hit(100, 172), Item::AdminName);
    assert_eq!(v.hit(330, 172), Item::AdminCreate);
    assert_eq!(v.hit(210, 216), Item::AdminDays(30));
    v.page(Page::Servers);
    assert_eq!(v.hit(312, 18), Item::Refresh);
    assert_eq!(v.hit(100, 100), Item::ServerAuto);
    assert_eq!(v.hit(100, 166), Item::ServerPick(0));
    assert_eq!(v.hit(200, v.servers_bench_y() + 40), Item::Bench);
    assert_eq!(v.hit(100, v.servers_bench_y() + 120), Item::EditServers);
    v.page(Page::Games);
    assert_eq!(v.hit(100, 94), Item::GamePick(0));
    assert_eq!(v.hit(100, v.games_browse_y() + 30), Item::Browse);
}
#[test]
#[cfg(target_pointer_width = "64")]
fn rtt_window_properties_survive_full_width_and_clear() {
    use windows_sys::core::w;
    // Test only our own hidden, short-lived window, without a VPN session.
    unsafe {
        let hwnd = CreateWindowExW(0, w!("STATIC"), w!(""), 0, 0, 0, 1, 1,
            std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
        assert!(!hwnd.is_null());
        let sample = (123456789u64 << 16) | 41;
        publish_rtt(hwnd, [sample, 0, 0, sample + 1]);
        let first = GetPropW(hwnd, w!("RobRoute.RTT1.0")) as u64;
        let last = GetPropW(hwnd, w!("RobRoute.RTT1.3")) as u64;
        publish_rtt(hwnd, [0; 4]);
        let cleared = GetPropW(hwnd, w!("RobRoute.RTT1.0")).is_null();
        DestroyWindow(hwnd);
        assert_eq!((first, last, cleared), (sample, sample + 1, true));
    }
}
#[test]
fn activity_and_server_ping_are_distinct() {
    let mut v = View::new(PathBuf::from(GAME));
    v.prefs &= !1;
    v.mode = Mode::Running;
    v.ping = 65;
    v.update_status();
    assert_eq!(v.status, "Ожидание игры");
    v.sent = 2;
    v.update_status();
    assert_eq!(v.status, "Ожидание трафика");
    v.received = 1;
    v.update_status();
    assert_eq!(v.status, "Подключено");
    v.prefs |= 1;
    v.jitter = 2;
    v.update_status();
    assert!(v.status.contains("65 мс"));
    assert!(v.status.contains("±2"));
    v.ping = u64::MAX;
    v.update_status();
    assert_eq!(v.status, "Сервер не отвечает");
    assert_eq!(tray::state_for(&v), tray::TrayState::Warn);
}
#[test]
fn close_hides_to_tray_and_tray_states_match() {
    let v = View::new(PathBuf::from(GAME));
    let canvas = Canvas::new(96, &v).unwrap();
    let now = Instant::now();
    let mut app = App {
        v,
        profile: None,
        pending: None,
        connect_cancel: None,
        bench_rx: None,
        vpn_probe_rx: None,
        vpn_wait_at: None,
        reconnecting: false,
        reconnect_attempt: 0,
        reconnect_at: None,
        ping_servers_rx: None,
        ping_servers_left: 0,
        activate_rx: None,
        sync_rx: None,
        last_sync: now,
        update_check_rx: None,
        last_update_check: now,
        update_apply_rx: None,
        admin_rx: None,
        session: None,
        auto_seen_game: false,
        expiry_notified: false,
        tray_hint_shown: false,
        last_logic_tick: now,
        toasts: Vec::new(),
        canvas,
    };
    assert_eq!(tray::state_for(&app.v), tray::TrayState::Idle);
    assert_eq!(app.activate(Item::Close), Action::Hide);
    assert_eq!(app.stop(false), Action::None);
    assert_eq!(app.stop(true), Action::Exit);
    assert_eq!(tray::tooltip_for(&app.v), "RobRoute: отключено");
    app.v.mode = Mode::Running;
    app.v.sent = 10;
    app.v.received = 10;
    app.v.ping = 58;
    app.v.jitter = 1;
    app.v.update_status();
    assert_eq!(tray::state_for(&app.v), tray::TrayState::Active);
    assert_eq!(
        tray::tooltip_for(&app.v),
        "RobRoute: Подключено (58 мс, ±1 мс)"
    );
    app.v.prefs &= !1;
    assert_eq!(tray::tooltip_for(&app.v), "RobRoute: Подключено");
    app.v.mode = Mode::WaitingVpn;
    assert_eq!(tray::state_for(&app.v), tray::TrayState::Warn);
    app.toggle_power();
    assert_eq!(app.v.mode, Mode::Idle);
    assert_eq!(tray::state_for(&app.v), tray::TrayState::Idle);
    app.v.page(Page::Activate);
    assert_eq!(app.activate(Item::Close), Action::Exit);
}
