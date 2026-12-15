//! Single native DIB for the whole window with static background cache, cached HFONT pool,
//! fast SDF interior fills, anti-aliased rounded icons & flags, Win10 icon-font fallback,
//! proper Z-ordered toasts, and demand-driven 60 FPS micro-animations.
//! All positions are logical pixels at 96 dpi.
use super::*;
use std::{
    collections::HashMap,
    f32::consts::{PI, TAU},
};

const TEXT: u32 = 0xf2f6ff;
const MUTE: u32 = 0x9caabd;
const MINT: u32 = 0x56f5cc;
const CYAN: u32 = 0x5ec6e8;
const DARK: u32 = 0x08262a;
const GOLD: u32 = 0xffbe6a;
const CORAL: u32 = 0xe85d6c;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = (t.clamp(0., 1.) * 256. + 0.5) as u32;
    let c = |mask| ((a & mask) * (256 - t) + (b & mask) * t) >> 8 & mask;
    c(0xff00ff) | c(0xff00)
}
/// Symmetric smoothstep for reversible transitions (ON<->OFF both feel silky smooth!).
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
/// Fast deceleration for one-shot expanding effects (connect shockwave).
fn ease_out(t: f32) -> f32 {
    let u = 1. - t.clamp(0., 1.);
    1. - u * u * u
}
fn colorref(rgb: u32) -> u32 {
    (rgb & 255) << 16 | rgb & 0xff00 | rgb >> 16
}
fn detect_icon_font() -> &'static str {
    // Segoe Fluent Icons ships on Windows 11; fall back to Segoe MDL2 Assets on Windows 10.
    let windir = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    if PathBuf::from(windir)
        .join("Fonts")
        .join("SegoeIcons.ttf")
        .is_file()
    {
        "Segoe Fluent Icons"
    } else {
        "Segoe MDL2 Assets"
    }
}

struct Surface<'a> {
    px: &'a mut [u32],
    width: i32,
    height: i32,
    s: f32,
}
impl Surface<'_> {
    fn shade(&mut self, area: (f32, f32, f32, f32), f: impl Fn(f32, f32, u32) -> u32) {
        let s = self.s;
        let lo = |v: f32| ((v * s) as i32 - 1).max(0);
        let hi = |v: f32| (v * s) as i32 + 2;
        let (x0, y0, x1, y1) = area;
        let left = lo(x0);
        let right = hi(x1).min(self.width);
        if left >= right {
            return;
        }
        let top = lo(y0);
        let bottom = hi(y1).min(self.height);
        for y in top..bottom {
            let i = (y * self.width + left) as usize;
            let py = (y as f32 + 0.5) / s;
            for (dx, p) in self.px[i..i + (right - left) as usize]
                .iter_mut()
                .enumerate()
            {
                *p = f((left as f32 + dx as f32 + 0.5) / s, py, *p);
            }
        }
    }
    /// Fast rounded rectangle: flat-fills interior span without SDF/sqrt, anti-aliases border & corners.
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        if w <= 0. || h <= 0. {
            return;
        }
        let s = self.s;
        let r = r.min(w * 0.5).min(h * 0.5);
        let lo = |v: f32| ((v * s) as i32 - 1).max(0);
        let hi = |v: f32| (v * s) as i32 + 2;
        let left = lo(x);
        let right = hi(x + w).min(self.width);
        let top = lo(y);
        let bottom = hi(y + h).min(self.height);
        if left >= right || top >= bottom {
            return;
        }
        let in_y0 = ((y + r) * s).ceil() as i32 + 1;
        let in_y1 = (((y + h - r) * s).floor() as i32 - 1).min(bottom);
        let in_x0 = ((x * s).ceil() as i32 + 1).max(left);
        let in_x1 = (((x + w) * s).floor() as i32 - 1).min(right);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5 - r;
        let hh = h * 0.5 - r;
        let can_fast = in_y0 < in_y1 && in_x0 < in_x1;

        for py in top..bottom {
            let row = (py * self.width) as usize;
            let v = (py as f32 + 0.5) / s;
            let dy = (v - cy).abs() - hh;
            if can_fast && py >= in_y0 && py < in_y1 {
                for px_x in left..in_x0 {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = dx.max(dy);
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], c, (r - d) * s + 0.5);
                }
                self.px[row + in_x0 as usize..row + in_x1 as usize].fill(c);
                for px_x in in_x1..right {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = dx.max(dy);
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], c, (r - d) * s + 0.5);
                }
            } else {
                for px_x in left..right {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = if dx > 0. && dy > 0. {
                        (dx * dx + dy * dy).sqrt()
                    } else {
                        dx.max(dy)
                    };
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], c, (r - d) * s + 0.5);
                }
            }
        }
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: u32) {
        self.rect(x - r, y - r, 2. * r, 2. * r, r, c)
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), size: f32, c: u32) {
        let s = self.s;
        let (x, y) = a;
        let (dx, dy) = (b.0 - x, b.1 - y);
        let len2 = dx * dx + dy * dy;
        let inv_len2 = if len2 > 1e-6 { 1.0 / len2 } else { 0.0 };
        let r = size / 2.;
        self.shade(
            (
                x.min(b.0) - r,
                y.min(b.1) - r,
                x.max(b.0) + r,
                y.max(b.1) + r,
            ),
            |u, v, p| {
                let t = (((u - x) * dx + (v - y) * dy) * inv_len2).clamp(0., 1.);
                let (qx, qy) = (u - x - dx * t, v - y - dy * t);
                mix(p, c, (r - (qx * qx + qy * qy).sqrt()) * s + 0.5)
            },
        )
    }
    /// Crisp SDF circular refresh icon with mathematically tangent arrowhead.
    fn refresh_arc(&mut self, cx: f32, cy: f32, spin: f32, spinning: bool, c: u32) {
        let base_ang = if spinning { spin * TAU } else { -0.55 };
        let span = if spinning { 4.4 } else { 4.75 };
        let r = 7.4;
        let s = self.s;
        self.shade((cx - 12., cy - 12., cx + 12., cy + 12.), |u, v, p| {
            let dx = u - cx;
            let dy = v - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_d = (dist - r).abs();
            if ring_d > 2.2 {
                return p;
            }
            let mut ang = dy.atan2(dx) - base_ang;
            while ang < 0. {
                ang += TAU;
            }
            while ang >= TAU {
                ang -= TAU;
            }
            if ang <= span {
                let fade = if spinning {
                    0.28 + 0.72 * (ang / span)
                } else {
                    1.0
                };
                mix(p, c, ((0.95 - ring_d) * s + 0.5).clamp(0., 1.) * fade)
            } else {
                p
            }
        });
        // Barbs straddle the backward tangent (tip_ang - PI/2 = tip_ang - 1.57)
        let tip_ang = base_ang + span;
        let (sn, cs) = tip_ang.sin_cos();
        let tip = (cx + r * cs, cy + r * sn);
        let back1 = (
            tip.0 + 3.8 * (tip_ang - 2.15).cos(),
            tip.1 + 3.8 * (tip_ang - 2.15).sin(),
        );
        let back2 = (
            tip.0 + 3.8 * (tip_ang - 0.95).cos(),
            tip.1 + 3.8 * (tip_ang - 0.95).sin(),
        );
        self.line(tip, back1, 1.55, c);
        self.line(tip, back2, 1.55, c);
    }
    fn box_at(&mut self, top: f32, height: f32, hot: bool, focus: bool) {
        self.rect(
            24.,
            top,
            342.,
            height,
            17.,
            if focus {
                MINT
            } else if hot {
                0x486076
            } else {
                0x2a3444
            },
        );
        self.rect(
            25.,
            top + 1.,
            340.,
            height - 2.,
            16.,
            if hot { 0x202c3b } else { 0x171f2c },
        );
    }
    fn draw_background_only(&mut self, home: bool, live: bool) {
        self.shade((0., 0., WIDTH as f32, HEIGHT as f32), |x, y, _| {
            let dx = (x - 195.) / 270.;
            let dy = (y - 205.) / 340.;
            mix(0x0c101a, 0x13202e, 1. - dx * dx - dy * dy)
        });
        if home {
            let (cx, cy) = (CENTER.0 as f32, CENTER.1 as f32);
            for n in -8..=8 {
                let k = n as f32;
                for side in [-1., 1.] {
                    let mut prev = None;
                    for i in 0..=50 {
                        let t = i as f32 / 50.;
                        let x = cx + side * (111. + t * 87.);
                        let y = cy
                            + side * (12. - 27. * (t * 4.4 - 0.8).sin())
                            + k * (2.5 + 4.0 * (t * 3.1).sin());
                        if let Some(a) = prev {
                            let col = mix(
                                0x101825,
                                if live { 0x23836b } else { 0x26536a },
                                (1. - k.abs() / 10.) * (t * PI).sin() * 0.72,
                            );
                            self.line(a, (x, y), 0.72, col);
                        }
                        prev = Some((x, y));
                    }
                }
            }
        }
    }
    fn power(&mut self, v: &View) {
        let pt = smoothstep(v.anim.power_t);
        let warn_live = v.mode == Mode::Running && v.ping == u64::MAX;
        let busy = matches!(
            v.mode,
            Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
        );
        let hot = v.hot == Item::Power;
        let pressed = hot && v.down == Item::Power;
        let breathe = if v.mode == Mode::WaitingVpn {
            0.55 + 0.45 * (v.anim.spin * TAU).sin()
        } else {
            1.0
        };
        let accent = if busy || warn_live {
            GOLD
        } else if v.mode == Mode::Error {
            CORAL
        } else {
            mix(MINT, 0x50ffbe, pt)
        };
        let s = self.s;
        let (cx, cy) = (CENTER.0 as f32, CENTER.1 as f32);
        let radius = if pressed { 86. } else { 90. };
        let rt = ease_out(v.anim.ripple_t);
        let has_ripple = v.anim.ripple_t < 1.0;
        let ripple_r = 90. + 54. * rt;
        let ripple_a = (1. - rt).powi(2) * 0.55;

        let base_glow = if hot { 0.16 } else { 0.078 };
        let glow_mul = (base_glow + (0.24 - base_glow) * pt) * breathe;
        let outer_a = 0.13 + 0.08 * pt;
        let inner_a = 0.26 + 0.23 * pt;

        self.shade((cx - 155., cy - 155., cx + 155., cy + 155.), |x, y, p| {
            let (dx, dy) = (x - cx, y - cy);
            let d = (dx * dx + dy * dy).sqrt();
            let glow = (1. - (d - 88.).max(0.) / 66.).max(0.);
            let mut p = mix(p, accent, glow * glow * glow_mul);
            let ring = |p, r: f32, w: f32, c| mix(p, c, (w / 2. - (d - r).abs()) * s + 0.5);
            if has_ripple {
                let rw = 2.6 * (1. - 0.5 * rt);
                let cov = ((rw / 2. - (d - ripple_r).abs()) * s + 0.5).clamp(0., 1.);
                p = mix(p, 0x7affd9, cov * ripple_a);
            }
            p = ring(p, 119., 0.9, mix(p, accent, outer_a));
            p = ring(
                p,
                99.,
                1.,
                if v.focus == Item::Power {
                    TEXT
                } else {
                    mix(p, accent, inner_a)
                },
            );
            let t = (dy + 90.) / 180.;
            let off_surf = if hot {
                mix(0x24414a, 0x11232f, t)
            } else {
                mix(0x1d303e, 0x101c29, t)
            };
            let on_surf = if warn_live {
                mix(0xffd28a, 0xd89342, t)
            } else {
                mix(0x85ffcb, if hot { 0x13cdbd } else { 0x30e6bf }, t)
            };
            let surface = mix(off_surf, on_surf, pt);
            p = mix(p, surface, (radius - d) * s + 0.5);
            let rim_off = mix(accent, 0x189390, t * 0.86);
            let rim = mix(rim_off, if warn_live { 0xffe4b8 } else { 0xb3ffe1 }, pt);
            ring(p, radius, if hot { 2.6 } else { 1.7 }, rim)
        });

        // 96 radial ticks: harmonious GOLD radar comet during Checking/Reconnecting/Stopping
        let comet = matches!(
            v.mode,
            Mode::Checking | Mode::Reconnecting | Mode::Stopping
        );
        let head = v.anim.spin * 96.;
        for i in 0..96 {
            let ang = i as f32 * TAU / 96.;
            let (sn, cs) = ang.sin_cos();
            let xy = |r: f32| (cx + r * sn, cy - r * cs);
            let major = i % 8 == 0;
            let mut col = if major {
                mix(0x659896, if warn_live { GOLD } else { 0x88fdda }, pt)
            } else {
                mix(0x325052, if warn_live { 0x8a6a38 } else { 0x439781 }, pt)
            };
            let mut width = if major { 1.65 } else { 1.1 };
            if comet {
                let mut behind = head - i as f32;
                while behind < 0. {
                    behind += 96.;
                }
                while behind >= 96. {
                    behind -= 96.;
                }
                if behind < 15. {
                    let f = (1. - behind / 15.).powi(2);
                    col = mix(col, GOLD, f);
                    width += 0.7 * f;
                }
            } else if v.mode == Mode::WaitingVpn && major {
                col = mix(col, GOLD, 0.45 * breathe);
            }
            self.line(xy(if major { 104. } else { 107. }), xy(111.), width, col);
        }

        let ink = mix(accent, DARK, pt);
        let cy_ic = cy - 15.;
        self.shade((cx - 31., cy_ic - 31., cx + 31., cy_ic + 31.), |x, y, p| {
            let (u, w) = ((x - cx).abs(), y - cy_ic);
            let d = if w < 0. && u < -w * 0.62 {
                ((u - 13.18).powi(2) + (w + 21.25).powi(2)).sqrt()
            } else {
                ((u * u + w * w).sqrt() - 25.).abs()
            };
            mix(p, ink, (2.75 - d) * s + 0.5)
        });
        self.line((cx, cy_ic - 29.), (cx, cy_ic - 4.), 5.5, ink);
    }
    /// Single-SDF rounded country flag (22x15, r=2.5) with crisp border and zero corner notches.
    fn flag(&mut self, x: f32, y: f32, code: &str) {
        self.rect(x - 1., y - 1., 24., 17., 3.5, 0x354659);
        let s = self.s;
        let (w, h, r) = (22., 15., 2.5);
        let (cx, cy) = (x + w * 0.5, y + h * 0.5);
        let (hw, hh) = (w * 0.5 - r, h * 0.5 - r);
        self.shade((x, y, x + w, y + h), |u, v, p| {
            let dx = (u - cx).abs() - hw;
            let dy = (v - cy).abs() - hh;
            let d = if dx > 0. && dy > 0. {
                (dx * dx + dy * dy).sqrt()
            } else {
                dx.max(dy)
            };
            let cov = ((r - d) * s + 0.5).clamp(0., 1.);
            if cov <= 0. {
                return p;
            }
            let lx = u - x;
            let ly = v - y;
            let c = match code {
                "NL" => {
                    if ly < 5. {
                        0xee4e55
                    } else if ly < 10. {
                        0xf5f6fa
                    } else {
                        0x467cfa
                    }
                }
                "DE" => {
                    if ly < 5. {
                        0x1c2028
                    } else if ly < 10. {
                        0xe03e44
                    } else {
                        0xf5c842
                    }
                }
                "FI" => {
                    if (5.5..9.5).contains(&ly) || (6.0..10.0).contains(&lx) {
                        0x2d68d8
                    } else {
                        0xf5f6fa
                    }
                }
                "SE" => {
                    if (6.0..9.0).contains(&ly) || (6.0..9.0).contains(&lx) {
                        0xf7c93b
                    } else {
                        0x2a69c7
                    }
                }
                "PL" => {
                    if ly < 7.5 { 0xf5f6fa } else { 0xe03e44 }
                }
                "FR" => {
                    if lx < 7.35 {
                        0x3262cf
                    } else if lx < 14.65 {
                        0xf5f6fa
                    } else {
                        0xe8484f
                    }
                }
                "EE" => {
                    if ly < 5. {
                        0x3b86e8
                    } else if ly < 10. {
                        0x1a1e26
                    } else {
                        0xf5f6fa
                    }
                }
                "LV" => {
                    if (6.0..9.0).contains(&ly) {
                        0xf5f6fa
                    } else {
                        0x9c2c3c
                    }
                }
                "CH" => {
                    if ((9.5..12.5).contains(&lx) && (3.0..12.0).contains(&ly))
                        || ((6.5..15.5).contains(&lx) && (6.0..9.0).contains(&ly))
                    {
                        0xf5f6fa
                    } else {
                        0xe03e44
                    }
                }
                _ => {
                    let cd = ((lx - 11.).powi(2) + (ly - 7.5).powi(2)).sqrt();
                    if cd < 3. { MINT } else { 0x2b55a8 }
                }
            };
            mix(p, c, cov)
        });
    }
    fn frame(&mut self, v: &View) {
        // Window chrome buttons
        for (item, x) in [
            (Item::Back, 32.),
            (Item::Gear, 273.),
            (Item::Refresh, 273.),
            (Item::Minimize, 323.),
            (Item::Close, 364.),
        ] {
            if v.hot == item || v.focus == item {
                self.rect(
                    x - 17.,
                    14.,
                    34.,
                    34.,
                    10.,
                    if item == Item::Close {
                        0xba3c56
                    } else {
                        0x293848
                    },
                )
            }
        }
        self.line((317.5, 31.5), (328.5, 31.5), 1.4, MUTE);
        self.line((358.5, 25.5), (369.5, 36.5), 1.45, TEXT);
        self.line((358.5, 36.5), (369.5, 25.5), 1.45, TEXT);
        if !matches!(v.page, Page::Home | Page::Activate) {
            for y in [24., 38.] {
                self.line((25., 31.), (32., y), 1.9, TEXT);
            }
            self.line((25., 31.), (41., 31.), 1.9, TEXT)
        }

        match v.page {
            Page::Activate => {
                self.shade((115., 66., 275., 186.), |x, y, p| {
                    let dx = x - 195.;
                    let dy = y - 122.;
                    let d = (dx * dx + dy * dy).sqrt();
                    let g = (1. - d / 78.).max(0.);
                    mix(p, MINT, g * g * 0.16)
                });
                let shake = if v.anim.shake_t < 1.0 {
                    (v.anim.shake_t * 4. * PI).sin() * 6. * (1. - v.anim.shake_t)
                } else {
                    0.
                };
                let box_hot = v.hot == Item::CodeBox || v.focus == Item::CodeBox;
                let border_c = if !v.activate_err.is_empty() && !v.activate_busy {
                    GOLD
                } else if box_hot {
                    MINT
                } else {
                    0x334458
                };
                self.rect(30. + shake, 236., 330., 54., 14., border_c);
                self.rect(31.5 + shake, 237.5, 327., 51., 12.5, 0x121a26);
                let p_hot = !v.activate_busy
                    && (v.hot == Item::PasteCode || v.focus == Item::PasteCode);
                self.rect(
                    272. + shake,
                    245.,
                    80.,
                    36.,
                    10.,
                    if p_hot { 0x2c4759 } else { 0x1e2c3c },
                );
                let ready = v.code_input.len() >= 8;
                let btn_hot = v.hot == Item::ActivateBtn || v.focus == Item::ActivateBtn;
                let btn_col = if v.activate_busy {
                    0x224b46
                } else if !ready {
                    if btn_hot { 0x234c48 } else { 0x1c3d3b }
                } else if btn_hot {
                    0x7dffdd
                } else {
                    MINT
                };
                self.rect(30., 312., 330., 54., 15., btn_col);
            }
            Page::Home => {
                self.rect(298., 22., 1., 18., 0., 0x283241);
                // Draw Power FIRST so glow NEVER bleeds over UpdateBanner!
                self.power(v);
                if v.update.is_some() {
                    let hot = v.hot == Item::UpdateBanner || v.focus == Item::UpdateBanner;
                    let has_err = !v.update_err.is_empty();
                    self.rect(
                        40.,
                        56.,
                        310.,
                        30.,
                        15.,
                        if has_err {
                            GOLD
                        } else if hot {
                            MINT
                        } else {
                            0x2a6964
                        },
                    );
                    self.rect(
                        41.,
                        57.,
                        308.,
                        28.,
                        14.,
                        if has_err {
                            0x2c2218
                        } else if hot {
                            0x1c4544
                        } else {
                            0x143033
                        },
                    );
                }
                // Wide clickable HomeServer chip (subtle resting pill when selectable!)
                let srv_hot = v.hot == Item::HomeServer || v.focus == Item::HomeServer;
                if v.can_select() {
                    self.rect(
                        32.,
                        393.,
                        326.,
                        28.,
                        13.,
                        if v.focus == Item::HomeServer {
                            MINT
                        } else if srv_hot {
                            0x425b73
                        } else {
                            0x212d3d
                        },
                    );
                    self.rect(
                        33.,
                        394.,
                        324.,
                        26.,
                        12.,
                        if srv_hot { 0x1d2b3b } else { 0x131c28 },
                    );
                }
                self.box_at(442., 70., v.hot == Item::Game, v.focus == Item::Game);
                if v.can_select() {
                    self.line((328., 474.), (334., 480.), 2., MUTE);
                    self.line((334., 480.), (340., 474.), 2., MUTE);
                }
            }
            Page::Files => {
                // Rounded pill chrome for Up / Drives / Prev / Next
                if !v.folder.path.as_os_str().is_empty() {
                    for (item, x) in [(Item::Up, 24.), (Item::Drives, 322.)] {
                        let hot = v.hot == item || v.focus == item;
                        self.rect(
                            x,
                            73.,
                            44.,
                            40.,
                            11.,
                            if v.focus == item {
                                MINT
                            } else if hot {
                                0x486076
                            } else {
                                0x263242
                            },
                        );
                        self.rect(
                            x + 1.,
                            74.,
                            42.,
                            38.,
                            10.,
                            if hot { 0x223040 } else { 0x161f2c },
                        );
                    }
                }
                self.box_at(122., 280., false, false);
                for i in 0..v.folder.rows.len() {
                    let y = 124. + i as f32 * 46.;
                    if v.hot == Item::Entry(i) || v.focus == Item::Entry(i) {
                        self.rect(28., y + 1., 334., 44., 12., 0x263645);
                    }
                }
                if v.folder.offset > 0 {
                    let hot = v.hot == Item::Prev || v.focus == Item::Prev;
                    self.rect(
                        24.,
                        416.,
                        64.,
                        40.,
                        11.,
                        if v.focus == Item::Prev {
                            MINT
                        } else if hot {
                            0x486076
                        } else {
                            0x263242
                        },
                    );
                    self.rect(
                        25.,
                        417.,
                        62.,
                        38.,
                        10.,
                        if hot { 0x223040 } else { 0x161f2c },
                    );
                }
                if v.folder.more {
                    let hot = v.hot == Item::Next || v.focus == Item::Next;
                    self.rect(
                        302.,
                        416.,
                        64.,
                        40.,
                        11.,
                        if v.focus == Item::Next {
                            MINT
                        } else if hot {
                            0x486076
                        } else {
                            0x263242
                        },
                    );
                    self.rect(
                        303.,
                        417.,
                        62.,
                        38.,
                        10.,
                        if hot { 0x223040 } else { 0x161f2c },
                    );
                }
            }
            Page::Games => {
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 76. + 68. * i as f32;
                    let item = Item::GamePick(i);
                    self.box_at(y, 58., v.hot == item, v.focus == item);
                    if g.as_os_str().eq_ignore_ascii_case(v.path.as_os_str()) {
                        self.line((326., y + 29.), (331., y + 34.), 2., MINT);
                        self.line((331., y + 34.), (341., y + 23.), 2., MINT);
                    }
                }
                self.box_at(454., 58., v.hot == Item::Browse, v.focus == Item::Browse);
                self.rect(40., 465., 36., 36., 10., 0x223845);
                self.line((51., 483.), (65., 483.), 2., MINT);
                self.line((58., 476.), (58., 490.), 2., MINT);
            }
            Page::Servers => {
                self.rect(298., 22., 1., 18., 0., 0x283241);
                let ref_col = if v.ping_servers_busy
                    || v.hot == Item::Refresh
                    || v.focus == Item::Refresh
                {
                    MINT
                } else {
                    TEXT
                };
                self.refresh_arc(273., 31., v.anim.spin, v.ping_servers_busy, ref_col);
                self.box_at(
                    76.,
                    58.,
                    v.hot == Item::ServerAuto,
                    v.focus == Item::ServerAuto,
                );
                self.rect(40., 87., 36., 36., 10., 0x1e3846);
                if v.selected_server == "auto" {
                    self.line((326., 105.), (331., 110.), 2., MINT);
                    self.line((331., 110.), (341., 99.), 2., MINT);
                }
                for (i, srv) in v.servers.iter().take(4).enumerate() {
                    let y = 144. + 68. * i as f32;
                    let item = Item::ServerPick(i);
                    self.box_at(y, 58., v.hot == item, v.focus == item);
                    self.rect(40., y + 11., 36., 36., 10., 0x2c3b4e);
                    self.rect(41., y + 12., 34., 34., 9., 0x1a2535);
                    self.flag(47., y + 21.5, &srv.code);
                    if v.selected_server.eq_ignore_ascii_case(&srv.id) {
                        self.line((326., y + 29.), (331., y + 34.), 2., MINT);
                        self.line((331., y + 34.), (341., y + 23.), 2., MINT);
                    }
                }
                if v.is_admin {
                    self.box_at(
                        454.,
                        58.,
                        v.hot == Item::EditServers,
                        v.focus == Item::EditServers,
                    );
                    self.rect(40., 465., 36., 36., 10., 0x223845);
                    self.line((51., 483.), (65., 483.), 2., MINT);
                    self.line((58., 476.), (58., 490.), 2., MINT);
                }
            }
            Page::Settings => {
                if v.is_admin {
                    self.rect(298., 22., 1., 18., 0., 0x283241);
                    let hot = v.hot == Item::AdminBtn || v.focus == Item::AdminBtn;
                    self.rect(
                        196.,
                        16.,
                        98.,
                        30.,
                        13.,
                        if hot { MINT } else { 0x2a6964 },
                    );
                    self.rect(
                        197.,
                        17.,
                        96.,
                        28.,
                        12.,
                        if hot { 0x1c4544 } else { 0x143033 },
                    );
                }
                // Card 1: 7 compact toggles (y = 62..300)
                self.box_at(62., 238., false, false);
                for y in [96., 130., 164., 198., 232., 266.] {
                    self.rect(44., y, 302., 1., 0., 0x273141);
                }
                for (i, key) in [
                    Item::Ping,
                    Item::Mini,
                    Item::AutoConn,
                    Item::Auto,
                    Item::Eu,
                    Item::Cloak,
                    Item::Redund,
                ]
                .into_iter()
                .enumerate()
                {
                    let y = 79. + 34. * i as f32;
                    if v.focus == key || v.hot == key {
                        self.rect(
                            28.,
                            y - 15.,
                            334.,
                            30.,
                            9.,
                            if v.focus == key { 0x304352 } else { 0x202c3b },
                        );
                    }
                    let t = smoothstep(v.anim.toggle[i]);
                    self.rect(308., y - 9.5, 38., 19., 9.5, mix(0x435063, MINT, t));
                    let stretch = 2.6 * (t * PI).sin();
                    let kw = 13.6 + stretch;
                    let kx = 318. + 18. * t;
                    self.rect(kx - kw * 0.5, y - 6.8, kw, 13.6, 6.8, mix(TEXT, DARK, t));
                }
                // Card 2: Server, 60s Ping Graph, EU Bench, Traffic/RAM (y = 308..492)
                self.box_at(308., 184., false, false);
                for y in [348., 408., 450.] {
                    self.rect(44., y, 302., 1., 0., 0x273141);
                }
                if v.hot == Item::ServerRow || v.focus == Item::ServerRow {
                    self.rect(
                        28.,
                        311.,
                        334.,
                        34.,
                        9.,
                        if v.focus == Item::ServerRow {
                            0x304352
                        } else {
                            0x202c3b
                        },
                    );
                }
                let srv = v.chosen_server();
                self.flag(44., 320.5, &srv.code);
                if v.can_select() {
                    self.line((340., 323.), (345., 328.), 1.8, MUTE);
                    self.line((345., 328.), (340., 333.), 1.8, MUTE);
                }
                // 60-second live ping & packet-loss mini-graph
                if v.history_len > 0 {
                    for gy in [358., 380., 402.] {
                        self.rect(44., gy, 222., 1., 0., 0x1f2b3a);
                    }
                    let slice = &v.history[..v.history_len.min(30)];
                    let max_ms = slice.iter().copied().max().unwrap_or(0).max(60) as f32;
                    let step = 222. / 30.;
                    let empty = 30 - slice.len();
                    for slot in 0..empty {
                        let bx = 44. + slot as f32 * step;
                        self.rect(bx, 398., 5.2, 4., 2.0, 0x1c2838);
                    }
                    for (i, &sample) in slice.iter().enumerate() {
                        let slot = empty + i;
                        let bx = 44. + slot as f32 * step;
                        if sample == 0 {
                            self.rect(bx, 388., 5.2, 14., 2.2, CORAL);
                        } else {
                            let h = ((sample as f32 / max_ms) * 40.).clamp(4., 40.);
                            let col = if sample <= 65 {
                                MINT
                            } else if sample <= 100 {
                                GOLD
                            } else {
                                CORAL
                            };
                            self.rect(bx, 402. - h, 5.2, h, 2.2, col);
                        }
                    }
                } else {
                    self.rect(44., 394., 302., 1., 0., 0x212c3c);
                }
                if v.hot == Item::Bench || v.focus == Item::Bench {
                    self.rect(
                        28.,
                        411.,
                        334.,
                        36.,
                        9.,
                        if v.focus == Item::Bench {
                            0x304352
                        } else {
                            0x202c3b
                        },
                    );
                }
                // Bottom utility row (y = 500..534)
                let diag_hot = v.hot == Item::CopyDiag || v.focus == Item::CopyDiag;
                self.rect(
                    24.,
                    500.,
                    190.,
                    34.,
                    11.,
                    if v.focus == Item::CopyDiag {
                        MINT
                    } else if diag_hot {
                        0x486076
                    } else {
                        0x2a3444
                    },
                );
                self.rect(
                    25.,
                    501.,
                    188.,
                    32.,
                    10.,
                    if diag_hot { 0x202c3b } else { 0x171f2c },
                );
                let key_clickable = v.can_select() && v.profile_code != "OWNER-LAPTOP";
                let key_hot =
                    key_clickable && (v.hot == Item::ChangeKey || v.focus == Item::ChangeKey);
                self.rect(
                    222.,
                    500.,
                    144.,
                    34.,
                    11.,
                    if !key_clickable {
                        0x1d2635
                    } else if v.focus == Item::ChangeKey {
                        MINT
                    } else if key_hot {
                        0x486076
                    } else {
                        0x2a3444
                    },
                );
                self.rect(
                    223.,
                    501.,
                    142.,
                    32.,
                    10.,
                    if !key_clickable {
                        0x121924
                    } else if key_hot {
                        0x202c3b
                    } else {
                        0x171f2c
                    },
                );
            }
            Page::Admin => {
                self.rect(298., 22., 1., 18., 0., 0x283241);
                let ref_col = if v.admin_busy
                    || v.hot == Item::Refresh
                    || v.focus == Item::Refresh
                {
                    MINT
                } else {
                    TEXT
                };
                self.refresh_arc(273., 31., v.anim.spin, v.admin_busy, ref_col);

                // Stats card (64..108)
                self.box_at(64., 44., false, false);
                if let Some(d) = &v.admin_data {
                    self.dot(44., 86., 3.8, if d.online > 0 { MINT } else { MUTE });
                }

                // Create card (116..204)
                self.box_at(116., 88., false, false);
                let name_hot = v.hot == Item::AdminName || v.focus == Item::AdminName;
                self.rect(
                    36.,
                    124.,
                    212.,
                    34.,
                    9.,
                    if name_hot { MINT } else { 0x334458 },
                );
                self.rect(37., 125., 210., 32., 8., 0x111824);
                let ready = !v.admin_name.trim().is_empty();
                let add_hot = v.hot == Item::AdminCreate || v.focus == Item::AdminCreate;
                self.rect(
                    256.,
                    124.,
                    98.,
                    34.,
                    9.,
                    if v.admin_busy {
                        0x224b46
                    } else if !ready {
                        if add_hot { 0x234c48 } else { 0x1c3d3b }
                    } else if add_hot {
                        0x7dffdd
                    } else {
                        MINT
                    },
                );
                for (days, x, w) in [(7u32, 36., 78.), (30, 122., 84.), (0, 214., 140.)] {
                    let active = v.admin_days == days;
                    let hot = v.hot == Item::AdminDays(days) || v.focus == Item::AdminDays(days);
                    self.rect(
                        x,
                        166.,
                        w,
                        30.,
                        9.,
                        if active {
                            MINT
                        } else if hot {
                            0x486076
                        } else {
                            0x2a3444
                        },
                    );
                    self.rect(
                        x + 1.,
                        167.,
                        w - 2.,
                        28.,
                        8.,
                        if active {
                            0x17373a
                        } else if hot {
                            0x202c3b
                        } else {
                            0x141d29
                        },
                    );
                }

                // Friends list card (212..498)
                self.box_at(212., 286., false, false);
                for (f, x, w) in [(0u8, 36., 98.), (1, 140., 106.), (2, 252., 102.)] {
                    let active = v.admin_filter == f;
                    let hot = v.hot == Item::AdminFilter(f) || v.focus == Item::AdminFilter(f);
                    self.rect(
                        x,
                        220.,
                        w,
                        28.,
                        9.,
                        if active {
                            0x2a6964
                        } else if hot {
                            0x3d5166
                        } else {
                            0x243040
                        },
                    );
                    self.rect(
                        x + 1.,
                        221.,
                        w - 2.,
                        26.,
                        8.,
                        if active {
                            0x17373a
                        } else if hot {
                            0x202c3b
                        } else {
                            0x141d29
                        },
                    );
                }

                let list = v.admin_filtered_keys();
                let start = v.admin_page * 4;
                for (i, row) in list.iter().skip(start).take(4).enumerate() {
                    let y = 256. + 58. * i as f32;
                    self.rect(32., y, 326., 52., 10., 0x131b27);
                    let dot_c = if row.online {
                        MINT
                    } else if row.status == "new" {
                        CYAN
                    } else if row.status == "revoked" || row.status == "expired" {
                        CORAL
                    } else {
                        MUTE
                    };
                    self.dot(44., y + 18., 3.5, dot_c);

                    let confirming = v.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    if confirming {
                        let chot = v.hot == Item::AdminConfirm || v.focus == Item::AdminConfirm;
                        self.rect(
                            224.,
                            y + 11.,
                            96.,
                            30.,
                            8.,
                            if chot { 0xd94865 } else { 0xba3c56 },
                        );
                        let xhot = v.hot == Item::AdminCancel || v.focus == Item::AdminCancel;
                        self.rect(
                            324.,
                            y + 11.,
                            32.,
                            30.,
                            8.,
                            if xhot { 0x354659 } else { 0x233040 },
                        );
                    } else {
                        for (item, bx, bw) in admin_row_buttons(row, i) {
                            let hot = v.hot == item || v.focus == item;
                            let danger = matches!(item, Item::AdminRevoke(_));
                            let bg = if hot {
                                if danger { 0xba3c56 } else { 0x2b3e52 }
                            } else {
                                0x1d2938
                            };
                            self.rect(bx as f32, y + 11., bw as f32, 30., 8., bg);
                        }
                    }
                }

                // Pagination pills (y = 506..536) — never overlapped because toast sits at top!
                if v.admin_page > 0 {
                    let hot = v.hot == Item::AdminPrev || v.focus == Item::AdminPrev;
                    self.rect(
                        24.,
                        506.,
                        72.,
                        30.,
                        9.,
                        if v.focus == Item::AdminPrev {
                            MINT
                        } else if hot {
                            0x3d5166
                        } else {
                            0x263242
                        },
                    );
                    self.rect(
                        25.,
                        507.,
                        70.,
                        28.,
                        8.,
                        if hot { 0x233142 } else { 0x171f2c },
                    );
                }
                if start + 4 < list.len() {
                    let hot = v.hot == Item::AdminNext || v.focus == Item::AdminNext;
                    self.rect(
                        294.,
                        506.,
                        72.,
                        30.,
                        9.,
                        if v.focus == Item::AdminNext {
                            MINT
                        } else if hot {
                            0x3d5166
                        } else {
                            0x263242
                        },
                    );
                    self.rect(
                        295.,
                        507.,
                        70.,
                        28.,
                        8.,
                        if hot { 0x233142 } else { 0x171f2c },
                    );
                }
            }
        }
    }
}

pub(super) struct Canvas {
    dc: HDC,
    dib: HBITMAP,
    original: HGDIOBJ,
    bits: *mut u32,
    scale: f32,
    pub width: i32,
    pub height: i32,
    icon_font: &'static str,
    logo: HICON,
    logo_big: HICON,
    rob: HICON,
    other: HICON,
    game_icons: Vec<HICON>,
    bg_cache: Vec<u32>,
    bg_key: Option<(bool, bool)>,
    fonts: HashMap<(i32, i32), HFONT>,
}
fn destroy(icon: HICON) {
    if !icon.is_null() {
        unsafe {
            DestroyIcon(icon);
        }
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.original);
            DeleteObject(self.dib);
            DeleteDC(self.dc);
            for (_, f) in self.fonts.drain() {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
        destroy(self.rob);
        destroy(self.other);
        destroy(self.logo);
        destroy(self.logo_big);
        for h in self.game_icons.drain(..) {
            destroy(h);
        }
    }
}
impl Canvas {
    pub fn new(dpi: u32, v: &View) -> io::Result<Self> {
        let scale = (dpi as f32 / 96.).clamp(1., 2.5);
        let px = |n: i32| (n as f32 * scale).round() as i32;
        let (width, height) = (px(WIDTH), px(HEIGHT));
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut raw = null_mut();
            let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut raw, null_mut(), 0);
            if dib.is_null() {
                let e = io::Error::last_os_error();
                DeleteDC(dc);
                return Err(e);
            }
            let original = SelectObject(dc, dib);
            SetBkMode(dc, TRANSPARENT as _);
            let logo = LoadImageW(
                GetModuleHandleW(null()),
                1usize as _,
                IMAGE_ICON,
                px(32),
                px(32),
                0,
            );
            let logo_big = LoadImageW(
                GetModuleHandleW(null()),
                1usize as _,
                IMAGE_ICON,
                px(64),
                px(64),
                0,
            );
            let rob = LoadImageW(
                null_mut(),
                wide(STEAM_ICON).as_ptr(),
                IMAGE_ICON,
                px(42),
                px(42),
                LR_LOADFROMFILE,
            );
            let mut canvas = Self {
                dc,
                dib,
                original,
                bits: raw.cast(),
                scale,
                width,
                height,
                icon_font: detect_icon_font(),
                logo,
                logo_big,
                rob,
                other: null_mut(),
                game_icons: Vec::new(),
                bg_cache: Vec::new(),
                bg_key: None,
                fonts: HashMap::new(),
            };
            canvas.select_icon(v);
            canvas.refresh_game_icons(v);
            Ok(canvas)
        }
    }
    /// Release cached background buffer when window hides to tray (~2 MB saved at 150% DPI).
    pub fn trim_cache(&mut self) {
        self.bg_cache.clear();
        self.bg_cache.shrink_to_fit();
        self.bg_key = None;
    }
    fn px(&self, n: i32) -> i32 {
        (n as f32 * self.scale).round() as i32
    }
    pub fn logical(&self, n: i32) -> i32 {
        (n as f32 / self.scale).floor() as i32
    }
    fn extract_icon(&self, path: &Path, logical_size: i32) -> HICON {
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            return null_mut();
        }
        let sz = self.px(logical_size);
        let mut h = null_mut();
        unsafe {
            PrivateExtractIconsW(
                wide(&path.to_string_lossy()).as_ptr(),
                0,
                sz,
                sz,
                &mut h,
                null_mut(),
                1,
                0,
            );
        }
        h
    }
    pub fn select_icon(&mut self, v: &View) {
        destroy(self.other);
        self.other = if v.rob() && !self.rob.is_null() {
            null_mut()
        } else {
            self.extract_icon(&v.path, 42)
        };
    }
    pub fn refresh_game_icons(&mut self, v: &View) {
        for h in self.game_icons.drain(..) {
            destroy(h);
        }
        for g in v.games.iter().take(5) {
            let h = if games::is_rob_run(g) && !self.rob.is_null() {
                null_mut()
            } else {
                self.extract_icon(g, 36)
            };
            self.game_icons.push(h);
        }
    }
    fn surface(&mut self) -> Surface<'_> {
        unsafe {
            GdiFlush();
        }
        Surface {
            px: unsafe {
                std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
            },
            width: self.width,
            height: self.height,
            s: self.scale,
        }
    }
    fn ensure_background(&mut self, home: bool, live: bool) {
        let key = (home, live);
        let total = (self.width * self.height) as usize;
        if self.bg_key != Some(key) || self.bg_cache.len() != total {
            self.bg_cache.resize(total, 0);
            let mut surf = Surface {
                px: &mut self.bg_cache,
                width: self.width,
                height: self.height,
                s: self.scale,
            };
            surf.draw_background_only(home, live);
            self.bg_key = Some(key);
        }
        unsafe {
            GdiFlush();
            let dst = std::slice::from_raw_parts_mut(self.bits, total);
            dst.copy_from_slice(&self.bg_cache);
        }
    }
    fn get_font(&mut self, size: i32, weight: i32) -> HFONT {
        if let Some(&f) = self.fonts.get(&(size, weight)) {
            return f;
        }
        let name = if weight == 0 {
            self.icon_font
        } else {
            "Segoe UI"
        };
        let font = unsafe {
            CreateFontW(
                -self.px(size),
                0,
                0,
                0,
                if weight == 0 { 400 } else { weight },
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide(name).as_ptr(),
            )
        };
        self.fonts.insert((size, weight), font);
        font
    }
    /// Draws an HICON with true anti-aliased SDF rounded corners (zero jagged 1-bit GDI clip edges).
    fn icon(&mut self, icon: HICON, x: i32, y: i32, size: i32, rounded: bool) {
        if icon.is_null() {
            if rounded {
                self.surface()
                    .rect(x as f32, y as f32, size as f32, size as f32, 10., 0x1e3040);
            }
            self.text("\u{e7fc}", (x, y, size, size), 20, 0, MINT, DT_CENTER);
            return;
        }
        let x0 = self.px(x).max(0);
        let y0 = self.px(y).max(0);
        let sz = self.px(size);
        let x1 = (x0 + sz).min(self.width);
        let y1 = (y0 + sz).min(self.height);
        let rw = (x1 - x0).max(0) as usize;
        let rh = (y1 - y0).max(0) as usize;
        let mut saved = Vec::new();
        if rounded && rw > 0 && rh > 0 {
            unsafe {
                GdiFlush();
                let px =
                    std::slice::from_raw_parts(self.bits, (self.width * self.height) as usize);
                saved.reserve(rw * rh);
                for py in y0..y1 {
                    let row = (py * self.width + x0) as usize;
                    saved.extend_from_slice(&px[row..row + rw]);
                }
            }
        }
        unsafe {
            DrawIconEx(
                self.dc,
                x0,
                y0,
                icon,
                sz,
                sz,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
        if rounded && !saved.is_empty() {
            let s = self.scale;
            let r = (size as f32 * 0.24).max(7.5);
            let cx = x as f32 + size as f32 * 0.5;
            let cy = y as f32 + size as f32 * 0.5;
            let h = size as f32 * 0.5 - r;
            unsafe {
                GdiFlush();
                let px =
                    std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize);
                for dy_i in 0..rh {
                    let py = y0 + dy_i as i32;
                    let v = (py as f32 + 0.5) / s;
                    let dy = (v - cy).abs() - h;
                    if dy <= 0. {
                        continue;
                    }
                    let row = (py * self.width + x0) as usize;
                    for dx_i in 0..rw {
                        let px_x = x0 + dx_i as i32;
                        let u = (px_x as f32 + 0.5) / s;
                        let dx = (u - cx).abs() - h;
                        if dx <= 0. {
                            continue;
                        }
                        let d = (dx * dx + dy * dy).sqrt();
                        let cov = ((r - d) * s + 0.5).clamp(0., 1.);
                        if cov < 1. {
                            let bg = saved[dy_i * rw + dx_i];
                            let fg = px[row + dx_i];
                            px[row + dx_i] = mix(bg, fg, cov);
                        }
                    }
                }
            }
        }
    }
    fn text(
        &mut self,
        label: &str,
        area: (i32, i32, i32, i32),
        size: i32,
        weight: i32,
        rgb: u32,
        align: u32,
    ) -> i32 {
        let (x, y, w, h) = area;
        let mut stack = [0u16; 256];
        let mut heap = Vec::new();
        let mut count = 0usize;
        for u in label.encode_utf16() {
            if count < 255 {
                stack[count] = u;
                count += 1;
            } else {
                if heap.is_empty() {
                    heap.extend_from_slice(&stack[..count]);
                }
                heap.push(u);
            }
        }
        let (ptr, len) = if heap.is_empty() {
            stack[count] = 0;
            (stack.as_ptr(), count as i32)
        } else {
            heap.push(0);
            (heap.as_ptr(), (heap.len() - 1) as i32)
        };

        let font = self.get_font(size, weight);
        // Never OR DT_END_ELLIPSIS with DT_PATH_ELLIPSIS or DT_CALCRECT!
        let ellipsis = if align & (DT_PATH_ELLIPSIS | DT_CALCRECT) != 0 {
            0
        } else {
            DT_END_ELLIPSIS
        };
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
                ptr,
                len,
                &mut rect,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | ellipsis,
            );
            SelectObject(self.dc, old);
            self.logical(rect.right - rect.left)
        }
    }
    pub fn draw(&mut self, v: &View) {
        self.ensure_background(v.page == Page::Home, v.mode == Mode::Running);
        self.surface().frame(v);

        if v.page == Page::Home {
            self.icon(self.logo, 22, 15, 32, false);
            self.text("RobRoute", (63, 10, 165, 42), 19, 600, TEXT, DT_LEFT);
            self.text(
                "\u{e713}",
                (252, 10, 42, 42),
                19,
                0,
                if v.hot == Item::Gear || v.focus == Item::Gear {
                    MINT
                } else {
                    TEXT
                },
                DT_CENTER,
            );
        } else if v.page == Page::Activate {
            self.icon(self.logo, 22, 15, 32, false);
            self.text("RobRoute", (63, 10, 165, 42), 19, 600, TEXT, DT_LEFT);
        } else {
            self.text(
                match v.page {
                    Page::Files => "Файл игры",
                    Page::Games => "Выбор игры",
                    Page::Servers => "Серверы",
                    Page::Admin => "Админка",
                    _ => "Настройки",
                },
                (61, 10, 130, 42),
                20,
                600,
                TEXT,
                DT_LEFT,
            );
            if v.page == Page::Settings {
                if v.is_admin {
                    self.text("Админка  ›", (196, 16, 98, 30), 12, 600, MINT, DT_CENTER);
                } else {
                    let term = if v.days_left < 0 {
                        "∞".into()
                    } else {
                        format!("{} дн.", v.days_left)
                    };
                    let tag = format!("v{} · {term}", env!("CARGO_PKG_VERSION"));
                    self.text(&tag, (194, 10, 102, 42), 12, 500, MUTE, DT_RIGHT);
                }
            }
        }

        match v.page {
            Page::Activate => {
                self.icon(self.logo_big, 163, 88, 64, false);
                self.text(
                    "Активация доступа",
                    (30, 162, 330, 32),
                    21,
                    600,
                    TEXT,
                    DT_CENTER,
                );
                self.text(
                    "Введи одноразовый ключ от друга",
                    (30, 195, 330, 24),
                    14,
                    400,
                    MUTE,
                    DT_CENTER,
                );
                let shake = if v.anim.shake_t < 1.0 {
                    ((v.anim.shake_t * 4. * PI).sin() * 6. * (1. - v.anim.shake_t)).round() as i32
                } else {
                    0
                };
                let focused = v.focus == Item::CodeBox;
                if v.code_input.is_empty() {
                    self.text(
                        "ROB-XXXX-XXXX",
                        (46 + shake, 238, 218, 50),
                        18,
                        500,
                        0x55667a,
                        DT_LEFT,
                    );
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface()
                            .rect(45. + shake as f32, 252., 2., 22., 1., MINT);
                    }
                } else {
                    let tw = self
                        .text(&v.code_input, (0, 0, 218, 50), 18, 600, TEXT, DT_CALCRECT)
                        .min(212);
                    self.text(
                        &v.code_input,
                        (46 + shake, 238, 218, 50),
                        18,
                        600,
                        TEXT,
                        DT_LEFT,
                    );
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface()
                            .rect((46 + shake + tw + 2) as f32, 252., 2., 22., 1., MINT);
                    }
                }
                self.text(
                    "Вставить",
                    (272 + shake, 245, 80, 36),
                    13,
                    600,
                    if v.activate_busy { MUTE } else { MINT },
                    DT_CENTER,
                );
                let ready = v.code_input.len() >= 8;
                self.text(
                    if v.activate_busy {
                        "Активируем…"
                    } else {
                        "Активировать"
                    },
                    (30, 312, 330, 54),
                    16,
                    600,
                    if v.activate_busy {
                        MINT
                    } else if ready {
                        DARK
                    } else {
                        0x89aba8
                    },
                    DT_CENTER,
                );
                if !v.activate_err.is_empty() {
                    let col = if v.activate_busy { MINT } else { GOLD };
                    self.text(&v.activate_err, (24, 382, 342, 28), 14, 500, col, DT_CENTER);
                }
                self.text(
                    "Ключ привязывается к этому компьютеру (1 ПК)",
                    (24, 480, 342, 22),
                    12,
                    400,
                    MUTE,
                    DT_CENTER,
                );
                self.text(
                    "Можно вставить всё сообщение целиком (Ctrl+V)",
                    (24, 502, 342, 20),
                    12,
                    400,
                    0x637388,
                    DT_CENTER,
                );
            }
            Page::Home => {
                if let Some(rel) = &v.update {
                    let (banner, col) = if !v.update_err.is_empty() {
                        (v.update_err.clone(), GOLD)
                    } else if v.update_busy {
                        ("Скачиваем и проверяем обновление…".into(), MINT)
                    } else {
                        (format!("Доступна версия {}  ·  Обновить ›", rel.version), MINT)
                    };
                    self.text(&banner, (44, 56, 302, 30), 13, 600, col, DT_CENTER);
                }
                let pt = smoothstep(v.anim.power_t);
                let label = match v.mode {
                    Mode::Running => "Отключить",
                    Mode::Checking | Mode::WaitingVpn | Mode::Reconnecting => "Отмена",
                    Mode::Stopping => "Отключение",
                    _ => "Подключить",
                };
                self.text(
                    label,
                    (108, 248, 174, 34),
                    18,
                    600,
                    mix(TEXT, DARK, pt),
                    DT_CENTER,
                );
                let color = match v.mode {
                    Mode::Idle if v.prefs & 32 != 0 => CYAN,
                    Mode::Idle => MUTE,
                    Mode::Running if v.ping != u64::MAX => MINT,
                    Mode::Error => CORAL,
                    _ => GOLD,
                };
                // True balanced centered [● Status]
                let n = self
                    .text(&v.status, (0, 0, 316, 28), 15, 500, color, DT_CALCRECT)
                    .min(316);
                let total = 7.4 + 7.0 + n as f32;
                let sx = (195. - total * 0.5).max(20.);
                self.surface().dot(sx + 3.7, 378., 3.7, color);
                self.text(
                    &v.status,
                    ((sx + 14.4).round() as i32, 363, n + 8, 30),
                    15,
                    500,
                    color,
                    DT_LEFT,
                );

                // Wide clickable HomeServer chip (326px wide — never clips!)
                let srv = v.chosen_server();
                let mut sub = if v.selected_server == "auto" && v.mode != Mode::Running {
                    format!("Авто · {}", srv.name)
                } else {
                    srv.name.clone()
                };
                if v.prefs & 8 != 0 {
                    sub.push_str(" · EU");
                }
                if v.redundant || (v.mode != Mode::Running && v.prefs & 64 != 0) {
                    sub.push_str(" · Анти-потери");
                } else if v.cloaked || (v.mode != Mode::Running && v.prefs & 16 != 0) {
                    sub.push_str(" · Анти-DPI");
                }
                if v.can_select() {
                    sub.push_str("  ›");
                }
                let sub_col = if v.hot == Item::HomeServer || v.focus == Item::HomeServer {
                    TEXT
                } else {
                    MUTE
                };
                self.text(&sub, (38, 395, 314, 24), 13, 500, sub_col, DT_CENTER);

                let game_ic = if v.rob() && !self.rob.is_null() {
                    self.rob
                } else {
                    self.other
                };
                self.icon(game_ic, 39, 456, 42, true);
                let name = v.game_name();
                self.text(&name, (96, 452, 212, 50), 17, 600, TEXT, DT_LEFT);
                if !v.can_select() {
                    self.text("\u{e72e}", (314, 457, 40, 40), 15, 0, MUTE, DT_CENTER);
                }
            }
            Page::Files => {
                let f = &v.folder;
                let highlight = |i| {
                    if i == v.hot || i == v.focus {
                        MINT
                    } else {
                        TEXT
                    }
                };
                if f.path.as_os_str().is_empty() {
                    self.text("Этот компьютер", (28, 70, 335, 46), 16, 600, TEXT, DT_LEFT);
                } else {
                    self.text(
                        "\u{e74a}",
                        (24, 73, 44, 40),
                        16,
                        0,
                        highlight(Item::Up),
                        DT_CENTER,
                    );
                    self.text(
                        &f.path.to_string_lossy(),
                        (76, 73, 238, 40),
                        13,
                        500,
                        MUTE,
                        DT_LEFT | DT_PATH_ELLIPSIS,
                    );
                    self.text(
                        "\u{e7f8}",
                        (322, 73, 44, 40),
                        17,
                        0,
                        highlight(Item::Drives),
                        DT_CENTER,
                    );
                }
                if f.rows.is_empty() {
                    self.text(
                        if f.error {
                            "Нет доступа к папке"
                        } else {
                            "Нет папок и .exe"
                        },
                        (25, 234, 340, 50),
                        15,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                for (i, (path, folder)) in f.rows.iter().enumerate() {
                    let y = 124 + 46 * i as i32;
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    self.text(
                        if *folder { "\u{e8b7}" } else { "\u{e7fc}" },
                        (39, y, 30, 46),
                        17,
                        0,
                        if *folder { MUTE } else { MINT },
                        DT_CENTER,
                    );
                    self.text(
                        &name,
                        (81, y, 268, 46),
                        15,
                        500,
                        highlight(Item::Entry(i)),
                        DT_LEFT,
                    );
                }
                if f.more || f.offset > 0 {
                    self.text(
                        &format!("{} – {}", f.offset + 1, f.offset + f.rows.len()),
                        (95, 416, 200, 40),
                        14,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                if f.more {
                    self.text(
                        "\u{e76c}",
                        (302, 416, 64, 40),
                        16,
                        0,
                        highlight(Item::Next),
                        DT_CENTER,
                    );
                }
                if f.offset > 0 {
                    self.text(
                        "\u{e76b}",
                        (24, 416, 64, 40),
                        16,
                        0,
                        highlight(Item::Prev),
                        DT_CENTER,
                    );
                }
            }
            Page::Games => {
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 76 + 68 * i as i32;
                    let icon = if games::is_rob_run(g) && !self.rob.is_null() {
                        self.rob
                    } else {
                        self.game_icons.get(i).copied().unwrap_or(null_mut())
                    };
                    self.icon(icon, 40, y + 11, 36, true);
                    let title = games::display_name(g);
                    self.text(&title, (88, y + 7, 228, 24), 15, 600, TEXT, DT_LEFT);
                    self.text(
                        games::profile_hint(g),
                        (88, y + 30, 232, 20),
                        12,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                }
                self.text(
                    "Выбрать другую игру",
                    (88, 461, 256, 24),
                    15,
                    600,
                    TEXT,
                    DT_LEFT,
                );
                self.text(
                    "Указать любой .exe на компьютере",
                    (88, 484, 256, 20),
                    12,
                    400,
                    MUTE,
                    DT_LEFT,
                );
            }
            Page::Servers => {
                self.text("\u{e945}", (40, 87, 36, 36), 17, 0, MINT, DT_CENTER);
                self.text(
                    "Авто (быстрейший)",
                    (86, 83, 228, 24),
                    15,
                    600,
                    TEXT,
                    DT_LEFT,
                );
                self.text(
                    "Выбирает сервер с лучшим пингом",
                    (86, 106, 232, 20),
                    12,
                    400,
                    MUTE,
                    DT_LEFT,
                );
                for (i, srv) in v.servers.iter().take(4).enumerate() {
                    let y = 144 + 68 * i as i32;
                    let selected = v.selected_server.eq_ignore_ascii_case(&srv.id);
                    let left_w = if selected { 148 } else { 174 };
                    self.text(&srv.name, (86, y + 8, left_w, 24), 15, 600, TEXT, DT_LEFT);
                    let kind = if srv.cloak_psk.is_some() {
                        "Анти-DPI"
                    } else {
                        "Игровой"
                    };
                    self.text(
                        &format!("{}  ·  {kind}", srv.city),
                        (86, y + 31, left_w, 20),
                        12,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                    if let Some(Some(ms)) = v.server_pings.get(i) {
                        let (ptxt, pcol) = match *ms {
                            0 => ("…".into(), MUTE),
                            u64::MAX => ("Нет отв.".into(), CORAL),
                            n if n <= 65 => (format!("{n} мс"), MINT),
                            n => (format!("{n} мс"), GOLD),
                        };
                        let rx = if selected { 240 } else { 266 };
                        self.text(&ptxt, (rx, y + 17, 78, 24), 14, 600, pcol, DT_RIGHT);
                    }
                }
                if v.is_admin {
                    self.text(
                        "Добавить свой сервер",
                        (86, 461, 256, 24),
                        15,
                        600,
                        TEXT,
                        DT_LEFT,
                    );
                    self.text(
                        "Откроет servers.conf в Блокноте",
                        (86, 484, 256, 20),
                        12,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                }
            }
            Page::Settings => {
                for (i, s) in [
                    "Пинг на главном экране",
                    "В трей при подключении",
                    "Автоподключение при игре",
                    "Отключать после игры",
                    "Только Европа (ROB RUN)",
                    "Маскировка (анти-DPI)",
                    "Анти-потери (страховка)",
                ]
                .iter()
                .enumerate()
                {
                    self.text(s, (44, 63 + 34 * i as i32, 256, 32), 14, 500, TEXT, DT_LEFT);
                }
                let srv = v.chosen_server();
                let mut srv_label = if v.selected_server == "auto" && v.mode != Mode::Running {
                    format!("Авто · {}", srv.name)
                } else {
                    srv.name.clone()
                };
                if v.prefs & 8 != 0 {
                    srv_label.push_str(" · EU");
                }
                if v.redundant || (v.mode != Mode::Running && v.prefs & 64 != 0) {
                    srv_label.push_str(" · ×2");
                } else if v.cloaked || (v.mode != Mode::Running && v.prefs & 16 != 0) {
                    srv_label.push_str(" · DPI");
                }
                self.text(&srv_label, (75, 309, 174, 38), 13, 600, TEXT, DT_LEFT);
                if v.can_select() {
                    self.text("Выбрать", (254, 309, 80, 38), 13, 500, MUTE, DT_RIGHT);
                } else {
                    let (latency, lat_color) = match v.ping {
                        0 => ("—".into(), MINT),
                        u64::MAX => ("Нет ответа".into(), GOLD),
                        n if v.loss_pct > 0 => (format!("{n} мс · {}%", v.loss_pct), GOLD),
                        n => (format!("{n} мс · ±{}", v.jitter), MINT),
                    };
                    self.text(&latency, (254, 309, 92, 38), 13, 600, lat_color, DT_RIGHT);
                }
                if v.history_len == 0 {
                    self.text(
                        "График пинга за 60 с появится в игре",
                        (44, 358, 302, 40),
                        13,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                } else {
                    let slice = &v.history[..v.history_len.min(30)];
                    let mut min_ms = u16::MAX;
                    let mut max_ms = 0u16;
                    let mut lost_cnt = 0usize;
                    for &s in slice {
                        if s == 0 {
                            lost_cnt += 1;
                        } else {
                            min_ms = min_ms.min(s);
                            max_ms = max_ms.max(s);
                        }
                    }
                    let range = if max_ms > 0 {
                        format!("{min_ms}–{max_ms} мс")
                    } else {
                        "—".into()
                    };
                    self.text(&range, (270, 357, 76, 20), 12, 600, TEXT, DT_RIGHT);
                    let loss_pct = (lost_cnt * 100 + slice.len() / 2) / slice.len();
                    self.text(
                        &format!("пот. {loss_pct}%"),
                        (270, 381, 76, 20),
                        12,
                        500,
                        if lost_cnt > 0 { GOLD } else { MUTE },
                        DT_RIGHT,
                    );
                }
                self.text("Пинг до Европы", (44, 410, 120, 38), 14, 500, TEXT, DT_LEFT);
                let bench_disp: String;
                let (bench_str, bench_col) = if v.bench_text.is_empty() {
                    ("Сравнить  ›", MINT)
                } else if v.bench_busy
                    || v.bench_text.contains("Нет")
                    || v.bench_text.contains("Ошибка")
                {
                    (v.bench_text.as_str(), GOLD)
                } else {
                    bench_disp = format!("{}  ↻", v.bench_text);
                    (bench_disp.as_str(), MINT)
                };
                self.text(bench_str, (170, 410, 176, 38), 13, 600, bench_col, DT_RIGHT);
                if v.lost > 0 {
                    self.text(
                        &format!("Ошибки {} · ↑{} ↓{}", v.lost, v.sent, v.received),
                        (44, 452, 200, 38),
                        13,
                        500,
                        GOLD,
                        DT_LEFT,
                    );
                } else if v.sent > 0 || v.received > 0 {
                    self.text(
                        &format!("↑ {}   ↓ {} пкт", v.sent, v.received),
                        (44, 452, 200, 38),
                        13,
                        500,
                        MUTE,
                        DT_LEFT,
                    );
                } else {
                    self.text("Память", (44, 452, 114, 38), 14, 400, MUTE, DT_LEFT);
                }
                self.text(&v.ram, (252, 452, 94, 38), 14, 500, TEXT, DT_RIGHT);

                // Bottom utility pills
                self.text(
                    "Диагностика (копир.)",
                    (28, 500, 182, 34),
                    12,
                    500,
                    if v.hot == Item::CopyDiag || v.focus == Item::CopyDiag {
                        MINT
                    } else {
                        TEXT
                    },
                    DT_CENTER,
                );
                if v.profile_code == "OWNER-LAPTOP" {
                    let tag = format!("v{}  ·  ∞", env!("CARGO_PKG_VERSION"));
                    self.text(&tag, (226, 500, 136, 34), 12, 500, MUTE, DT_CENTER);
                } else if !v.can_select() {
                    let term = if v.days_left < 0 {
                        "Ключ  ·  ∞".into()
                    } else {
                        format!("Ключ  ·  {} дн.", v.days_left)
                    };
                    self.text(&term, (226, 500, 136, 34), 12, 500, MUTE, DT_CENTER);
                } else {
                    self.text(
                        "Сменить ключ",
                        (226, 500, 136, 34),
                        12,
                        500,
                        if v.hot == Item::ChangeKey || v.focus == Item::ChangeKey {
                            GOLD
                        } else {
                            MUTE
                        },
                        DT_CENTER,
                    );
                }
            }
            Page::Admin => {
                // Stats summary
                if let Some(d) = &v.admin_data {
                    let stats = format!(
                        "{} Онлайн   ·   {}/{} Друзей   ·   {} Новых",
                        d.online, d.active, d.max_active, d.new_count
                    );
                    self.text(&stats, (54, 64, 300, 44), 13, 600, TEXT, DT_LEFT);
                } else if !v.admin_err.is_empty() {
                    self.text(&v.admin_err, (36, 64, 318, 44), 13, 500, GOLD, DT_CENTER);
                } else {
                    self.text(
                        "Загружаем список с сервера…",
                        (36, 64, 318, 44),
                        13,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }

                // Create invite controls
                let name_focused = v.focus == Item::AdminName;
                if v.admin_name.is_empty() {
                    self.text(
                        "Имя друга (напр. Дима)",
                        (46, 124, 194, 34),
                        13,
                        400,
                        0x5d6e82,
                        DT_LEFT,
                    );
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface().rect(45., 133., 1.8, 16., 0.9, MINT);
                    }
                } else {
                    let tw = self
                        .text(&v.admin_name, (0, 0, 194, 34), 13, 500, TEXT, DT_CALCRECT)
                        .min(190);
                    self.text(&v.admin_name, (46, 124, 194, 34), 13, 500, TEXT, DT_LEFT);
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface()
                            .rect((46 + tw + 2) as f32, 133., 1.8, 16., 0.9, MINT);
                    }
                }
                let ready = !v.admin_name.trim().is_empty();
                self.text(
                    if v.admin_busy { "…" } else { "+ Ключ" },
                    (256, 124, 98, 34),
                    13,
                    600,
                    if v.admin_busy {
                        MINT
                    } else if ready {
                        DARK
                    } else {
                        0x89aba8
                    },
                    DT_CENTER,
                );
                for (days, label, x, w) in [
                    (7u32, "7 дн", 36, 78),
                    (30, "30 дн", 122, 84),
                    (0, "Бессрочно", 214, 140),
                ] {
                    let col = if v.admin_days == days { MINT } else { MUTE };
                    self.text(label, (x, 166, w, 30), 12, 600, col, DT_CENTER);
                }

                // Filter tabs
                let all_n = v.admin_data.as_ref().map(|d| d.keys.len()).unwrap_or(0);
                let on_n = v.admin_data.as_ref().map(|d| d.online).unwrap_or(0);
                let new_n = v.admin_data.as_ref().map(|d| d.new_count).unwrap_or(0);
                for (f, label, x, w) in [
                    (0u8, format!("Все ({all_n})"), 36, 98),
                    (1, format!("Онлайн ({on_n})"), 140, 106),
                    (2, format!("Новые ({new_n})"), 252, 102),
                ] {
                    let col = if v.admin_filter == f { MINT } else { MUTE };
                    self.text(&label, (x, 220, w, 28), 12, 600, col, DT_CENTER);
                }

                // Paginated friend list (4 per page)
                let list = v.admin_filtered_keys();
                let start = v.admin_page * 4;
                if list.is_empty() && v.admin_data.is_some() {
                    self.text(
                        "В этом списке пока пусто",
                        (36, 330, 318, 36),
                        14,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                for (i, row) in list.iter().skip(start).take(4).enumerate() {
                    let y = 256 + 58 * i as i32;
                    let name = if row.label.is_empty() {
                        "Без имени"
                    } else {
                        row.label.as_str()
                    };
                    let term = if row.days_left < 0 {
                        "∞".into()
                    } else {
                        format!("{}д", row.days_left)
                    };
                    let badge = if row.online {
                        format!("онлайн · {term}")
                    } else if row.status == "new" {
                        format!("новый · {term}")
                    } else if row.status == "revoked" {
                        "отозван".into()
                    } else if row.status == "expired" {
                        "истёк".into()
                    } else if row.days_left < 0 {
                        "∞".into()
                    } else {
                        format!("{} дн", row.days_left)
                    };
                    let line1 = format!("{name}  ·  {badge}");
                    let line2 = if row.ip.is_empty() {
                        row.code.clone()
                    } else {
                        format!("{}  ·  {}", row.code, row.ip)
                    };
                    let title_col = if row.status == "revoked" || row.status == "expired" {
                        MUTE
                    } else {
                        TEXT
                    };
                    let confirming = v.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    let btns = admin_row_buttons(row, i);
                    let right_edge = if confirming {
                        220
                    } else {
                        btns.first().map(|(_, bx, _)| bx - 6).unwrap_or(348)
                    };
                    let text_w = (right_edge - 54).max(120);
                    self.text(&line1, (54, y + 6, text_w, 20), 13, 600, title_col, DT_LEFT);
                    self.text(&line2, (54, y + 27, text_w, 18), 11, 400, MUTE, DT_LEFT);

                    if confirming {
                        let prompt = match &v.admin_confirm {
                            Some(AdminPendingConfirm::Reset(_)) => "Сбросить ПК?",
                            _ => "Отозвать?",
                        };
                        self.text(prompt, (224, y + 11, 96, 30), 11, 600, TEXT, DT_CENTER);
                        self.text("×", (324, y + 11, 32, 30), 15, 600, TEXT, DT_CENTER);
                    } else {
                        for (item, bx, bw) in btns {
                            let hot = v.hot == item || v.focus == item;
                            match item {
                                Item::AdminCopy(_) => {
                                    self.text(
                                        "\u{e8c8}",
                                        (bx, y + 11, bw, 30),
                                        13,
                                        0,
                                        if hot { MINT } else { TEXT },
                                        DT_CENTER,
                                    );
                                }
                                Item::AdminExtend(_) => {
                                    self.text(
                                        "+30",
                                        (bx, y + 11, bw, 30),
                                        11,
                                        600,
                                        if hot { MINT } else { TEXT },
                                        DT_CENTER,
                                    );
                                }
                                Item::AdminReset(_) => {
                                    self.text(
                                        "\u{e770}",
                                        (bx, y + 11, bw, 30),
                                        12,
                                        0,
                                        if hot { GOLD } else { MUTE },
                                        DT_CENTER,
                                    );
                                }
                                Item::AdminRevoke(_) => {
                                    self.text(
                                        "\u{e711}",
                                        (bx, y + 11, bw, 30),
                                        11,
                                        0,
                                        if hot { TEXT } else { CORAL },
                                        DT_CENTER,
                                    );
                                }
                                _ => (),
                            }
                        }
                    }
                }

                // Pagination footer
                if list.len() > 4 {
                    if v.admin_page > 0 {
                        self.text("‹ Назад", (24, 506, 72, 30), 12, 500, TEXT, DT_CENTER);
                    }
                    let end = (start + 4).min(list.len());
                    self.text(
                        &format!("{}–{} из {}", start + 1, end, list.len()),
                        (100, 506, 190, 30),
                        12,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                    if end < list.len() {
                        self.text("Далее ›", (294, 506, 72, 30), 12, 500, TEXT, DT_CENTER);
                    }
                }
            }
        }

        // Floating in-window mini-toast drawn LAST (TRUE top Z-layer, snapped cleanly to page slots!)
        if !v.anim.inline_toast.is_empty() {
            let border = if v.anim.inline_toast_warn { GOLD } else { MINT };
            let fill = if v.anim.inline_toast_warn {
                0x2c2017
            } else {
                0x10282c
            };
            let (tx, ty, tw, th, tr) = match v.page {
                Page::Admin => (24., 64., 342., 44., 17.),
                Page::Settings => (24., 500., 342., 34., 11.),
                _ => (28., 56., 334., 30., 15.),
            };
            {
                let mut surf = self.surface();
                surf.rect(tx, ty, tw, th, tr, border);
                surf.rect(tx + 1., ty + 1., tw - 2., th - 2., (tr - 1.).max(1.), fill);
            }
            self.text(
                &v.anim.inline_toast,
                (tx as i32 + 10, ty as i32, tw as i32 - 20, th as i32),
                12,
                600,
                border,
                DT_CENTER,
            );
        }
    }
    pub fn blit(&mut self, dc: HDC, v: &View) {
        self.draw(v);
        unsafe {
            BitBlt(dc, 0, 0, self.width, self.height, self.dc, 0, 0, SRCCOPY);
        }
    }
}

#[cfg(test)]
fn preview(canvas: &mut Canvas, label: &str, dpi: u32) {
    let Some(dir) = env::var_os("ROBROUTE_PREVIEW") else {
        return;
    };
    let (w, h) = (canvas.width, canvas.height);
    let n = 4 * w * h;
    let mut image = b"BM".to_vec();
    for i in [54 + n, 0, 54, 40, w, -h, 0x00200001, 0, n, 0, 0, 0, 0] {
        image.extend(i.to_le_bytes());
    }
    for pixel in canvas.surface().px.iter() {
        image.extend((pixel | 0xff000000).to_le_bytes());
    }
    std::fs::write(PathBuf::from(dir).join(format!("{label}-{dpi}.bmp")), image).unwrap();
}

#[test]
fn native_frames_and_controls() {
    for dpi in [96, 120, 144, 192] {
        let mut v = View::new(GAME.into());
        v.is_admin = true;
        v.profile_code = "OWNER-LAPTOP".into();
        let mut c = Canvas::new(dpi, &v).unwrap();
        assert!(!c.logo.is_null());
        if Path::new(STEAM_ICON).is_file() {
            assert!(!c.rob.is_null())
        }
        assert_eq!(
            v.hit(c.logical(c.px(195)), c.logical(c.px(228))),
            Item::Power
        );
        assert_eq!(v.hit(195, 477), Item::Game);
        c.draw(&v);
        preview(&mut c, "idle", dpi);
        let center = (c.px(238) * c.width + c.px(195)) as usize;
        let off = c.surface().px[center];
        v.mode = Mode::WaitingVpn;
        v.status = "Отключи другой VPN — жду…".into();
        c.draw(&v);
        preview(&mut c, "guard", dpi);
        v.mode = Mode::Running;
        v.anim.power_t = 1.0;
        v.sent = 1247;
        v.received = 983;
        v.ping = 41;
        v.jitter = 1;
        v.cloaked = true;
        v.redundant = true;
        v.prefs |= 8 | 16 | 32 | 64;
        v.anim = Anim::new(v.prefs);
        v.anim.power_t = 1.0;
        let sample = [
            41, 42, 40, 41, 43, 41, 42, 44, 41, 0, 42, 41, 40, 42, 43, 41, 41, 42, 40, 41, 42, 41,
            43, 41,
        ];
        v.history[..sample.len()].copy_from_slice(&sample);
        v.history_len = sample.len();
        v.bench_text = "Прямо 53 · VPS 47 мс".into();
        v.update_status();
        assert_eq!(v.hit(195, 477), Item::None);
        assert_eq!(v.hit(195, 228), Item::Power);
        c.draw(&v);
        assert_ne!(c.surface().px[center], off);
        preview(&mut c, "active", dpi);
        v.ram = format!("{:.1} МБ", memory());
        v.page(Page::Settings);
        c.draw(&v);
        preview(&mut c, "settings", dpi);
        v.idle();
        v.anim.power_t = 0.0;
        v.page(Page::Servers);
        if let Some(p) = v.server_pings.first_mut() {
            *p = Some(41);
        }
        c.draw(&v);
        preview(&mut c, "servers", dpi);
        v.page(Page::Games);
        c.draw(&v);
        preview(&mut c, "games", dpi);
        v.page(Page::Activate);
        v.code_input = "ROB-7X9K-M2Q4".into();
        c.draw(&v);
        preview(&mut c, "activate", dpi);
        v.page(Page::Admin);
        v.admin_data = Some(profile::AdminOverview {
            online: 2,
            active: 4,
            max_active: 50,
            new_count: 1,
            keys: vec![
                profile::AdminKeyRow {
                    code: "ROB-7X9K-M2Q4".into(),
                    label: "Дима".into(),
                    status: "active".into(),
                    ip: "10.77.246.3".into(),
                    days_left: 28,
                    online: true,
                    ago: 14,
                },
                profile::AdminKeyRow {
                    code: "ROB-9P2W-L5T8".into(),
                    label: "Саня".into(),
                    status: "active".into(),
                    ip: "10.77.246.4".into(),
                    days_left: -1,
                    online: true,
                    ago: 42,
                },
                profile::AdminKeyRow {
                    code: "ROB-4K8N-R3V2".into(),
                    label: "Макс".into(),
                    status: "new".into(),
                    ip: String::new(),
                    days_left: -1,
                    online: false,
                    ago: -1,
                },
                profile::AdminKeyRow {
                    code: "ROB-2F6H-Q9D5".into(),
                    label: "Антон".into(),
                    status: "active".into(),
                    ip: "10.77.246.5".into(),
                    days_left: 5,
                    online: false,
                    ago: 7200,
                },
            ],
        });
        c.draw(&v);
        preview(&mut c, "admin", dpi);
        v.page(Page::Home);
        v.update = Some(updater::ReleaseInfo {
            version: "1.1.1".into(),
            sha256: "0".repeat(64),
            size: 1_200_000,
            notes: "Улучшения".into(),
            sig: String::new(),
        });
        c.draw(&v);
        preview(&mut c, "update", dpi);
        c.trim_cache();
        assert!(c.bg_cache.is_empty());
    }
}
