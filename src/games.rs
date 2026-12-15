//! Popular game profiles, multi-drive Steam/Epic/Roblox auto-discovery,
//! and persistent recent games list (%LOCALAPPDATA%\RobRoute\games.txt).
use crate::GAME;
use std::{
    env, fs,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::System::Registry::*;

const MAX_GAMES: usize = 5;

struct KnownGame {
    name: &'static str,
    exe_name: &'static str,
    steam_rel: &'static str,
    hint: &'static str,
}

const KNOWN_STEAM: &[KnownGame] = &[
    KnownGame {
        name: "ROB RUN",
        exe_name: "rob run.exe",
        steam_rel: r"Rob Run\ROB RUN.exe",
        hint: "EAC · Профиль EU",
    },
    KnownGame {
        name: "Counter-Strike 2",
        exe_name: "cs2.exe",
        steam_rel: r"Counter-Strike Global Offensive\game\bin\win64\cs2.exe",
        hint: "VAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "Dota 2",
        exe_name: "dota2.exe",
        steam_rel: r"dota 2 beta\game\bin\win64\dota2.exe",
        hint: "VAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "Apex Legends",
        exe_name: "r5apex_dx12.exe",
        steam_rel: r"Apex Legends\r5apex_dx12.exe",
        hint: "EAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "Apex Legends",
        exe_name: "r5apex.exe",
        steam_rel: r"Apex Legends\r5apex.exe",
        hint: "EAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "PUBG",
        exe_name: "tslgame.exe",
        steam_rel: r"PUBG\TslGame\Binaries\Win64\TslGame.exe",
        hint: "BattlEye · Игровой маршрут EU",
    },
    KnownGame {
        name: "Rust",
        exe_name: "rustclient.exe",
        steam_rel: r"Rust\RustClient.exe",
        hint: "EAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "Dead by Daylight",
        exe_name: "deadbydaylight-win64-shipping.exe",
        steam_rel: r"Dead by Daylight\DeadByDaylight\Binaries\Win64\DeadByDaylight-Win64-Shipping.exe",
        hint: "EAC · Игровой маршрут EU",
    },
    KnownGame {
        name: "DayZ",
        exe_name: "dayz_x64.exe",
        steam_rel: r"DayZ\DayZ_x64.exe",
        hint: "BattlEye · Игровой маршрут EU",
    },
    KnownGame {
        name: "Rainbow Six Siege",
        exe_name: "rainbowsix.exe",
        steam_rel: r"Tom Clancy's Rainbow Six Siege\RainbowSix.exe",
        hint: "BattlEye · Игровой маршрут EU",
    },
    KnownGame {
        name: "War Thunder",
        exe_name: "aces.exe",
        steam_rel: r"War Thunder\win64\aces.exe",
        hint: "BattlEye · Игровой маршрут EU",
    },
    KnownGame {
        name: "Overwatch 2",
        exe_name: "overwatch.exe",
        steam_rel: r"Overwatch\Overwatch.exe",
        hint: "Игровой маршрут EU",
    },
];

fn store_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
            .join("RobRoute")
            .join("games.txt"),
    )
}

fn eq_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

pub fn is_rob_run(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("ROB RUN.exe"))
}

pub fn display_name(path: &Path) -> String {
    if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
        for g in KNOWN_STEAM {
            if fname.eq_ignore_ascii_case(g.exe_name) {
                return g.name.into();
            }
        }
        if fname.eq_ignore_ascii_case("EscapeFromTarkov.exe") {
            return "Escape from Tarkov".into();
        }
        if fname.eq_ignore_ascii_case("FortniteClient-Win64-Shipping.exe") {
            return "Fortnite".into();
        }
        if fname.eq_ignore_ascii_case("RobloxPlayerBeta.exe") {
            return "Roblox".into();
        }
    }
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn profile_hint(path: &Path) -> &'static str {
    if let Some(fname) = path.file_name().and_then(|s| s.to_str()) {
        for g in KNOWN_STEAM {
            if fname.eq_ignore_ascii_case(g.exe_name) {
                return g.hint;
            }
        }
        if fname.eq_ignore_ascii_case("EscapeFromTarkov.exe") {
            return "BattlEye · Игровой маршрут EU";
        }
        if fname.eq_ignore_ascii_case("FortniteClient-Win64-Shipping.exe") {
            return "EAC · Игровой маршрут EU";
        }
        if fname.eq_ignore_ascii_case("RobloxPlayerBeta.exe") {
            return "Игровой маршрут EU";
        }
    }
    "Пользовательская игра · Маршрут EU"
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn steam_libraries() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut buf = [0u16; 260];
    let mut cb = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Valve\Steam").as_ptr(),
            wide("SteamPath").as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut cb,
        )
    };
    if err == 0 && cb >= 2 {
        let len = (cb as usize / 2).saturating_sub(1);
        let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]).replace('/', "\\"));
        if p.is_dir() {
            roots.push(p);
        }
    }
    let def = PathBuf::from(r"C:\Program Files (x86)\Steam");
    if def.is_dir() && !roots.iter().any(|x| eq_path(x, &def)) {
        roots.push(def);
    }
    let mut all = roots.clone();
    for root in &roots {
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = fs::read_to_string(vdf) {
            for line in text.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("\"path\"") {
                    let rest = rest.trim();
                    if let Some(inner) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                        let lib = PathBuf::from(inner.replace("\\\\", "\\"));
                        if lib.is_dir() && !all.iter().any(|x| eq_path(x, &lib)) {
                            all.push(lib);
                        }
                    }
                }
            }
        }
    }
    all
}

fn discover_installed() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    fn add(found: &mut Vec<PathBuf>, p: PathBuf) {
        if p.is_file()
            && !found.iter().any(|x| eq_path(x, &p))
            && !found.iter().any(|x| display_name(x) == display_name(&p))
        {
            found.push(p);
        }
    }
    for lib in steam_libraries() {
        let common = lib.join("steamapps").join("common");
        for g in KNOWN_STEAM {
            let candidate = common.join(g.steam_rel);
            if candidate.is_file() && !found.iter().any(|x| display_name(x) == g.name) {
                add(&mut found, candidate);
            }
        }
    }
    // Common non-Steam installs (Tarkov, Fortnite, Overwatch, Roblox)
    for direct in [
        r"C:\Battlestate Games\EFT\EscapeFromTarkov.exe",
        r"D:\Games\EFT\EscapeFromTarkov.exe",
        r"C:\Program Files\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe",
        r"D:\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe",
        r"C:\Program Files (x86)\Overwatch\_retail_\Overwatch.exe",
    ] {
        add(&mut found, PathBuf::from(direct));
    }
    if let Some(la) = env::var_os("LOCALAPPDATA") {
        let versions = PathBuf::from(la).join("Roblox").join("Versions");
        if let Ok(rd) = fs::read_dir(versions) {
            for ent in rd.flatten() {
                let p = ent.path().join("RobloxPlayerBeta.exe");
                if p.is_file() {
                    add(&mut found, p);
                    break;
                }
            }
        }
    }
    found
}

fn merge_list(selected: Option<&Path>, raw_lines: &str, discovered: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::with_capacity(MAX_GAMES);
    let mut push_unique = |p: PathBuf| {
        if out.len() >= MAX_GAMES {
            return;
        }
        if p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && !out.iter().any(|x| eq_path(x, &p))
        {
            out.push(p);
        }
    };
    if let Some(p) = selected {
        push_unique(p.to_path_buf());
    }
    for line in raw_lines.lines() {
        let s = line.trim();
        if !s.is_empty() && !s.starts_with('#') {
            push_unique(PathBuf::from(s));
        }
    }
    for p in discovered {
        push_unique(p.clone());
    }
    if out.is_empty() {
        out.push(PathBuf::from(GAME));
    }
    out
}

pub fn load_list() -> Vec<PathBuf> {
    let raw = store_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let found = discover_installed();
    merge_list(None, &raw, &found)
}

pub fn load_last() -> PathBuf {
    let list = load_list();
    for p in &list {
        if p.is_file() {
            return p.clone();
        }
    }
    list.into_iter().next().unwrap_or_else(|| PathBuf::from(GAME))
}

pub fn remember(path: &Path) -> Vec<PathBuf> {
    let raw = store_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let found = discover_installed();
    let list = merge_list(Some(path), &raw, &found);
    if let Some(p) = store_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let body: String = list
            .iter()
            .map(|g| format!("{}\n", g.display()))
            .collect();
        let _ = fs::write(p, body);
    }
    list
}

#[test]
fn remembers_and_identifies_popular_games() {
    let first = merge_list(None, "", &[]);
    assert_eq!(first, vec![PathBuf::from(GAME)]);
    let raw = format!(
        "C:\\Games\\CS2\\cs2.exe\n{}\nC:\\Games\\Apex\\r5apex.exe\n",
        GAME.to_lowercase()
    );
    let list = merge_list(Some(Path::new(r"C:\Games\Apex\r5apex.exe")), &raw, &[]);
    assert_eq!(list.len(), 3);
    assert_eq!(display_name(&list[0]), "Apex Legends");
    assert_eq!(display_name(&list[1]), "Counter-Strike 2");
    assert_eq!(display_name(&list[2]), "ROB RUN");
    assert!(is_rob_run(Path::new(r"D:\SteamLibrary\steamapps\common\Rob Run\ROB RUN.exe")));
    assert!(!is_rob_run(&list[1]));
}
