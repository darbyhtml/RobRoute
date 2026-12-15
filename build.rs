//! Build a multi-resolution, alpha-blended application icon, no extra build dependencies.
use std::{env, fs, path::PathBuf, process::Command};

fn inside(x: f32, y: f32, path: &[(u8, u8)]) -> bool {
    let (mut a, mut b) = *path.last().unwrap();
    let mut hit = false;
    for &(c, d) in path {
        let (x0, y0, x1, y1) = (a as f32, b as f32, c as f32, d as f32);
        if (y0 > y) != (y1 > y) && x < (x1 - x0) * (y - y0) / (y1 - y0) + x0 {
            hit = !hit
        }
        (a, b) = (c, d);
    }
    hit
}
fn pixel(x: f32, y: f32) -> Option<[f32; 3]> {
    let dx = ((x - 50.).abs() - 25.).max(0.);
    let dy = ((y - 50.).abs() - 25.).max(0.);
    let r = (dx * dx + dy * dy).sqrt();
    if r > 24. {
        return None;
    }
    // Forward-leaning R, with a split tail and a diagonal cut into the counter.
    let top = &[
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
    let stem = &[(25, 43), (40, 43), (27, 80), (11, 80)];
    let t = (x * 0.42 + y * 0.58) / 100.;
    if inside(x, y, top) || inside(x, y, stem) {
        return Some([179. - 181. * t, 255. - 22. * t, 158. + 111. * t]);
    }
    let rim = if r > 22.5 || x < 2.5 || x > 97.5 || y < 2.5 || y > 97.5 {
        30.
    } else {
        0.
    };
    Some([
        9. + 15. * (1. - t) + rim,
        17. + 31. * (1. - t) + rim,
        32. + 29. * (1. - t) + rim,
    ])
}
fn icon() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut header = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for n in sizes {
        let offset = 6 + sizes.len() * 16 + images.len();
        let mask = n.div_ceil(32) * 4 * n;
        let size = 40 + 4 * n * n + mask;
        header.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        header.extend(size.to_le_bytes());
        header.extend((offset as u32).to_le_bytes());
        for v in [40, n, 2 * n, 0x00200001, 0, 4 * n * n, 0, 0, 0, 0] {
            images.extend(v.to_le_bytes());
        }
        for y in (0..n).rev() {
            for x in 0..n {
                let mut bgr = [0.; 3];
                let mut a = 0.0_f32;
                for i in 0..4 {
                    for j in 0..4 {
                        let sample = |k: u32| (k as f32 + 0.5) * 25. / n as f32;
                        if let Some(rgb) = pixel(sample(4 * x + i), sample(4 * y + j)) {
                            a += 1.;
                            for k in 0..3 {
                                bgr[k] += rgb[2 - k];
                            }
                        }
                    }
                }
                images.extend(bgr.map(|v| (v / a.max(1.0_f32)).round() as u8));
                images.push((a * 255. / 16. + 0.5) as u8);
            }
        }
        images.resize(images.len() + mask as usize, 0);
    }
    header.extend(images);
    header
}
fn load_cfg(name: &str) -> String {
    let local = PathBuf::from("config.local").join(name);
    let example = PathBuf::from("config.example").join(name);
    println!("cargo:rerun-if-changed={}", local.display());
    println!("cargo:rerun-if-changed={}", example.display());
    let chosen = if local.is_file() { local } else { example };
    fs::read_to_string(&chosen)
        .unwrap_or_else(|e| panic!("Missing config {}: {e}", chosen.display()))
        .trim()
        .to_owned()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=RR_SERVER_IP={}", load_cfg("server.ip"));
    println!("cargo:rustc-env=RR_SERVER_PUB={}", load_cfg("server.pub"));
    println!("cargo:rustc-env=RR_API_PIN={}", load_cfg("api.pin"));
    println!("cargo:rustc-env=RR_RELEASE_PUB={}", load_cfg("release.pub"));
    println!("cargo:rustc-env=RR_OWNER_PUB={}", load_cfg("owner.pub"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("RobRoute.ico"), icon()).unwrap();
    let ver = env!("CARGO_PKG_VERSION");
    let parts = ver.replace('.', ",");
    fs::write(
        out.join("app.rc"),
        format!(
            r#"
1 ICON "RobRoute.ico"
1 VERSIONINFO
FILEVERSION {parts},0
PRODUCTVERSION {parts},0
FILEOS 0x40004
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "RobRoute"
   VALUE "FileVersion", "{ver}"
   VALUE "ProductName", "RobRoute"
   VALUE "ProductVersion", "{ver}"
   VALUE "OriginalFilename", "RobRoute.exe"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
        ),
    )
    .unwrap();
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap_or_default())
        .join("Windows Kits/10/bin");
    let rc = fs::read_dir(sdk)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path().join("x64/rc.exe"))
        .filter(|p| p.is_file())
        .max()
        .unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(rc)
        .args(["/nologo", "/fo", "app.res", "app.rc"])
        .current_dir(&out)
        .status()
        .expect("Windows SDK rc.exe required");
    assert!(status.success());
    println!("cargo:rustc-link-arg={}", out.join("app.res").display());
}
