#![cfg_attr(not(test), windows_subsystem = "windows")]
mod check;
mod cloak;
mod driver;
mod fragments;
mod games;
mod identity;
mod owners;
mod packet;
mod profile;
mod proxies;
mod route;
mod servers;
#[cfg(test)]
mod tests;
mod ui;
mod updater;
mod vpn;
use std::{
    env, io,
    net::Ipv4Addr,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;
const GAME: &str = r"C:\Program Files (x86)\Steam\steamapps\common\Rob Run\ROB RUN.exe";
const CHECK: &str = "https://1.1.1.1/cdn-cgi/trace";

fn diagnostic(s: &Arc<vpn::Vpn>) -> io::Result<()> {
    let q = check::question();
    let dns = check::inner_dns(&q);
    let (a, b) = std::sync::mpsc::channel();
    let ms = vpn::verify(s, move |p| {
        if p.len() >= 28 && p[9] == 17 {
            let _ = a.send(check::valid_reply(&p[28..], &q));
        }
    })?;
    println!("WireGuard  ·  первый ответ за {ms} мс");
    for _ in 0..3 {
        s.send(&dns, &mut [0; 512])?;
        if let Ok(true) = b.recv_timeout(Duration::from_secs(2)) {
            println!("UDP  ·  подтверждён выход через {}", check::exit_ip());
            return Ok(());
        }
    }
    Err(io::Error::other("Проверка внешнего UDP не прошла"))
}
fn control() -> io::Result<Ipv4Addr> {
    let curl = Path::new(r"C:\Windows\System32\curl.exe");
    let r = Command::new(curl)
        .args([
            "--disable",
            "-4",
            "--noproxy",
            "*",
            "--max-time",
            "8",
            "-fsS",
            CHECK,
        ])
        .creation_flags(0x08000000)
        .output()?;
    String::from_utf8_lossy(&r.stdout)
        .lines()
        .find_map(|s| s.strip_prefix("ip=")?.parse().ok())
        .ok_or_else(|| io::Error::other("Нет ответа у контрольного процесса"))
}
fn validated(path: PathBuf) -> io::Result<PathBuf> {
    if !path.is_file()
        || path
            .extension()
            .is_none_or(|x| !x.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::other(
            "Не найден .exe игры. Можно перетащить другой .exe на RobRoute.",
        ));
    }
    let abs = path.canonicalize()?;
    let text = abs.to_string_lossy();
    let t = text.strip_prefix(r"\\?\").unwrap_or(&text);
    if t.as_bytes().get(1) != Some(&b':') {
        return Err(io::Error::other("Выбери локальную игру"));
    }
    Ok(PathBuf::from(t))
}
fn selftest_failure(code: i32, e: io::Error) -> ! {
    eprintln!("Проверка {code}. {e}");
    std::process::exit(code)
}
fn run() -> io::Result<()> {
    let arg = env::args_os().nth(1).unwrap_or_default();
    if arg == "--init" {
        println!("{}", identity::init()?);
        return Ok(());
    }
    if arg == "--rotate" {
        println!("{}", identity::rotate()?);
        return Ok(());
    }
    if arg == "--gen-release-key" {
        println!("{}", updater::gen_release_key()?);
        return Ok(());
    }
    if arg == "--sign-release" {
        let exe = env::args_os()
            .nth(2)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("Укажи путь к RobRoute.exe"))?;
        let ver = env::args().nth(3).unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let notes = env::args().nth(4).unwrap_or_default();
        println!("{}", updater::sign_release(&exe, &ver, &notes)?);
        return Ok(());
    }
    if let Some(p) = profile::load() {
        let _ = profile::sync_profile(&p);
    }
    println!(
        "  ROBROUTE v{}   /   NL   /   {}\n",
        env!("CARGO_PKG_VERSION"),
        servers::default_ip()
    );
    // Include the real UI buffer and drawing resources in the diagnostic working set.
    let _frame = ui::diagnostic_frame()?;
    if arg == "--check" {
        println!(
            "Обнаружен другой VPN: {}",
            check::foreign_vpn(check::public_ip()?)
        );
        driver::Driver::validate_filter()?;
        println!("Фильтр и дистрибутив WinDivert проверены.");
        let srv = servers::load_all()
            .into_iter()
            .next()
            .unwrap_or_else(servers::default_server);
        diagnostic(&vpn::Vpn::connect(&srv, false, false)?)?;
        if srv.cloak_psk.is_some() {
            let cloaked = vpn::Vpn::connect(&srv, true, true)?;
            let ms_cloak = vpn::verify(&cloaked, |_| {})?;
            println!(
                "Маскировка v4 (MAC + анти-потери) UDP {}  ·  ответ за {ms_cloak} мс",
                srv.cloak_port
            );
            drop(cloaked);
        } else {
            println!("Маскировка v4: пропуск (нет активированного cloak_psk)");
        }
        let vps_rtt = vpn::ping_server(&srv);
        let direct_eu = check::direct_ping(check::EU_BENCH);
        let vps_eu = vpn::ping_via_temp(&srv, srv.cloak_psk.is_some(), check::EU_BENCH)
            .ok()
            .map(|v| v.0);
        let fmt = |v: Option<u64>| v.map(|n| format!("{n} мс")).unwrap_or_else(|| "—".into());
        println!("Сервер VPS (1x RTT)      ·  {}", fmt(vps_rtt));
        println!(
            "Европа (178.107.12.194)  ·  напрямую {}  ·  через VPS {}",
            fmt(direct_eu),
            fmt(vps_eu)
        );
        return Ok(());
    }
    let path = validated(env::current_exe()?)?;
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err(io::Error::other(
            "Для WinDivert запусти RobRoute от имени администратора.",
        ));
    }
    let st = Arc::new(route::Route::default());
    let state = st.clone();
    let s = vpn::Vpn::new().unwrap_or_else(|e| selftest_failure(181, e));
    let ms =
        vpn::verify(&s, move |p| state.incoming(p)).unwrap_or_else(|e| selftest_failure(182, e));
    println!("Туннель  ·  первый ответ за {ms} мс");
    let ctrl = control()
        .or_else(|_| control())
        .unwrap_or_else(|e| selftest_failure(183, e));
    st.start(s, Some(path), true).unwrap_or_else(|e| {
        eprintln!("WinDivert не запущен. Код {:?}", e.raw_os_error());
        selftest_failure(184, e)
    });
    {
        let udp = check::udp();
        let tcp = check::public_ip();
        let tcperr = tcp
            .as_ref()
            .err()
            .and_then(|e| e.raw_os_error())
            .unwrap_or_default();
        let other = control();
        let u = udp.is_ok();
        let exit_ip = check::exit_ip();
        let t = tcp.is_ok_and(|ip| ip == exit_ip);
        let c = other.is_ok_and(|v| v == ctrl && v != exit_ip);
        let sent = st.sent.load(Relaxed);
        let recv = st.received.load(Relaxed);
        println!(
            "UDP {u}   HTTPS {t}   Другой процесс без изменений {c}\nОтправлено {sent}   Получено {recv}"
        );
        let mut code = 0;
        if !u {
            code |= 1
        }
        if !t {
            code |= 2
        }
        if !c {
            code |= 4
        }
        if sent == 0 {
            code |= 8
        }
        if recv == 0 {
            code |= 16
        }
        if !t {
            if st.syn_out.load(Relaxed) == 0 {
                code |= 32
            }
            if st.tcp_in.load(Relaxed) == 0 {
                code |= 64
            }
            if tcperr != 0 {
                code |= 128
            }
        }
        println!(
            "TCP SYN {}  TX {}  RX {}   WinHTTP {}",
            st.syn_out.load(Relaxed),
            st.tcp_out.load(Relaxed),
            st.tcp_in.load(Relaxed),
            tcperr
        );
        thread::sleep(Duration::from_secs(2));
        if let Err(e) = st.stop() {
            eprintln!("Не удалось остановить фильтр. {e}");
            std::process::exit(92)
        }
        for _ in 0..60 {
            if st.finished() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if !st.finished() {
            std::process::exit(93)
        }
        if code == 0 {
            let restored = check::public_ip().or_else(|_| {
                thread::sleep(Duration::from_millis(300));
                check::public_ip()
            });
            match restored {
                Ok(ip) if ip == ctrl => println!("Исходный маршрут восстановлен"),
                Ok(_) => code = 91,
                Err(_) => code = 94,
            }
        }
        std::process::exit(code)
    }
}
fn main() -> ExitCode {
    let arg = env::args_os().nth(1).unwrap_or_default();
    let updated = arg == "--updated";
    if updated {
        if let Some(pid) = env::args().nth(2).and_then(|s| s.parse::<u32>().ok()) {
            updater::wait_for_old_pid(pid);
        }
    }
    updater::cleanup_old();
    let cmd = arg == "--init"
        || arg == "--rotate"
        || arg == "--gen-release-key"
        || arg == "--sign-release"
        || arg == "--selftest"
        || arg == "--check";
    let result = if cmd {
        run()
    } else {
        let play = arg == "--play";
        let path = if play {
            env::args_os()
                .nth(2)
                .map(PathBuf::from)
                .unwrap_or_else(games::load_last)
        } else if arg.is_empty() || updated {
            games::load_last()
        } else {
            let p = PathBuf::from(arg);
            if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                p
            } else {
                games::load_last()
            }
        };
        ui::show(path, play, updated)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(match e.raw_os_error() {
                Some(x) if (1..=100).contains(&x) => 100 + x as u8,
                _ => 90,
            })
        }
    }
}
