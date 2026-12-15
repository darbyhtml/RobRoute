//! Native Win32 32-bit DIB renderer — Midnight Aurora & Frosted Bento v2.0.
//! Static aurora background cache, HFONT pool, top-lit specular glass cards,
//! smooth gradient-filled area sparkline, custom anti-aliased SDF vector icons,
//! floating bottom dock, and demand-driven 60 FPS micro-animations.
//! All positions are logical pixels at 96 dpi (420 × 610).
use super::*;
use std::{
    collections::HashMap,
    f32::consts::{PI, TAU},
};

const BG_BASE: u32 = 0x090c12;
const TEXT: u32 = 0xf3f7ff;
const MUTE: u32 = 0x8b9bb2;
const SUBTLE: u32 = 0x5c6b82;
const MINT: u32 = 0x52f6c8;
const EMERALD: u32 = 0x29d4a6;
const CYAN: u32 = 0x3ec0ff;
const DARK: u32 = 0x062022;
const GOLD: u32 = 0xffbf69;
const CORAL: u32 = 0xf05b6e;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = (t.clamp(0., 1.) * 256. + 0.5) as u32;
    let c = |mask| ((a & mask) * (256 - t) + (b & mask) * t) >> 8 & mask;
    c(0xff00ff) | c(0xff00)
}
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
fn ease_out(t: f32) -> f32 {
    let u = 1. - t.clamp(0., 1.);
    1. - u * u * u
}
fn colorref(rgb: u32) -> u32 {
    (rgb & 255) << 16 | rgb & 0xff00 | rgb >> 16
}

fn aurora_theme(v: &View) -> u8 {
    if v.page == Page::Activate {
        4
    } else if v.mode == Mode::Error {
        3
    } else if matches!(
        v.mode,
        Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
    ) || (v.mode == Mode::Running && v.ping == u64::MAX)
    {
        2
    } else if v.mode == Mode::Running {
        1
    } else {
        0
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
    /// Frosted Bento glass card with directional top-lit specular border, vertical gradient fill,
    /// and optional luminous top-center flare beam (Midnight Aurora signature).
    #[allow(clippy::too_many_arguments)]
    fn glass_card(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill_top: u32,
        fill_bot: u32,
        border_top: u32,
        border_bot: u32,
        flare: Option<(u32, f32)>,
    ) {
        if w <= 2. || h <= 2. {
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
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5 - r;
        let hh = h * 0.5 - r;
        let inv_h = 1.0 / h.max(1.0);
        let in_y0 = ((y + r.max(2.5)) * s).ceil() as i32 + 1;
        let in_y1 = (((y + h - r.max(2.5)) * s).floor() as i32 - 1).min(bottom);
        let in_x0 = ((x + 2.5) * s).ceil() as i32 + 1;
        let in_x1 = (((x + w - 2.5) * s).floor() as i32 - 1).min(right);
        let can_fast = flare.is_none() && in_y0 < in_y1 && in_x0 < in_x1;
        let flare_spread = (w * 0.28).max(26.);

        for py in top..bottom {
            let row = (py * self.width) as usize;
            let v = (py as f32 + 0.5) / s;
            let ty = ((v - y) * inv_h).clamp(0., 1.);
            let fill_row = mix(fill_top, fill_bot, ty);
            let border_row = mix(border_top, border_bot, ty.powf(0.75));
            let dy = (v - cy).abs() - hh;

            if can_fast && py >= in_y0 && py < in_y1 {
                for px_x in left..in_x0 {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = dx.max(dy);
                    let outer = ((r - d) * s + 0.5).clamp(0., 1.);
                    if outer <= 0. {
                        continue;
                    }
                    let inner = ((r - 1.08 - d) * s + 0.5).clamp(0., 1.);
                    let col = mix(border_row, fill_row, inner);
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], col, outer);
                }
                self.px[row + in_x0 as usize..row + in_x1 as usize].fill(fill_row);
                for px_x in in_x1..right {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = dx.max(dy);
                    let outer = ((r - d) * s + 0.5).clamp(0., 1.);
                    if outer <= 0. {
                        continue;
                    }
                    let inner = ((r - 1.08 - d) * s + 0.5).clamp(0., 1.);
                    let col = mix(border_row, fill_row, inner);
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], col, outer);
                }
            } else {
                let top_dist = (v - y).max(0.);
                let wash_y = if flare.is_some() && top_dist < 56. {
                    let k = 1. - top_dist / 56.;
                    k * k * k
                } else {
                    0.
                };
                for px_x in left..right {
                    let u = (px_x as f32 + 0.5) / s;
                    let dx = (u - cx).abs() - hw;
                    let d = if dx > 0. && dy > 0. {
                        (dx * dx + dy * dy).sqrt()
                    } else {
                        dx.max(dy)
                    };
                    let outer = ((r - d) * s + 0.5).clamp(0., 1.);
                    if outer <= 0. {
                        continue;
                    }
                    let inner = ((r - 1.08 - d) * s + 0.5).clamp(0., 1.);
                    let mut bc = border_row;
                    let mut fc = fill_row;
                    if let Some((fl_col, fl_str)) = flare
                        && (wash_y > 0. || top_dist < 2.4)
                    {
                        let fx = (u - cx) / flare_spread;
                        let horiz = (-fx * fx).exp();
                        if top_dist < 2.6 {
                            let edge_f = (1. - top_dist / 2.6).max(0.) * horiz;
                            bc = mix(bc, fl_col, (edge_f * fl_str).min(0.95));
                        }
                        if wash_y > 0. {
                            fc = mix(fc, fl_col, (wash_y * horiz * fl_str * 0.24).min(0.32));
                        }
                    }
                    let col = mix(bc, fc, inner);
                    let idx = row + px_x as usize;
                    self.px[idx] = mix(self.px[idx], col, outer);
                }
            }
        }
    }
    /// Standard frosted card helper with hover / focus / active emerald state.
    fn bento(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, hot: bool, focus: bool, lit: bool) {
        let (ft, fb, bt, bb, flare) = if lit {
            (
                if hot { 0x163130 } else { 0x122627 },
                if hot { 0x102124 } else { 0x0d191d },
                if focus {
                    MINT
                } else if hot {
                    0x5ffad0
                } else {
                    0x38cfa7
                },
                0x173a37,
                Some((MINT, if hot { 0.85 } else { 0.58 })),
            )
        } else {
            (
                if hot { 0x1a2232 } else { 0x141a26 },
                if hot { 0x131925 } else { 0x0f141d },
                if focus {
                    MINT
                } else if hot {
                    0x435670
                } else {
                    0x283245
                },
                if focus { 0x26826c } else { 0x161c28 },
                if hot { Some((0x7ea2d0, 0.35)) } else { None },
            )
        };
        self.glass_card(x, y, w, h, r, ft, fb, bt, bb, flare);
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: u32) {
        self.rect(x - r, y - r, 2. * r, 2. * r, r, c)
    }
    fn glow_dot(&mut self, cx: f32, cy: f32, r: f32, glow_r: f32, c: u32, strength: f32) {
        let s = self.s;
        self.shade(
            (cx - glow_r, cy - glow_r, cx + glow_r, cy + glow_r),
            |u, v, p| {
                let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                let g = (1. - d / glow_r).max(0.);
                let mut out = mix(p, c, g * g * strength);
                out = mix(out, c, (r - d) * s + 0.5);
                out
            },
        );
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
    fn ring_circle(&mut self, cx: f32, cy: f32, r: f32, stroke: f32, c: u32) {
        let s = self.s;
        let pad = r + stroke + 1.5;
        self.shade((cx - pad, cy - pad, cx + pad, cy + pad), |u, v, p| {
            let d = (((u - cx).powi(2) + (v - cy).powi(2)).sqrt() - r).abs();
            mix(p, c, (stroke * 0.5 - d) * s + 0.5)
        });
    }
    fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, stroke: f32, c: u32) {
        let s = self.s;
        let r = r.min(w * 0.5).min(h * 0.5);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5 - r;
        let hh = h * 0.5 - r;
        let half = stroke * 0.5;
        self.shade(
            (x - half - 1., y - half - 1., x + w + half + 1., y + h + half + 1.),
            |u, v, p| {
                let dx = (u - cx).abs() - hw;
                let dy = (v - cy).abs() - hh;
                let d = if dx > 0. && dy > 0. {
                    (dx * dx + dy * dy).sqrt()
                } else {
                    dx.max(dy)
                } - r;
                mix(p, c, (half - d.abs()) * s + 0.5)
            },
        );
    }

    // -------------------------------------------------------------------------
    // Crisp Custom Anti-Aliased SDF Vector Icons (100% OS-independent!)
    // -------------------------------------------------------------------------
    fn ic_home(&mut self, cx: f32, cy: f32, filled: bool, c: u32) {
        if filled {
            let s = self.s;
            self.shade((cx - 10., cy - 10., cx + 10., cy + 10.), |u, v, p| {
                let lx = (u - cx).abs();
                let ly = v - cy;
                // Pitched roof + body with small door cutout
                let in_roof = ly >= -7.5 && ly <= -0.2 && lx <= (ly + 7.8) * 1.15;
                let in_body = ly >= -1.0 && ly <= 7.0 && lx <= 6.2;
                let in_door = ly >= 2.2 && ly <= 7.2 && lx <= 2.1;
                if (in_roof || in_body) && !in_door {
                    // Soft AA edge on outer bounds
                    let d_roof = (lx - (ly + 7.8) * 1.15).max(-7.5 - ly);
                    let d_body = (lx - 6.2).max(ly - 7.0);
                    let cov = if in_roof && ly < -0.6 {
                        (-d_roof * s + 0.5).clamp(0., 1.)
                    } else {
                        (-d_body * s + 0.5).clamp(0., 1.)
                    };
                    mix(p, c, cov.max(0.85))
                } else {
                    p
                }
            });
            // Crisp outline roof peak for silky anti-aliasing
            self.line((cx - 7.8, cy - 0.6), (cx, cy - 7.5), 1.6, c);
            self.line((cx, cy - 7.5), (cx + 7.8, cy - 0.6), 1.6, c);
        } else {
            self.line((cx - 7.6, cy - 0.5), (cx, cy - 7.2), 1.55, c);
            self.line((cx, cy - 7.2), (cx + 7.6, cy - 0.5), 1.55, c);
            self.line((cx - 5.8, cy - 1.4), (cx - 5.8, cy + 6.5), 1.5, c);
            self.line((cx + 5.8, cy - 1.4), (cx + 5.8, cy + 6.5), 1.5, c);
            self.line((cx - 5.8, cy + 6.5), (cx + 5.8, cy + 6.5), 1.5, c);
            self.line((cx - 2.0, cy + 6.5), (cx - 2.0, cy + 2.5), 1.4, c);
            self.line((cx + 2.0, cy + 6.5), (cx + 2.0, cy + 2.5), 1.4, c);
            self.line((cx - 2.0, cy + 2.5), (cx + 2.0, cy + 2.5), 1.4, c);
        }
    }
    fn ic_gamepad(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 8.5, cy - 5.2, 17., 10.6, 5.0, 1.5, c);
        // Mini D-pad on left
        self.line((cx - 5.6, cy + 0.1), (cx - 2.4, cy + 0.1), 1.35, c);
        self.line((cx - 4.0, cy - 1.5), (cx - 4.0, cy + 1.7), 1.35, c);
        // Twin action dots on right
        self.dot(cx + 3.2, cy - 1.1, 1.05, c);
        self.dot(cx + 5.2, cy + 1.1, 1.05, c);
    }
    fn ic_server(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.5, cy - 6.8, 15., 5.8, 2.0, 1.4, c);
        self.stroke_rect(cx - 7.5, cy + 1.0, 15., 5.8, 2.0, 1.4, c);
        self.dot(cx - 4.3, cy - 3.9, 1.0, c);
        self.dot(cx - 4.3, cy + 3.9, 1.0, c);
        self.line((cx - 1.0, cy - 3.9), (cx + 4.4, cy - 3.9), 1.25, c);
        self.line((cx - 1.0, cy + 3.9), (cx + 4.4, cy + 3.9), 1.25, c);
    }
    fn ic_gear(&mut self, cx: f32, cy: f32, c: u32) {
        self.ring_circle(cx, cy, 4.9, 1.45, c);
        self.ring_circle(cx, cy, 2.0, 1.3, c);
        for i in 0..8 {
            let ang = i as f32 * TAU / 8.;
            let (sn, cs) = ang.sin_cos();
            self.line(
                (cx + 5.6 * cs, cy + 5.6 * sn),
                (cx + 7.5 * cs, cy + 7.5 * sn),
                1.75,
                c,
            );
        }
    }
    fn ic_users(&mut self, cx: f32, cy: f32, c: u32) {
        // Primary user (left-center)
        self.ring_circle(cx - 2.3, cy - 3.4, 2.7, 1.45, c);
        let s = self.s;
        self.shade((cx - 9., cy - 1., cx + 9., cy + 9.), |u, v, p| {
            let mut out = p;
            // Primary shoulder arc
            let d1 = (((u - (cx - 2.3)) / 5.4).powi(2) + ((v - (cy + 6.4)) / 4.2).powi(2)).sqrt();
            if v <= cy + 6.6 {
                let err = (d1 - 1.0).abs() * 4.6;
                out = mix(out, c, (0.78 - err) * s + 0.5);
            }
            // Secondary shoulder arc (right)
            let d2 = (((u - (cx + 4.4)) / 4.0).powi(2) + ((v - (cy + 6.4)) / 3.4).powi(2)).sqrt();
            if v <= cy + 6.6 && u >= cx + 2.4 {
                let err = (d2 - 1.0).abs() * 3.7;
                out = mix(out, c, (0.72 - err) * s + 0.5);
            }
            out
        });
        // Secondary head
        self.ring_circle(cx + 4.4, cy - 2.6, 2.1, 1.35, c);
    }
    fn ic_shield(&mut self, cx: f32, cy: f32, c: u32) {
        let top_y = cy - 8.2;
        let mid_y = cy - 5.2;
        let bot_y = cy + 8.5;
        let hw = 7.4;
        self.line((cx, top_y), (cx - hw, mid_y), 1.65, c);
        self.line((cx, top_y), (cx + hw, mid_y), 1.65, c);
        self.line((cx - hw, mid_y), (cx - hw, cy + 0.6), 1.65, c);
        self.line((cx + hw, mid_y), (cx + hw, cy + 0.6), 1.65, c);
        self.line((cx - hw, cy + 0.6), (cx - 4.4, cy + 5.6), 1.65, c);
        self.line((cx + hw, cy + 0.6), (cx + 4.4, cy + 5.6), 1.65, c);
        self.line((cx - 4.4, cy + 5.6), (cx, bot_y), 1.65, c);
        self.line((cx + 4.4, cy + 5.6), (cx, bot_y), 1.65, c);
    }
    fn ic_pulse(&mut self, cx: f32, cy: f32, c: u32) {
        let pts = [
            (cx - 9.0, cy + 0.5),
            (cx - 5.0, cy + 0.5),
            (cx - 2.6, cy - 6.6),
            (cx + 1.4, cy + 6.8),
            (cx + 4.4, cy - 1.6),
            (cx + 6.0, cy + 0.5),
            (cx + 9.0, cy + 0.5),
        ];
        for w in pts.windows(2) {
            self.line(w[0], w[1], 1.75, c);
        }
    }
    fn ic_globe(&mut self, cx: f32, cy: f32, c: u32) {
        let r = 7.6;
        self.ring_circle(cx, cy, r, 1.4, c);
        self.line((cx - r + 0.6, cy), (cx + r - 0.6, cy), 1.25, c);
        let s = self.s;
        self.shade((cx - 9., cy - 9., cx + 9., cy + 9.), |u, v, p| {
            let dx = (u - cx) / 3.8;
            let dy = (v - cy) / r;
            let e = (dx * dx + dy * dy).sqrt();
            let err = (e - 1.0).abs() * 4.2;
            let in_c = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() <= r + 0.2;
            if in_c {
                mix(p, c, (0.65 - err) * s + 0.5)
            } else {
                p
            }
        });
    }
    fn ic_power(&mut self, cx: f32, cy: f32, r: f32, stroke: f32, c: u32) {
        let s = self.s;
        let pad = r + stroke + 2.;
        self.shade((cx - pad, cy - pad, cx + pad, cy + pad), |u, v, p| {
            let dx = (u - cx).abs();
            let dy = v - cy;
            // Open gap at top (~64 degrees)
            let d = if dy < 0. && dx < -dy * 0.65 {
                let gx = r * 0.545;
                let gy = -r * 0.838;
                ((dx - gx).powi(2) + (dy - gy).powi(2)).sqrt()
            } else {
                ((dx * dx + dy * dy).sqrt() - r).abs()
            };
            mix(p, c, (stroke * 0.5 - d) * s + 0.5)
        });
        self.line((cx, cy - r - 1.4), (cx, cy - 0.8), stroke, c);
    }
    fn ic_signal(&mut self, x: f32, y: f32, active_bars: u8, active_c: u32) {
        for i in 0..4u8 {
            let bh = 3.5 + i as f32 * 2.4;
            let bx = x + i as f32 * 3.8;
            let col = if i < active_bars { active_c } else { 0x2b3648 };
            self.rect(bx, y + 11. - bh, 2.3, bh, 1.0, col);
        }
    }
    fn ic_bolt(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx + 1.4, cy - 7.5), (cx - 4.0, cy + 0.6), 1.8, c);
        self.line((cx - 4.0, cy + 0.6), (cx + 1.0, cy + 0.6), 1.8, c);
        self.line((cx + 1.0, cy + 0.6), (cx - 1.8, cy + 7.5), 1.8, c);
        self.line((cx + 1.4, cy - 7.5), (cx + 3.6, cy - 0.8), 1.6, c);
        self.line((cx + 3.6, cy - 0.8), (cx - 1.8, cy + 7.5), 1.6, c);
    }
    fn ic_copy(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 4.8, cy - 2.2, 7.6, 8.2, 1.5, 1.3, c);
        self.line((cx - 1.8, cy - 5.0), (cx + 4.8, cy - 5.0), 1.3, c);
        self.line((cx + 4.8, cy - 5.0), (cx + 4.8, cy + 2.8), 1.3, c);
        self.line((cx - 1.8, cy - 5.0), (cx - 1.8, cy - 2.4), 1.3, c);
    }
    fn ic_reset(&mut self, cx: f32, cy: f32, c: u32) {
        let r = 5.2;
        let s = self.s;
        self.shade((cx - 8., cy - 8., cx + 8., cy + 8.), |u, v, p| {
            let dx = u - cx;
            let dy = v - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let rd = (dist - r).abs();
            if rd > 2.0 {
                return p;
            }
            let mut ang = dy.atan2(dx) + 2.3;
            while ang < 0. {
                ang += TAU;
            }
            while ang >= TAU {
                ang -= TAU;
            }
            if ang <= 4.75 {
                mix(p, c, (0.72 - rd) * s + 0.5)
            } else {
                p
            }
        });
        let tip = (cx - 3.6, cy - 3.6);
        self.line(tip, (tip.0 + 3.8, tip.1 + 0.2), 1.3, c);
        self.line(tip, (tip.0 + 0.2, tip.1 + 3.8), 1.3, c);
    }
    fn ic_ban(&mut self, cx: f32, cy: f32, c: u32) {
        self.ring_circle(cx, cy, 5.4, 1.35, c);
        self.line((cx - 3.7, cy - 3.7), (cx + 3.7, cy + 3.7), 1.35, c);
    }
    fn ic_check(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx - 5.0, cy + 0.3), (cx - 1.4, cy + 4.0), 1.9, c);
        self.line((cx - 1.4, cy + 4.0), (cx + 5.6, cy - 3.8), 1.9, c);
    }
    fn ic_chevron(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx - 2.4, cy - 4.4), (cx + 2.2, cy), 1.65, c);
        self.line((cx + 2.2, cy), (cx - 2.4, cy + 4.4), 1.65, c);
    }
    fn ic_folder(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.5, cy - 4.0, 15.0, 10.0, 2.0, 1.4, c);
        self.line((cx - 6.6, cy - 4.0), (cx - 5.0, cy - 6.2), 1.4, c);
        self.line((cx - 5.0, cy - 6.2), (cx - 0.5, cy - 6.2), 1.4, c);
        self.line((cx - 0.5, cy - 6.2), (cx + 1.0, cy - 4.0), 1.4, c);
    }
    fn ic_drive(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.5, cy - 4.5, 15.0, 9.0, 2.2, 1.45, c);
        self.line((cx - 4.5, cy + 1.2), (cx + 1.5, cy + 1.2), 1.3, c);
        self.dot(cx + 4.4, cy + 1.2, 1.1, c);
    }
    fn ic_up(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx, cy - 5.6), (cx, cy + 6.0), 1.7, c);
        self.line((cx - 5.0, cy - 0.6), (cx, cy - 5.6), 1.7, c);
        self.line((cx + 5.0, cy - 0.6), (cx, cy - 5.6), 1.7, c);
    }
    fn ic_lock(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 4.8, cy - 0.6, 9.6, 7.2, 1.8, 1.35, c);
        let s = self.s;
        self.shade((cx - 6., cy - 7., cx + 6., cy + 1.), |u, v, p| {
            if v > cy - 0.6 {
                return p;
            }
            let d = (((u - cx).powi(2) + (v - (cy - 2.6)).powi(2)).sqrt() - 3.0).abs();
            mix(p, c, (0.7 - d) * s + 0.5)
        });
    }
    fn refresh_arc(&mut self, cx: f32, cy: f32, spin: f32, spinning: bool, c: u32) {
        let base_ang = if spinning { spin * TAU } else { -0.55 };
        let span = if spinning { 4.4 } else { 4.75 };
        let r = 6.6;
        let s = self.s;
        self.shade((cx - 11., cy - 11., cx + 11., cy + 11.), |u, v, p| {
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
                mix(p, c, ((0.88 - ring_d) * s + 0.5).clamp(0., 1.) * fade)
            } else {
                p
            }
        });
        let tip_ang = base_ang + span;
        let (sn, cs) = tip_ang.sin_cos();
        let tip = (cx + r * cs, cy + r * sn);
        let back1 = (
            tip.0 + 3.5 * (tip_ang - 2.15).cos(),
            tip.1 + 3.5 * (tip_ang - 2.15).sin(),
        );
        let back2 = (
            tip.0 + 3.5 * (tip_ang - 0.95).cos(),
            tip.1 + 3.5 * (tip_ang - 0.95).sin(),
        );
        self.line(tip, back1, 1.45, c);
        self.line(tip, back2, 1.45, c);
    }

    // -------------------------------------------------------------------------
    // Midnight Aurora Static Background (cached per aurora theme!)
    // -------------------------------------------------------------------------
    fn draw_background_only(&mut self, aurora: u8) {
        let (left_c, right_c, peak_a) = match aurora {
            1 => (CYAN, MINT, 0.36),        // Active connected — lush cyan-emerald aurora
            2 => (0xffa94d, GOLD, 0.30),    // Busy / Guard — warm amber aurora
            3 => (0xd64860, CORAL, 0.28),   // Error — soft coral aurora
            4 => (CYAN, MINT, 0.24),        // Activate screen
            _ => (0x2ba4e8, 0x3ee6ba, 0.22), // Idle — cool refined aurora
        };
        let w = WIDTH as f32;
        let h = HEIGHT as f32;
        self.shade((0., 0., w, h), |x, y, _| {
            // Subtle deep obsidian radial base
            let vx = (x - w * 0.5) / 280.;
            let vy = (y - 160.) / 420.;
            let mut p = mix(BG_BASE, 0x0e131e, (1. - (vx * vx + vy * vy) * 0.6).max(0.));

            // Top aurora ribbon centered at y = 54 (exact Concept 2 signature!)
            if aurora == 4 {
                let d = ((x - 210.).powi(2) + (y - 122.).powi(2)).sqrt();
                let g = (1. - d / 115.).max(0.);
                p = mix(p, mix(left_c, right_c, (x - 100.) / 220.), g * g * 0.22);
            }
            let dy = y - 54.;
            if dy > -36. && dy < 140. {
                let spread_y = if dy < 0. { 18. } else { 62. };
                let fy = (-((dy / spread_y).powi(2))).exp();
                let fx = (-(((x - 210.) / 128.).powi(2))).exp();
                let tint = mix(left_c, right_c, ((x - 100.) / 220.).clamp(0., 1.));
                p = mix(p, tint, fy * fx * peak_a);
            }
            // Crisp 1px illuminated header divider at y = 54
            let line_d = (y - 54.).abs();
            if line_d < 1.1 {
                let fx = (-(((x - 210.) / 108.).powi(2))).exp();
                let tint = mix(left_c, right_c, ((x - 110.) / 200.).clamp(0., 1.));
                let col = mix(0x161d2a, mix(tint, 0xe8fff8, 0.35), fx * (0.55 + peak_a));
                p = mix(p, col, (1.0 - line_d).clamp(0., 1.));
            }
            p
        });
        // Crisp 1px outer frame border so window pops cleanly against any dark desktop
        self.stroke_rect(0.5, 0.5, w - 1., h - 1., 10., 1.0, 0x1c2434);
    }

    // -------------------------------------------------------------------------
    // Hero Illuminated Pill Power Switch (exact Concept 2 right-hero switch!)
    // -------------------------------------------------------------------------
    fn power_pill(&mut self, v: &View) {
        let pt = smoothstep(v.anim.power_t);
        let warn_live = v.mode == Mode::Running && v.ping == u64::MAX;
        let busy = matches!(
            v.mode,
            Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
        );
        let hot = v.hot == Item::Power || v.focus == Item::Power;
        let pressed = v.hot == Item::Power && v.down == Item::Power;

        let (x, y, w, h) = (298.0f32, 98.0f32, 88.0f32, 46.0f32);
        let track_fill = if warn_live {
            0x2d2316
        } else {
            mix(if hot { 0x182334 } else { 0x121a28 }, 0x133834, pt)
        };
        let track_border = if busy || warn_live {
            GOLD
        } else if v.focus == Item::Power {
            TEXT
        } else {
            mix(if hot { 0x455d7a } else { 0x2a374c }, 0x46ebb9, pt)
        };
        // Track capsule
        self.rect(x, y, w, h, 23., track_border);
        self.rect(x + 1.2, y + 1.2, w - 2.4, h - 2.4, 21.8, track_fill);

        // Knob center slides cleanly from left (off) to right (on)
        let kx = x + 23.0 + 42.0 * pt;
        let ky = y + 23.0;
        let kr = if pressed { 16.6 } else { 18.0 };

        // Subtle connect shockwave ripple expanding from knob
        if v.anim.ripple_t < 1.0 {
            let rt = ease_out(v.anim.ripple_t);
            let rr = 20. + 28. * rt;
            let ra = (1. - rt).powi(2) * 0.55;
            let s = self.s;
            self.shade((kx - 52., ky - 52., kx + 52., ky + 52.), |u, v, p| {
                let d = ((u - kx).powi(2) + (v - ky).powi(2)).sqrt();
                let cov = ((1.2 - (d - rr).abs()) * s + 0.5).clamp(0., 1.);
                mix(p, 0x7effdc, cov * ra)
            });
        }

        // Soft ambient glow + top-lit sphere knob
        let glow_col = if busy || warn_live {
            GOLD
        } else if v.mode == Mode::Error {
            CORAL
        } else {
            MINT
        };
        let glow_str = if busy {
            0.22 + 0.12 * (v.anim.spin * TAU).sin()
        } else {
            (if hot { 0.14 } else { 0.05 }) + 0.30 * pt
        };
        let s = self.s;
        self.shade((kx - 34., ky - 34., kx + 34., ky + 34.), |u, v, p| {
            let d = ((u - kx).powi(2) + (v - ky).powi(2)).sqrt();
            let g = (1. - (d - kr + 2.).max(0.) / 18.).max(0.);
            let mut out = mix(p, glow_col, g * g * glow_str);
            let t = ((v - (ky - kr)) / (2. * kr)).clamp(0., 1.);
            let off_k = mix(if hot { 0x293b52 } else { 0x202e42 }, 0x141e2d, t);
            let on_k = if warn_live {
                mix(0xffd28a, 0xd89342, t)
            } else {
                mix(0x88ffdc, 0x29dfb4, t)
            };
            let fill = mix(off_k, on_k, pt);
            out = mix(out, fill, (kr - d) * s + 0.5);
            let rim = mix(
                if busy { GOLD } else if hot { MINT } else { 0x45607c },
                if warn_live { 0xffe4b8 } else { 0xc6ffec },
                pt,
            );
            out = mix(out, rim, (0.75 - (d - kr).abs()) * s + 0.5);
            out
        });

        // Orbiting GOLD arc around knob while Checking / Stopping / Reconnecting
        if busy {
            let head = v.anim.spin * TAU;
            let orb_r = kr + 2.8;
            self.shade((kx - 25., ky - 25., kx + 25., ky + 25.), |u, v, p| {
                let dx = u - kx;
                let dy = v - ky;
                let dist = (dx * dx + dy * dy).sqrt();
                let rd = (dist - orb_r).abs();
                if rd > 2.2 {
                    return p;
                }
                let mut ang = dy.atan2(dx) - head;
                while ang < 0. {
                    ang += TAU;
                }
                while ang >= TAU {
                    ang -= TAU;
                }
                if ang <= 2.3 {
                    let fade = (ang / 2.3).powf(1.4);
                    mix(p, GOLD, ((1.0 - rd) * s + 0.5).clamp(0., 1.) * fade)
                } else {
                    p
                }
            });
        }

        let ink = if busy {
            GOLD
        } else {
            mix(if hot { MINT } else { 0x9cb3cc }, DARK, pt)
        };
        self.ic_power(kx, ky + 0.6, 6.8, 2.0, ink);
    }

    // -------------------------------------------------------------------------
    // Modern Animated Glass Pill Toggle (40 × 22)
    // -------------------------------------------------------------------------
    fn toggle_pill(&mut self, x: f32, y: f32, raw_t: f32) {
        let t = smoothstep(raw_t);
        let track = mix(0x232d40, 0x29c99e, t);
        let border = mix(0x34435c, 0x5ffad0, t);
        self.rect(x, y, 40., 22., 11., border);
        self.rect(x + 1., y + 1., 38., 20., 10., track);
        let stretch = 2.6 * (t * PI).sin();
        let kw = 15.2 + stretch;
        let kx = x + 11. + 18. * t;
        let knob_c = mix(0xcbd7e8, 0xf6fffc, t);
        self.rect(kx - kw * 0.5, y + 3.4, kw, 15.2, 7.6, knob_c);
    }

    // -------------------------------------------------------------------------
    // Smooth Gradient-Filled Area Sparkline inside Hero Card
    // -------------------------------------------------------------------------
    fn sparkline(&mut self, v: &View) {
        let (x, y, w, h) = (32.0f32, 178.0f32, 356.0f32, 52.0f32);
        let base_y = y + h - 3.;
        // Subtle horizontal guide hairlines
        for gy in [y + 6., y + 26., base_y] {
            self.rect(x, gy, w, 1., 0., 0x162030);
        }

        if v.history_len == 0 {
            let (wc_l, wc_r) = match v.mode {
                Mode::Error => (0x7a2b38, 0xa83c4e),
                Mode::WaitingVpn | Mode::Checking | Mode::Reconnecting | Mode::Stopping => {
                    (0x8c6328, 0xb88538)
                }
                _ => (0x276a94, 0x2b8575),
            };
            let s = self.s;
            self.shade((x, y + 18., x + w, base_y), |u, py, p| {
                let tx = ((u - x) / w).clamp(0., 1.);
                let cy = base_y - 9. - 3.5 * (tx * 7.5).sin() - 2.0 * (tx * 3.1 + 1.2).cos();
                let line_c = mix(wc_l, wc_r, tx);
                let mut out = p;
                if py >= cy {
                    let frac = 1. - ((py - cy) / (base_y - cy).max(1.)).clamp(0., 1.);
                    out = mix(out, line_c, frac * frac * 0.14);
                }
                let d = (py - cy).abs();
                if d < 1.8 {
                    out = mix(out, line_c, ((0.9 - d) * s + 0.5).clamp(0., 1.) * 0.48);
                }
                out
            });
            return;
        }

        let slice = &v.history[..v.history_len.min(30)];
        let n = slice.len();
        let mut pts = [0f32; 30];
        let mut valid_min = u16::MAX;
        let mut valid_max = 0u16;
        let mut last_valid = 40u16;
        for &val in slice {
            if val > 0 {
                valid_min = valid_min.min(val);
                valid_max = valid_max.max(val);
                last_valid = val;
            }
        }
        if valid_max == 0 {
            valid_min = 20;
            valid_max = 80;
        }
        let lo = valid_min.saturating_sub(4) as f32;
        let hi = (valid_max as f32 + 4.).max(lo + 14.);
        let mut carry = last_valid as f32;
        for (i, &val) in slice.iter().enumerate() {
            if val > 0 {
                carry = val as f32;
            }
            pts[i] = carry;
        }

        let y_of = |val: f32| -> f32 {
            let norm = ((val - lo) / (hi - lo)).clamp(0., 1.);
            base_y - 6. - norm * (h - 15.)
        };

        let s = self.s;
        let x0_px = (x * s).floor() as i32;
        let x1_px = ((x + w) * s).ceil().min(self.width as f32) as i32;
        let y0_px = (y * s).floor() as i32;
        let y1_px = ((base_y + 2.) * s).ceil().min(self.height as f32) as i32;

        for px_x in x0_px.max(0)..x1_px {
            let u = (px_x as f32 + 0.5) / s;
            let tx = ((u - x) / w).clamp(0., 1.);
            let fidx = if n <= 1 {
                0.0
            } else {
                tx * (n - 1) as f32
            };
            let i0 = (fidx.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = fidx - i0 as f32;
            // Smooth cosine interpolation for organic 2026 curve feel
            let st = (1. - (frac * PI).cos()) * 0.5;
            let val = pts[i0] * (1. - st) + pts[i1] * st;
            let cy = y_of(val);
            let col = mix(CYAN, MINT, tx);

            for py in y0_px.max(0)..y1_px {
                let pv = (py as f32 + 0.5) / s;
                let idx = (py * self.width + px_x) as usize;
                let mut out = self.px[idx];
                if pv >= cy && pv <= base_y {
                    let frac_y = 1. - ((pv - cy) / (base_y - cy).max(1.)).clamp(0., 1.);
                    out = mix(out, col, frac_y.powf(1.55) * 0.34);
                }
                let d = (pv - cy).abs();
                if d < 3.6 {
                    let glow = (1. - d / 3.6).max(0.);
                    out = mix(out, col, glow * glow * 0.28);
                }
                if d < 1.6 {
                    let cov = ((1.05 - d) * s + 0.5).clamp(0., 1.);
                    out = mix(out, mix(col, 0xe8fff8, 0.25), cov);
                }
                self.px[idx] = out;
            }
        }

        // Coral ticks for any dropped samples (0)
        if n > 1 {
            for (i, &val) in slice.iter().enumerate() {
                if val == 0 {
                    let sx = x + w * (i as f32 / (n - 1) as f32);
                    self.rect(sx - 1.2, base_y - 11., 2.4, 11., 1.1, CORAL);
                }
            }
        }

        // Glowing live terminal dot on rightmost sample
        let end_y = y_of(pts[n - 1]);
        self.glow_dot(x + w - 1., end_y, 3.0, 9.0, 0x8effdf, 0.55);
    }

    // -------------------------------------------------------------------------
    // Floating Bottom Navigation Dock (y = 534..592)
    // -------------------------------------------------------------------------
    fn draw_dock(&mut self, v: &View) {
        if !v.has_dock() {
            return;
        }
        self.glass_card(
            18.,
            534.,
            384.,
            58.,
            18.,
            0x121824,
            0x0c1019,
            0x273245,
            0x151b26,
            None,
        );
        let n = v.dock_count();
        let slot_w = 372.0 / n as f32;

        // Hover pill behind inactive hovered/focused tab
        for idx in 0..n {
            let item = Item::Dock(idx as u8);
            let active = dock_index_for(v.page) == Some(idx as f32);
            if !active && (v.hot == item || v.focus == item) {
                let hx = 24. + idx as f32 * slot_w + 2.;
                self.rect(
                    hx,
                    539.,
                    slot_w - 4.,
                    48.,
                    13.,
                    if v.focus == item { 0x1c313c } else { 0x182131 },
                );
            }
        }

        // Smoothly sliding active glass capsule
        let pill_x = 24. + v.anim.dock_pos * slot_w + 2.;
        let pill_w = slot_w - 4.;
        self.glass_card(
            pill_x,
            539.,
            pill_w,
            48.,
            13.,
            0x163133,
            0x0f2025,
            0x3fd8b0,
            0x183938,
            Some((MINT, 0.65)),
        );
        // Signature glowing emerald dot at bottom center of active tab
        self.glow_dot(pill_x + pill_w * 0.5, 584.5, 1.6, 5.5, MINT, 0.58);

        // Vector tab icons
        for idx in 0..n {
            let cx = 24. + (idx as f32 + 0.5) * slot_w;
            let cy = 552.5;
            let active = dock_index_for(v.page) == Some(idx as f32);
            let hot = v.hot == Item::Dock(idx as u8) || v.focus == Item::Dock(idx as u8);
            let col = if active {
                MINT
            } else if hot {
                TEXT
            } else {
                MUTE
            };
            match idx {
                0 => self.ic_home(cx, cy, active, col),
                1 => self.ic_gamepad(cx, cy, col),
                2 => self.ic_server(cx, cy, col),
                3 => self.ic_gear(cx, cy, col),
                4 => self.ic_users(cx, cy, col),
                _ => (),
            }
        }
    }

    // -------------------------------------------------------------------------
    // Rounded Anti-Aliased Country Flag (24 × 16)
    // -------------------------------------------------------------------------
    fn flag(&mut self, x: f32, y: f32, code: &str) {
        self.rect(x - 1., y - 1., 26., 18., 4., 0x2c394d);
        let s = self.s;
        let (w, h, r) = (24., 16., 3.0);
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
                    if ly < 5.33 {
                        0xee4e55
                    } else if ly < 10.67 {
                        0xf5f6fa
                    } else {
                        0x3b72f6
                    }
                }
                "DE" => {
                    if ly < 5.33 {
                        0x1c2028
                    } else if ly < 10.67 {
                        0xe03e44
                    } else {
                        0xf5c842
                    }
                }
                "FI" => {
                    if (6.0..10.0).contains(&ly) || (6.5..10.5).contains(&lx) {
                        0x2d68d8
                    } else {
                        0xf5f6fa
                    }
                }
                "SE" => {
                    if (6.4..9.6).contains(&ly) || (6.5..9.5).contains(&lx) {
                        0xf7c93b
                    } else {
                        0x2a69c7
                    }
                }
                "PL" => {
                    if ly < 8.0 { 0xf5f6fa } else { 0xe03e44 }
                }
                "FR" => {
                    if lx < 8.0 {
                        0x3262cf
                    } else if lx < 16.0 {
                        0xf5f6fa
                    } else {
                        0xe8484f
                    }
                }
                "EE" => {
                    if ly < 5.33 {
                        0x3b86e8
                    } else if ly < 10.67 {
                        0x1a1e26
                    } else {
                        0xf5f6fa
                    }
                }
                "LV" => {
                    if (6.2..9.8).contains(&ly) {
                        0xf5f6fa
                    } else {
                        0x9c2c3c
                    }
                }
                "CH" => {
                    if ((10.5..13.5).contains(&lx) && (3.2..12.8).contains(&ly))
                        || ((7.2..16.8).contains(&lx) && (6.5..9.5).contains(&ly))
                    {
                        0xf5f6fa
                    } else {
                        0xe03e44
                    }
                }
                _ => {
                    let cd = ((lx - 12.).powi(2) + (ly - 8.0).powi(2)).sqrt();
                    if cd < 3.2 { MINT } else { 0x2b55a8 }
                }
            };
            mix(p, c, cov)
        });
    }

    fn frame(&mut self, v: &View) {
        // Header chrome buttons (420px wide, header y = 0..54)
        for (item, cx) in [
            (Item::Back, 31.),
            (Item::Refresh, 317.),
            (Item::Minimize, 355.),
            (Item::Close, 391.),
        ] {
            if v.hot == item || v.focus == item {
                self.rect(
                    cx - 16.,
                    11.,
                    32.,
                    32.,
                    9.,
                    if item == Item::Close {
                        0xc43b57
                    } else {
                        0x1d2738
                    },
                );
            }
        }
        // Minimize dash & Close ×
        self.line((349.5, 27.5), (360.5, 27.5), 1.4, MUTE);
        self.line((386., 22.), (396., 32.), 1.45, TEXT);
        self.line((386., 32.), (396., 22.), 1.45, TEXT);

        // Brand badge box (or Back arrow on Page::Files)
        if v.page == Page::Files {
            self.line((24.5, 27.), (37.5, 27.), 1.75, TEXT);
            self.line((24.5, 27.), (30.5, 21.), 1.75, TEXT);
            self.line((24.5, 27.), (30.5, 33.), 1.75, TEXT);
        } else if v.page != Page::Activate {
            self.glass_card(
                18., 12., 30., 30., 9., 0x162233, 0x0e1522, 0x2a3b52, 0x161f2e, None,
            );
        }

        // Refresh arc on Servers & Admin
        if matches!(v.page, Page::Servers | Page::Admin) {
            let busy = if v.page == Page::Servers {
                v.ping_servers_busy
            } else {
                v.admin_busy
            };
            let ref_col = if busy || v.hot == Item::Refresh || v.focus == Item::Refresh {
                MINT
            } else {
                MUTE
            };
            self.refresh_arc(317., 27., v.anim.spin, busy, ref_col);
        }

        match v.page {
            Page::Activate => {
                // Big frosted badge for logo
                self.glass_card(
                    174.,
                    78.,
                    72.,
                    72.,
                    20.,
                    0x142630,
                    0x0d1722,
                    0x389c94,
                    0x192c38,
                    Some((MINT, 0.55)),
                );
                let shake = if v.anim.shake_t < 1.0 {
                    (v.anim.shake_t * 4. * PI).sin() * 6. * (1. - v.anim.shake_t)
                } else {
                    0.
                };
                self.glass_card(
                    24. + shake,
                    224.,
                    372.,
                    178.,
                    18.,
                    0x141b28,
                    0x0e131e,
                    0x2b374d,
                    0x171e2b,
                    Some((CYAN, 0.25)),
                );
                let box_hot = v.hot == Item::CodeBox || v.focus == Item::CodeBox;
                let border_c = if !v.activate_err.is_empty() && !v.activate_busy {
                    GOLD
                } else if box_hot {
                    MINT
                } else {
                    0x2d3c52
                };
                self.rect(38. + shake, 260., 344., 52., 12., border_c);
                self.rect(39.4 + shake, 261.4, 341.2, 49.2, 10.6, 0x0b1018);
                let p_hot =
                    !v.activate_busy && (v.hot == Item::PasteCode || v.focus == Item::PasteCode);
                self.rect(
                    290. + shake,
                    268.,
                    84.,
                    36.,
                    9.,
                    if p_hot { 0x263f52 } else { 0x182334 },
                );
                let ready = v.code_input.len() >= 8;
                let btn_hot = v.hot == Item::ActivateBtn || v.focus == Item::ActivateBtn;
                let (bt, bb) = if v.activate_busy {
                    (0x1e4742, 0x153533)
                } else if !ready {
                    if btn_hot {
                        (0x214946, 0x183836)
                    } else {
                        (0x1a3837, 0x132b2b)
                    }
                } else if btn_hot {
                    (0x88ffe0, 0x4df2c5)
                } else {
                    (0x69fad0, 0x34dfb2)
                };
                self.glass_card(38., 330., 344., 52., 13., bt, bb, bt, bb, None);
            }

            Page::Home => {
                // Header update pill if available
                if v.update.is_some() {
                    let hot = v.hot == Item::UpdateBanner || v.focus == Item::UpdateBanner;
                    let err = !v.update_err.is_empty();
                    let border = if err {
                        GOLD
                    } else if hot {
                        MINT
                    } else {
                        0x2d8a78
                    };
                    let fill = if err {
                        0x2a1f14
                    } else if hot {
                        0x183d3b
                    } else {
                        0x112b2c
                    };
                    self.rect(152., 13., 172., 28., 14., border);
                    self.rect(153., 14., 170., 26., 13., fill);
                }

                // 1) Hero Telemetry + Power Pill + Live Area Sparkline Card (y = 66..244)
                let live = v.mode == Mode::Running && v.ping != u64::MAX;
                let warn = matches!(
                    v.mode,
                    Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
                ) || (v.mode == Mode::Running && v.ping == u64::MAX);
                let (h_ft, h_fb, h_bt, h_bb, h_fl) = if live {
                    (0x132627, 0x0d151e, 0x45e5b8, 0x192a30, Some((MINT, 0.92)))
                } else if warn {
                    (0x1f1c19, 0x10131b, 0xc99648, 0x1e2028, Some((GOLD, 0.65)))
                } else if v.mode == Mode::Error {
                    (0x21161d, 0x10121a, 0xc44b5e, 0x1f1a24, Some((CORAL, 0.60)))
                } else {
                    (0x131a27, 0x0d121c, 0x31435c, 0x171e2b, Some((CYAN, 0.42)))
                };
                self.glass_card(18., 66., 384., 178., 18., h_ft, h_fb, h_bt, h_bb, h_fl);

                // Status dot inside Hero top-left
                let dot_c = if live {
                    MINT
                } else if warn {
                    GOLD
                } else if v.mode == Mode::Error {
                    CORAL
                } else if v.prefs & 32 != 0 {
                    CYAN
                } else {
                    0x63758e
                };
                self.glow_dot(38., 86., 3.8, 10., dot_c, if live { 0.55 } else { 0.30 });

                // Hero Pill Power Switch + Sparkline
                self.power_pill(v);
                self.sparkline(v);

                // 2) Bento Row 1: Game Selector (left) + Server Selector (right)
                self.bento(
                    18.,
                    256.,
                    186.,
                    88.,
                    16.,
                    v.can_select() && v.hot == Item::Game,
                    v.focus == Item::Game,
                    false,
                );
                if v.can_select() {
                    self.ic_chevron(186., 300., MUTE);
                } else {
                    self.ic_lock(184., 274., SUBTLE);
                }

                self.bento(
                    216.,
                    256.,
                    186.,
                    88.,
                    16.,
                    v.can_select() && v.hot == Item::HomeServer,
                    v.focus == Item::HomeServer,
                    false,
                );
                let srv = v.chosen_server();
                self.flag(232., 272., &srv.code);
                let bars = if v.ping > 0 && v.ping != u64::MAX {
                    if v.ping <= 55 {
                        4
                    } else if v.ping <= 95 {
                        3
                    } else {
                        2
                    }
                } else {
                    4
                };
                self.ic_signal(232., 319., bars, if live { MINT } else { EMERALD });
                if v.can_select() {
                    self.ic_chevron(384., 300., MUTE);
                } else {
                    self.ic_lock(382., 274., SUBTLE);
                }

                // 3) Bento Row 2: DPI Cloak (left) + Anti-Loss ×2 (right)
                let cloak_on = v.prefs & 16 != 0 || (v.mode == Mode::Running && v.cloaked);
                self.bento(
                    18.,
                    356.,
                    186.,
                    88.,
                    16.,
                    v.hot == Item::Cloak,
                    v.focus == Item::Cloak,
                    cloak_on,
                );
                self.ic_shield(42., 380., if cloak_on { MINT } else { MUTE });
                self.toggle_pill(148., 369., v.anim.toggle[5]);

                let redund_on = v.prefs & 64 != 0 || (v.mode == Mode::Running && v.redundant);
                self.bento(
                    216.,
                    356.,
                    186.,
                    88.,
                    16.,
                    v.hot == Item::Redund,
                    v.focus == Item::Redund,
                    redund_on,
                );
                self.ic_pulse(240., 380., if redund_on { MINT } else { MUTE });
                self.toggle_pill(346., 369., v.anim.toggle[6]);

                // 4) Bottom Full-Width Bar: Only Europe (y = 456..514)
                let eu_on = v.prefs & 8 != 0;
                self.bento(
                    18.,
                    456.,
                    384.,
                    58.,
                    16.,
                    v.hot == Item::Eu,
                    v.focus == Item::Eu,
                    eu_on,
                );
                self.ic_globe(42., 485., if eu_on { MINT } else { MUTE });
                self.toggle_pill(346., 474., v.anim.toggle[4]);
            }

            Page::Games => {
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 88. + 70. * i as f32;
                    let item = Item::GamePick(i);
                    let selected = g.as_os_str().eq_ignore_ascii_case(v.path.as_os_str());
                    self.bento(
                        18.,
                        y,
                        384.,
                        60.,
                        16.,
                        v.can_select() && v.hot == item,
                        v.focus == item,
                        selected,
                    );
                    if selected {
                        self.rect(360., y + 18., 24., 24., 12., 0x163b36);
                        self.ic_check(372., y + 30., MINT);
                    }
                }
                let by = v.games_browse_y() as f32;
                self.bento(
                    18.,
                    by,
                    384.,
                    60.,
                    16.,
                    v.can_select() && v.hot == Item::Browse,
                    v.focus == Item::Browse,
                    false,
                );
                self.rect(32., by + 12., 36., 36., 10., 0x162638);
                self.line((44., by + 30.), (56., by + 30.), 1.9, MINT);
                self.line((50., by + 24.), (50., by + 36.), 1.9, MINT);
                if v.can_select() {
                    self.ic_chevron(382., by + 30., MUTE);
                }

                // Helpful tip card when fewer than 4 games (eliminates empty void!)
                if shown <= 3 {
                    let ty = by + 74.;
                    let th = (514. - ty).min(136.);
                    if th >= 80. {
                        self.glass_card(
                            18., ty, 384., th, 16., 0x111722, 0x0d121b, 0x202a3b, 0x141a25, None,
                        );
                        self.ic_shield(42., ty + 28., CYAN);
                    }
                }
            }

            Page::Servers => {
                // Auto fastest server card
                let auto_sel = v.selected_server == "auto";
                self.bento(
                    18.,
                    70.,
                    384.,
                    62.,
                    16.,
                    v.can_select() && v.hot == Item::ServerAuto,
                    v.focus == Item::ServerAuto,
                    auto_sel,
                );
                self.rect(32., 83., 36., 36., 11., if auto_sel { 0x163b37 } else { 0x182538 });
                self.ic_bolt(50., 101., MINT);
                if auto_sel {
                    self.rect(360., 89., 24., 24., 12., 0x163b36);
                    self.ic_check(372., 101., MINT);
                }

                // Server list (up to 3)
                for (i, srv) in v.servers.iter().take(3).enumerate() {
                    let y = 144. + 70. * i as f32;
                    let item = Item::ServerPick(i);
                    let selected = v.selected_server.eq_ignore_ascii_case(&srv.id);
                    self.bento(
                        18.,
                        y,
                        384.,
                        60.,
                        16.,
                        v.can_select() && v.hot == item,
                        v.focus == item,
                        selected,
                    );
                    self.rect(32., y + 12., 36., 36., 11., 0x182233);
                    self.flag(38., y + 22., &srv.code);
                    if selected {
                        self.rect(360., y + 18., 24., 24., 12., 0x163b36);
                        self.ic_check(372., y + 30., MINT);
                    }
                }

                // Protocol / Channel Info Card when 1-2 servers are listed (eliminates dead gap!)
                if v.servers.len() == 1 {
                    self.glass_card(
                        18., 224., 384., 124., 16., 0x111722, 0x0d121b, 0x202a3b, 0x141a25, None,
                    );
                    self.ic_shield(42., 250., MINT);
                    self.rect(34., 274., 352., 1., 0., 0x1a2232);
                } else if v.servers.len() == 2 {
                    self.glass_card(
                        18., 292., 384., 56., 16., 0x111722, 0x0d121b, 0x202a3b, 0x141a25, None,
                    );
                    self.ic_shield(42., 320., MINT);
                }

                // EU Ping Benchmark Card (y = 362..446)
                let bhot = !v.bench_busy && (v.hot == Item::Bench || v.focus == Item::Bench);
                self.bento(18., 362., 384., 84., 16., bhot, v.focus == Item::Bench, false);
                self.ic_pulse(42., 386., CYAN);
                let pill_c = if v.bench_busy {
                    0x2e2518
                } else if bhot {
                    0x1c4542
                } else {
                    0x143032
                };
                let pill_b = if v.bench_busy { GOLD } else { 0x37b898 };
                self.rect(294., 374., 94., 26., 13., pill_b);
                self.rect(295., 375., 92., 24., 12., pill_c);

                // Admin: Edit servers.conf
                if v.is_admin {
                    self.bento(
                        18.,
                        460.,
                        384.,
                        56.,
                        16.,
                        v.hot == Item::EditServers,
                        v.focus == Item::EditServers,
                        false,
                    );
                    self.rect(32., 470., 36., 36., 10., 0x162638);
                    self.line((44., 488.), (56., 488.), 1.9, MINT);
                    self.line((50., 482.), (50., 494.), 1.9, MINT);
                    self.ic_chevron(382., 488., MUTE);
                }
            }

            Page::Settings => {
                // Behavior Glass Card (y = 68..280, 4 rows × 53px)
                self.glass_card(
                    18., 68., 384., 212., 18., 0x141a26, 0x0f141d, 0x2a3548, 0x161c28, None,
                );
                for y in [121., 174., 227.] {
                    self.rect(34., y, 352., 1., 0., 0x1c2434);
                }
                for (i, key) in [Item::Ping, Item::Mini, Item::AutoConn, Item::Auto]
                    .into_iter()
                    .enumerate()
                {
                    let ry = 68. + 53. * i as f32;
                    if v.hot == key || v.focus == key {
                        self.rect(
                            23.,
                            ry + 4.,
                            374.,
                            45.,
                            11.,
                            if v.focus == key { 0x1d3440 } else { 0x1a2333 },
                        );
                    }
                    self.toggle_pill(346., ry + 15.5, v.anim.toggle[i]);
                }

                // Bento Row: Telemetry (left) + License & Version (right) (y = 292..442)
                self.glass_card(
                    18., 292., 186., 150., 16., 0x141a26, 0x0f141d, 0x283245, 0x161c28, None,
                );
                self.glass_card(
                    216., 292., 186., 150., 16., 0x141a26, 0x0f141d, 0x283245, 0x161c28, None,
                );
                // Small emerald/amber license badge pill inside right card
                let pill_ok = v.days_left < 0 || v.days_left > 3;
                self.rect(
                    232.,
                    382.,
                    118.,
                    22.,
                    11.,
                    if pill_ok { 0x217a65 } else { 0x9c6e2c },
                );
                self.rect(
                    233.,
                    383.,
                    116.,
                    20.,
                    10.,
                    if pill_ok { 0x112d2a } else { 0x291f14 },
                );

                // Action buttons row (y = 456..514)
                let show_key = v.can_select() && v.profile_code != "OWNER-LAPTOP";
                if show_key {
                    self.bento(
                        18.,
                        456.,
                        186.,
                        58.,
                        16.,
                        v.hot == Item::CopyDiag,
                        v.focus == Item::CopyDiag,
                        false,
                    );
                    self.bento(
                        216.,
                        456.,
                        186.,
                        58.,
                        16.,
                        v.hot == Item::ChangeKey,
                        v.focus == Item::ChangeKey,
                        false,
                    );
                } else {
                    self.bento(
                        18.,
                        456.,
                        384.,
                        58.,
                        16.,
                        v.hot == Item::CopyDiag,
                        v.focus == Item::CopyDiag,
                        false,
                    );
                    self.ic_copy(46., 485., MINT);
                    self.ic_chevron(382., 485., MUTE);
                }
            }

            Page::Admin => {
                // 1) 3 Interactive KPI Filter Cards (Concept 2 exact layout, y = 66..134)
                for (f, x, dot) in [
                    (1u8, 18., Some(MINT)),
                    (0u8, 149., None),
                    (2u8, 280., Some(CYAN)),
                ] {
                    let active = v.admin_filter == f;
                    let hot = v.hot == Item::AdminFilter(f) || v.focus == Item::AdminFilter(f);
                    self.bento(x, 66., 121., 68., 15., hot, v.focus == Item::AdminFilter(f), active);
                    if let Some(dc) = dot {
                        self.glow_dot(x + 21., 90., 4.2, 10., dc, 0.45);
                    }
                }

                // 2) Create Friend Key Glass Card (y = 144..244)
                self.glass_card(
                    18., 144., 384., 100., 16., 0x141a26, 0x0f141d, 0x2a3548, 0x161c28, None,
                );
                let name_hot = v.hot == Item::AdminName || v.focus == Item::AdminName;
                self.rect(30., 156., 244., 34., 10., if name_hot { MINT } else { 0x2b384d });
                self.rect(31.2, 157.2, 241.6, 31.6, 9., 0x0b1018);

                let ready = !v.admin_name.trim().is_empty();
                let add_hot = v.hot == Item::AdminCreate || v.focus == Item::AdminCreate;
                let (ct, cb, cbt, cbb) = if v.admin_busy {
                    (0x1f4944, 0x173735, 0x2e6e66, 0x1a423e)
                } else if !ready {
                    if add_hot {
                        (0x285a53, 0x1d4340, 0x459e90, 0x235953)
                    } else {
                        (0x214a46, 0x173736, 0x378578, 0x1d4743)
                    }
                } else if add_hot {
                    (0x88ffe0, 0x4bf0c4, 0xa8ffea, 0x4bf0c4)
                } else {
                    (0x69fad0, 0x35e0b3, 0x8effdf, 0x35e0b3)
                };
                self.glass_card(284., 156., 106., 34., 10., ct, cb, cbt, cbb, None);

                // Segmented duration bar (y = 200..232, exact Concept 2!)
                self.rect(30., 200., 360., 32., 10., 0x222c3e);
                self.rect(31., 201., 358., 30., 9., 0x0d121b);
                for (days, x, w) in [(7u32, 30., 120.), (30, 150., 120.), (0, 270., 120.)] {
                    let active = v.admin_days == days;
                    let hot = v.hot == Item::AdminDays(days) || v.focus == Item::AdminDays(days);
                    if active {
                        self.glass_card(
                            x,
                            200.,
                            w,
                            32.,
                            10.,
                            0x173836,
                            0x112929,
                            0x4ef0c4,
                            0x217a65,
                            None,
                        );
                    } else if hot {
                        self.rect(x + 2., 202., w - 4., 28., 8., 0x192334);
                    }
                }

                // 3) 3 Spacious Friend Key Cards (y = 256..478, step 76, height 68)
                let list = v.admin_filtered_keys();
                let start = v.admin_page * ADMIN_PER_PAGE;
                for (i, row) in list.iter().skip(start).take(ADMIN_PER_PAGE).enumerate() {
                    let y = 256. + 76. * i as f32;
                    self.glass_card(
                        18.,
                        y,
                        384.,
                        68.,
                        16.,
                        0x141b27,
                        0x0f141e,
                        if row.online { 0x2d5e58 } else { 0x263043 },
                        0x151b26,
                        None,
                    );
                    // Circular initial avatar with status ring
                    let ring_c = if row.online {
                        MINT
                    } else if row.status == "new" {
                        CYAN
                    } else if row.status == "revoked" || row.status == "expired" {
                        CORAL
                    } else {
                        0x3d4c63
                    };
                    let av_bg = if row.online {
                        0x14302d
                    } else if row.status == "new" {
                        0x13273b
                    } else {
                        0x1a2232
                    };
                    self.dot(48., y + 34., 18., ring_c);
                    self.dot(48., y + 34., 16.2, av_bg);

                    // Action buttons / inline confirmation on bottom-right (y + 35 .. y + 61)
                    let confirming = v.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    if confirming {
                        let chot = v.hot == Item::AdminConfirm || v.focus == Item::AdminConfirm;
                        self.rect(
                            236.,
                            y + 36.,
                            114.,
                            25.,
                            8.,
                            if chot { 0xe04a66 } else { 0xc03b55 },
                        );
                        let xhot = v.hot == Item::AdminCancel || v.focus == Item::AdminCancel;
                        self.rect(
                            356.,
                            y + 36.,
                            34.,
                            25.,
                            8.,
                            if xhot { 0x33445a } else { 0x202b3d },
                        );
                    } else {
                        for (item, bx, bw) in admin_row_buttons(row, i) {
                            let hot = v.hot == item || v.focus == item;
                            let danger = matches!(item, Item::AdminRevoke(_));
                            let bg = if hot {
                                if danger { 0xc03b55 } else { 0x25354a }
                            } else {
                                0x192232
                            };
                            self.rect(bx as f32, y + 36., bw as f32, 25., 8., bg);
                            let cx = bx as f32 + bw as f32 * 0.5;
                            let cy = y + 48.5;
                            match item {
                                Item::AdminCopy(_) => {
                                    self.ic_copy(cx, cy, if hot { MINT } else { MUTE })
                                }
                                Item::AdminReset(_) => {
                                    self.ic_reset(cx, cy, if hot { GOLD } else { MUTE })
                                }
                                Item::AdminRevoke(_) => {
                                    self.ic_ban(cx, cy, if hot { TEXT } else { CORAL })
                                }
                                _ => (),
                            }
                        }
                    }
                }

                // Pagination pills (y = 488..520)
                if v.admin_page > 0 {
                    let hot = v.hot == Item::AdminPrev || v.focus == Item::AdminPrev;
                    self.bento(18., 488., 86., 32., 10., hot, v.focus == Item::AdminPrev, false);
                }
                if start + ADMIN_PER_PAGE < list.len() {
                    let hot = v.hot == Item::AdminNext || v.focus == Item::AdminNext;
                    self.bento(316., 488., 86., 32., 10., hot, v.focus == Item::AdminNext, false);
                }
            }

            Page::Files => {
                if !v.folder.path.as_os_str().is_empty() {
                    for (item, x) in [(Item::Up, 18.), (Item::Drives, 358.)] {
                        let hot = v.hot == item || v.focus == item;
                        self.bento(x, 68., 44., 40., 11., hot, v.focus == item, false);
                        let col = if hot { MINT } else { TEXT };
                        if item == Item::Up {
                            self.ic_up(x + 22., 88., col);
                        } else {
                            self.ic_drive(x + 22., 88., col);
                        }
                    }
                    self.glass_card(
                        72., 68., 276., 40., 11., 0x121824, 0x0e131d, 0x242f42, 0x161c28, None,
                    );
                }
                self.glass_card(
                    18., 120., 384., 350., 16., 0x131926, 0x0e131c, 0x263144, 0x161c28, None,
                );
                for (i, (_, folder)) in v.folder.rows.iter().enumerate() {
                    let y = 126. + i as f32 * 48.;
                    let item = Item::Entry(i);
                    let hot = v.hot == item || v.focus == item;
                    if hot {
                        self.rect(
                            24.,
                            y,
                            372.,
                            44.,
                            11.,
                            if v.focus == item { 0x1e3542 } else { 0x1b2638 },
                        );
                    }
                    if *folder {
                        self.ic_folder(46., y + 22., if hot { MINT } else { MUTE });
                    } else {
                        self.ic_gamepad(46., y + 22., MINT);
                    }
                }
                if v.folder.offset > 0 {
                    let hot = v.hot == Item::Prev || v.focus == Item::Prev;
                    self.bento(18., 486., 78., 40., 11., hot, v.focus == Item::Prev, false);
                }
                if v.folder.more {
                    let hot = v.hot == Item::Next || v.focus == Item::Next;
                    self.bento(324., 486., 78., 40., 11., hot, v.focus == Item::Next, false);
                }
            }
        }

        // Draw Floating Bottom Navigation Dock on main tabs
        self.draw_dock(v);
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
    logo: HICON,
    logo_big: HICON,
    rob: HICON,
    other: HICON,
    game_icons: Vec<HICON>,
    bg_cache: Vec<u32>,
    bg_key: Option<u8>,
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
                px(28),
                px(28),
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
                px(36),
                px(36),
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
    /// Release cached background buffer when hidden to tray (~2 MB saved at 150% DPI).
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
            self.extract_icon(&v.path, 36)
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
    fn ensure_background(&mut self, aurora: u8) {
        let total = (self.width * self.height) as usize;
        if self.bg_key != Some(aurora) || self.bg_cache.len() != total {
            self.bg_cache.resize(total, 0);
            let mut surf = Surface {
                px: &mut self.bg_cache,
                width: self.width,
                height: self.height,
                s: self.scale,
            };
            surf.draw_background_only(aurora);
            self.bg_key = Some(aurora);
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
        let font = unsafe {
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
        self.fonts.insert((size, weight), font);
        font
    }
    fn icon(&mut self, icon: HICON, x: i32, y: i32, size: i32, rounded: bool) {
        if icon.is_null() {
            let mut surf = self.surface();
            if rounded {
                surf.rect(x as f32, y as f32, size as f32, size as f32, 8., 0x1a283a);
            }
            surf.ic_gamepad(
                x as f32 + size as f32 * 0.5,
                y as f32 + size as f32 * 0.5,
                MINT,
            );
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
            let r = (size as f32 * 0.25).max(6.5);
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
        self.ensure_background(aurora_theme(v));
        self.surface().frame(v);

        // Header title & logo
        if v.page == Page::Files {
            self.text("Выбор игры", (56, 10, 220, 34), 16, 600, TEXT, DT_LEFT);
        } else if v.page != Page::Activate {
            self.icon(self.logo, 19, 13, 28, true);
            self.text("RobRoute", (58, 10, 120, 34), 16, 600, TEXT, DT_LEFT);
        }

        match v.page {
            Page::Activate => {
                self.icon(self.logo_big, 178, 82, 64, true);
                self.text(
                    "RobRoute",
                    (24, 162, 372, 30),
                    23,
                    700,
                    TEXT,
                    DT_CENTER,
                );
                self.text(
                    "Введи ключ доступа от владельца",
                    (24, 194, 372, 22),
                    13,
                    400,
                    MUTE,
                    DT_CENTER,
                );
                self.text("КЛЮЧ ДОСТУПА", (40, 238, 220, 16), 10, 600, MUTE, DT_LEFT);
                let shake = if v.anim.shake_t < 1.0 {
                    ((v.anim.shake_t * 4. * PI).sin() * 6. * (1. - v.anim.shake_t)).round() as i32
                } else {
                    0
                };
                let focused = v.focus == Item::CodeBox;
                if v.code_input.is_empty() {
                    self.text(
                        "ROB-XXXX-XXXX",
                        (52 + shake, 260, 232, 52),
                        16,
                        500,
                        SUBTLE,
                        DT_LEFT,
                    );
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface()
                            .rect((51 + shake) as f32, 276., 2., 20., 1., MINT);
                    }
                } else {
                    let tw = self
                        .text(&v.code_input, (0, 0, 232, 52), 16, 600, TEXT, DT_CALCRECT)
                        .min(228);
                    self.text(
                        &v.code_input,
                        (52 + shake, 260, 232, 52),
                        16,
                        600,
                        TEXT,
                        DT_LEFT,
                    );
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface()
                            .rect((52 + shake + tw + 3) as f32, 276., 2., 20., 1., MINT);
                    }
                }
                self.text(
                    "Вставить",
                    (290 + shake, 268, 84, 36),
                    12,
                    600,
                    if v.activate_busy { SUBTLE } else { MINT },
                    DT_CENTER,
                );
                let ready = v.code_input.len() >= 8;
                self.text(
                    if v.activate_busy {
                        "Проверяем ключ…"
                    } else {
                        "Активировать"
                    },
                    (38, 330, 344, 52),
                    15,
                    600,
                    if v.activate_busy {
                        MINT
                    } else if ready {
                        DARK
                    } else {
                        0x82aaa4
                    },
                    DT_CENTER,
                );
                if !v.activate_err.is_empty() {
                    let col = if v.activate_busy { MINT } else { GOLD };
                    self.text(&v.activate_err, (24, 416, 372, 26), 13, 500, col, DT_CENTER);
                }
                self.text(
                    "Ключ привязывается к этому ПК (1 устройство)",
                    (24, 536, 372, 20),
                    12,
                    400,
                    MUTE,
                    DT_CENTER,
                );
                self.text(
                    "Можно вставить всё сообщение целиком (Ctrl+V)",
                    (24, 558, 372, 20),
                    11,
                    400,
                    SUBTLE,
                    DT_CENTER,
                );
            }

            Page::Home => {
                // Header update pill text
                if let Some(rel) = &v.update {
                    let (banner, col) = if !v.update_err.is_empty() {
                        ("Ошибка обновл.".into(), GOLD)
                    } else if v.update_busy {
                        ("Обновление…".into(), MINT)
                    } else {
                        (format!("↑ Обновить v{}", rel.version), MINT)
                    };
                    self.text(&banner, (156, 13, 164, 28), 12, 600, col, DT_CENTER);
                }

                // Hero Card text
                let live = v.mode == Mode::Running && v.ping != u64::MAX;
                let status_label = match v.mode {
                    Mode::Running if v.ping == u64::MAX => "Сервер не отвечает",
                    Mode::Running if v.sent == 0 && v.direct == 0 => "Ждём запуск игры",
                    Mode::Running if v.received == 0 && v.direct == 0 => "Ждём ответ игры",
                    Mode::Running => "Подключено",
                    Mode::Checking => "Проверяем маршрут…",
                    Mode::Stopping => "Отключение…",
                    Mode::WaitingVpn => "Обнаружен другой VPN",
                    Mode::Reconnecting => "Переподключение…",
                    Mode::Error => "Ошибка запуска",
                    Mode::Idle if v.prefs & 32 != 0 => "Автозапуск активен",
                    Mode::Idle => "Отключено",
                };
                let status_col = if live {
                    0xdcfef4
                } else if v.mode == Mode::Error {
                    CORAL
                } else if matches!(
                    v.mode,
                    Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
                ) || (v.mode == Mode::Running && v.ping == u64::MAX)
                {
                    GOLD
                } else {
                    MUTE
                };
                self.text(status_label, (50, 76, 232, 20), 13, 500, status_col, DT_LEFT);

                // Big Hero Metric + 2 clean sub-lines
                let srv = v.chosen_server();
                let (big_text, big_size, big_col, sub1, sub2) = match v.mode {
                    Mode::Running if v.ping > 0 && v.ping != u64::MAX => {
                        let s1 = format!("±{} мс  ·  {}% потерь", v.jitter, v.loss_pct);
                        let s2 = format!("{}  ·  {}", srv.name, srv.city);
                        (format!("{} мс", v.ping), 34, TEXT, s1, s2)
                    }
                    Mode::Running if v.ping == u64::MAX => (
                        "Нет связи".into(),
                        26,
                        GOLD,
                        "Переподключаемся автоматически…".into(),
                        format!("{}  ·  {}", srv.name, srv.city),
                    ),
                    Mode::Running => (
                        "Маршрут активен".into(),
                        22,
                        MINT,
                        format!("Запусти {}", v.game_name()),
                        format!("{}  ·  {}", srv.name, srv.city),
                    ),
                    Mode::WaitingVpn => (
                        "Отключи VPN".into(),
                        24,
                        GOLD,
                        "Подключусь сам, как выключишь".into(),
                        "Нажми переключатель для отмены".into(),
                    ),
                    Mode::Checking | Mode::Reconnecting | Mode::Stopping => (
                        if v.mode == Mode::Stopping {
                            "Отключаем…"
                        } else {
                            "Подключаем…"
                        }
                        .into(),
                        24,
                        GOLD,
                        v.status.clone(),
                        format!("{}  ·  {}", srv.name, srv.city),
                    ),
                    Mode::Error => (
                        "Не удалось".into(),
                        24,
                        CORAL,
                        v.status.clone(),
                        "Нажми переключатель, чтобы повторить".into(),
                    ),
                    Mode::Idle => (
                        "Готов к игре".into(),
                        26,
                        TEXT,
                        if v.prefs & 32 != 0 {
                            format!("Включится сам при запуске {}", v.game_name())
                        } else {
                            "Нажми переключатель справа".into()
                        },
                        format!(
                            "{}  ·  {}",
                            srv.name,
                            if v.selected_server == "auto" {
                                "Авто-выбор"
                            } else {
                                srv.city.as_str()
                            }
                        ),
                    ),
                };
                self.text(&big_text, (34, 98, 250, 38), big_size, 700, big_col, DT_LEFT);
                self.text(&sub1, (34, 138, 252, 18), 12, 500, MUTE, DT_LEFT);
                self.text(&sub2, (34, 156, 252, 18), 12, 400, SUBTLE, DT_LEFT);

                if v.history_len == 0 {
                    let hint = match v.mode {
                        Mode::WaitingVpn => "Проверяю каждые 3 сек  ·  выключи VPN на ПК или роутере",
                        Mode::Error => "Проверь сеть или попробуй другой сервер",
                        Mode::Checking | Mode::Reconnecting => "Устанавливаем защищённый игровой маршрут…",
                        Mode::Stopping => "Завершаем сетевую сессию…",
                        _ => "График пинга появится в игре",
                    };
                    self.text(hint, (34, 188, 352, 20), 11, 400, SUBTLE, DT_CENTER);
                }

                // Bento Tile 1: Game
                let game_ic = if v.rob() && !self.rob.is_null() {
                    self.rob
                } else {
                    self.other
                };
                self.icon(game_ic, 32, 268, 26, true);
                let gname = v.game_name();
                self.text(&gname, (32, 299, 144, 20), 14, 600, TEXT, DT_LEFT);
                let ghint = if v.rob() {
                    if v.prefs & 8 != 0 {
                        "EAC  ·  Профиль EU"
                    } else {
                        "EAC  ·  Все серверы"
                    }
                } else {
                    "Игровой профиль"
                };
                self.text(ghint, (32, 319, 152, 18), 11, 400, MUTE, DT_LEFT);

                // Bento Tile 2: Server
                self.text(&srv.name, (232, 299, 142, 20), 14, 600, TEXT, DT_LEFT);
                let srv_sub = if v.mode == Mode::Running && v.ping > 0 && v.ping != u64::MAX {
                    format!("{} мс  ·  {}", v.ping, srv.city)
                } else if v.selected_server == "auto" {
                    "Авто".into()
                } else {
                    srv.city.clone()
                };
                self.text(&srv_sub, (252, 318, 128, 18), 11, 500, MUTE, DT_LEFT);

                // Bento Tile 3: DPI Cloak
                let cloak_on = v.prefs & 16 != 0 || (v.mode == Mode::Running && v.cloaked);
                self.text("Маскировка DPI", (32, 402, 156, 20), 13, 600, TEXT, DT_LEFT);
                self.text(
                    if cloak_on {
                        "Обход блокировок"
                    } else {
                        "Выключена"
                    },
                    (32, 421, 156, 16),
                    11,
                    400,
                    if cloak_on { MINT } else { SUBTLE },
                    DT_LEFT,
                );

                // Bento Tile 4: Anti-Loss ×2
                let redund_on = v.prefs & 64 != 0 || (v.mode == Mode::Running && v.redundant);
                self.text("Анти-потери ×2", (232, 402, 156, 20), 13, 600, TEXT, DT_LEFT);
                self.text(
                    if redund_on {
                        "Двойная отправка"
                    } else {
                        "Выключена"
                    },
                    (232, 421, 156, 16),
                    11,
                    400,
                    if redund_on { MINT } else { SUBTLE },
                    DT_LEFT,
                );

                // Bottom Bar: Only Europe
                let eu_title = if v.rob() {
                    "Только Европа (ROB RUN)"
                } else {
                    "Только Европа (игровой трафик)"
                };
                self.text(eu_title, (60, 456, 274, 58), 13, 500, TEXT, DT_LEFT);
            }

            Page::Games => {
                self.text("ИГРОВЫЕ ПРОФИЛИ", (22, 64, 170, 18), 10, 600, MUTE, DT_LEFT);
                if !v.can_select() {
                    self.text(
                        "Отключи туннель для смены",
                        (196, 64, 202, 18),
                        11,
                        500,
                        GOLD,
                        DT_RIGHT,
                    );
                }
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 88 + 70 * i as i32;
                    let icon = if games::is_rob_run(g) && !self.rob.is_null() {
                        self.rob
                    } else {
                        self.game_icons.get(i).copied().unwrap_or(null_mut())
                    };
                    self.icon(icon, 32, y + 12, 36, true);
                    let title = games::display_name(g);
                    self.text(&title, (80, y + 9, 268, 22), 14, 600, TEXT, DT_LEFT);
                    self.text(
                        games::profile_hint(g),
                        (80, y + 32, 268, 18),
                        12,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                }
                let by = v.games_browse_y();
                self.text(
                    "Добавить другую игру",
                    (80, by + 9, 286, 22),
                    14,
                    600,
                    if v.can_select() { TEXT } else { MUTE },
                    DT_LEFT,
                );
                self.text(
                    "Указать любой .exe файл на компьютере",
                    (80, by + 32, 286, 18),
                    12,
                    400,
                    MUTE,
                    DT_LEFT,
                );

                if shown <= 3 {
                    let ty = by + 74;
                    let th = (514 - ty).min(136);
                    if th >= 80 {
                        self.text(
                            "Умное разделение трафика",
                            (62, ty + 16, 320, 22),
                            13,
                            600,
                            TEXT,
                            DT_LEFT,
                        );
                        self.text(
                            "Через сервер идёт только выбранная игра.",
                            (34, ty + 46, 352, 18),
                            12,
                            400,
                            MUTE,
                            DT_LEFT,
                        );
                        self.text(
                            "Браузер, Discord и Steam работают напрямую,",
                            (34, ty + 66, 352, 18),
                            12,
                            400,
                            MUTE,
                            DT_LEFT,
                        );
                        if th >= 108 {
                            self.text(
                                "а файлы самой игры и античит никогда не меняются.",
                                (34, ty + 86, 352, 18),
                                12,
                                400,
                                MUTE,
                                DT_LEFT,
                            );
                        }
                    }
                }
            }

            Page::Servers => {
                self.text("Авто (быстрейший)", (80, 79, 266, 22), 14, 600, TEXT, DT_LEFT);
                self.text(
                    "Выбирает сервер с минимальным пингом",
                    (80, 102, 266, 18),
                    12,
                    400,
                    MUTE,
                    DT_LEFT,
                );
                for (i, srv) in v.servers.iter().take(3).enumerate() {
                    let y = 144 + 70 * i as i32;
                    let selected = v.selected_server.eq_ignore_ascii_case(&srv.id);
                    let left_w = if selected { 166 } else { 196 };
                    self.text(&srv.name, (80, y + 9, left_w, 22), 14, 600, TEXT, DT_LEFT);
                    let kind = if srv.cloak_psk.is_some() {
                        "Анти-DPI"
                    } else {
                        "Игровой"
                    };
                    self.text(
                        &format!("{}  ·  {kind}", srv.city),
                        (80, y + 32, left_w, 18),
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
                        let rx = if selected { 270 } else { 300 };
                        self.text(&ptxt, (rx, y + 18, 82, 24), 13, 600, pcol, DT_RIGHT);
                    }
                }

                // Protocol / Channel Info Card text
                if v.servers.len() == 1 {
                    self.text("Защищённый игровой канал", (60, 239, 310, 22), 13, 600, TEXT, DT_LEFT);
                    for (ri, (k, val, col)) in [
                        ("Протокол", "WireGuard + Cloak v4", TEXT),
                        ("Маскировка", "UDP 443 · SipHash-2-4 MAC", MINT),
                        ("Авто-восстановление", "Включено (при сбое канала)", MUTE),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let ry = 282 + ri as i32 * 20;
                        self.text(k, (34, ry, 146, 18), 11, 400, MUTE, DT_LEFT);
                        self.text(val, (176, ry, 208, 18), 11, 500, col, DT_RIGHT);
                    }
                } else if v.servers.len() == 2 {
                    self.text(
                        "WireGuard + Cloak v4 (UDP 443 · SipHash MAC)",
                        (60, 309, 324, 22),
                        12,
                        500,
                        MUTE,
                        DT_LEFT,
                    );
                }

                // EU Ping Benchmark Card
                self.text(
                    "Тест пинга до Европы",
                    (60, 375, 226, 22),
                    14,
                    600,
                    TEXT,
                    DT_LEFT,
                );
                self.text(
                    if v.bench_busy { "Замер…" } else { "Замерить" },
                    (294, 374, 94, 26),
                    12,
                    600,
                    if v.bench_busy { GOLD } else { MINT },
                    DT_CENTER,
                );
                let (btxt, bcol) = if v.bench_text.is_empty() {
                    (
                        "Сравнит маршрут напрямую и через сервер RobRoute",
                        MUTE,
                    )
                } else if v.bench_busy
                    || v.bench_text.contains("Нет")
                    || v.bench_text.contains("Ошибка")
                {
                    (v.bench_text.as_str(), GOLD)
                } else {
                    (v.bench_text.as_str(), MINT)
                };
                self.text(btxt, (34, 412, 352, 22), 12, 500, bcol, DT_LEFT);

                if v.is_admin {
                    self.text(
                        "Добавить свой сервер",
                        (80, 469, 286, 22),
                        14,
                        600,
                        TEXT,
                        DT_LEFT,
                    );
                    self.text(
                        "Откроет servers.conf в Блокноте",
                        (80, 490, 286, 18),
                        12,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                }
            }

            Page::Settings => {
                for (i, (title, sub)) in [
                    ("Пинг в заголовке статуса", "Показывать мс и джиттер"),
                    ("Сворачивать в трей", "Прятать окно после подключения"),
                    ("Автоподключение к игре", "Включать маршрут при запуске"),
                    ("Отключать после выхода", "Гасить туннель, когда игра закрыта"),
                ]
                .into_iter()
                .enumerate()
                {
                    let ry = 68 + 53 * i as i32;
                    self.text(title, (34, ry + 8, 296, 20), 13, 600, TEXT, DT_LEFT);
                    self.text(sub, (34, ry + 27, 296, 18), 11, 400, MUTE, DT_LEFT);
                }

                // Left telemetry card (x = 18..204, y = 292..442)
                self.text("ТРАФИК И ПАМЯТЬ", (34, 306, 154, 16), 10, 600, MUTE, DT_LEFT);
                let tun_val = if v.sent > 0 || v.received > 0 {
                    format!("↑{} ↓{}", v.sent, v.received)
                } else {
                    "Ожидание".into()
                };
                for (row_i, (k, val, col)) in [
                    ("Туннель", tun_val, TEXT),
                    (
                        "Потери",
                        format!("{}%", v.loss_pct),
                        if v.loss_pct > 0 { GOLD } else { MINT },
                    ),
                    (
                        "Ошибки",
                        v.lost.to_string(),
                        if v.lost > 0 { GOLD } else { MUTE },
                    ),
                    (
                        "Память",
                        if v.ram.is_empty() {
                            "—".into()
                        } else {
                            v.ram.clone()
                        },
                        MINT,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let ry = 330 + row_i as i32 * 25;
                    self.text(k, (34, ry, 72, 20), 12, 400, MUTE, DT_LEFT);
                    self.text(&val, (104, ry, 84, 20), 12, 600, col, DT_RIGHT);
                }

                // Right license card (x = 216..402, y = 292..442)
                self.text("ПРОФИЛЬ", (232, 306, 154, 16), 10, 600, MUTE, DT_LEFT);
                let owner_name = if v.profile_label.is_empty() {
                    if v.is_admin { "Владелец" } else { "Гость" }
                } else {
                    v.profile_label.as_str()
                };
                self.text(owner_name, (232, 330, 154, 22), 14, 600, TEXT, DT_LEFT);
                let code_txt = if v.profile_code.is_empty() {
                    "Не активирован"
                } else {
                    v.profile_code.as_str()
                };
                self.text(code_txt, (232, 353, 154, 18), 11, 500, MUTE, DT_LEFT);

                let pill_ok = v.days_left < 0 || v.days_left > 3;
                let term_txt = if v.days_left < 0 {
                    "Бессрочно  ·  ∞".into()
                } else {
                    format!("Осталось {} дн.", v.days_left)
                };
                self.text(
                    &term_txt,
                    (233, 382, 116, 22),
                    11,
                    600,
                    if pill_ok { MINT } else { GOLD },
                    DT_CENTER,
                );
                let ver = format!("RobRoute v{}", env!("CARGO_PKG_VERSION"));
                self.text(&ver, (232, 412, 154, 18), 11, 400, SUBTLE, DT_LEFT);

                // Bottom actions
                let show_key = v.can_select() && v.profile_code != "OWNER-LAPTOP";
                if show_key {
                    self.text(
                        "Диагностика",
                        (24, 456, 174, 58),
                        13,
                        600,
                        if v.hot == Item::CopyDiag || v.focus == Item::CopyDiag {
                            MINT
                        } else {
                            TEXT
                        },
                        DT_CENTER,
                    );
                    self.text(
                        "Сменить ключ",
                        (222, 456, 174, 58),
                        13,
                        600,
                        if v.hot == Item::ChangeKey || v.focus == Item::ChangeKey {
                            GOLD
                        } else {
                            MUTE
                        },
                        DT_CENTER,
                    );
                } else {
                    self.text(
                        "Скопировать диагностику",
                        (70, 466, 290, 20),
                        14,
                        600,
                        TEXT,
                        DT_LEFT,
                    );
                    self.text(
                        "Отчёт о маршруте, пинге и настройках в буфер",
                        (70, 487, 290, 18),
                        11,
                        400,
                        MUTE,
                        DT_LEFT,
                    );
                }
            }

            Page::Admin => {
                // 1) 3 KPI Filter Cards text (Concept 2 layout!)
                let (on_s, act_s, new_s) = if let Some(d) = &v.admin_data {
                    (
                        d.online.to_string(),
                        format!("{} / {}", d.active, d.max_active),
                        d.new_count.to_string(),
                    )
                } else {
                    ("—".into(), "—".into(), "—".into())
                };
                self.text(&on_s, (50, 76, 78, 28), 22, 700, TEXT, DT_LEFT);
                self.text(
                    "Онлайн",
                    (32, 108, 96, 18),
                    12,
                    500,
                    if v.admin_filter == 1 { MINT } else { MUTE },
                    DT_LEFT,
                );
                self.text(&act_s, (163, 76, 98, 28), 21, 700, TEXT, DT_LEFT);
                self.text(
                    "Активно",
                    (163, 108, 98, 18),
                    12,
                    500,
                    if v.admin_filter == 0 { MINT } else { MUTE },
                    DT_LEFT,
                );
                self.text(&new_s, (312, 76, 78, 28), 22, 700, TEXT, DT_LEFT);
                self.text(
                    "Новые",
                    (294, 108, 96, 18),
                    12,
                    500,
                    if v.admin_filter == 2 { CYAN } else { MUTE },
                    DT_LEFT,
                );

                // 2) Create Invite text
                let name_focused = v.focus == Item::AdminName;
                if v.admin_name.is_empty() {
                    self.text(
                        "Имя друга…",
                        (42, 156, 222, 34),
                        13,
                        400,
                        SUBTLE,
                        DT_LEFT,
                    );
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface().rect(41., 165., 1.8, 16., 0.9, MINT);
                    }
                } else {
                    let tw = self
                        .text(&v.admin_name, (0, 0, 222, 34), 13, 500, TEXT, DT_CALCRECT)
                        .min(218);
                    self.text(&v.admin_name, (42, 156, 222, 34), 13, 500, TEXT, DT_LEFT);
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface()
                            .rect((42 + tw + 2) as f32, 165., 1.8, 16., 0.9, MINT);
                    }
                }
                let ready = !v.admin_name.trim().is_empty();
                self.text(
                    if v.admin_busy { "…" } else { "+ Ключ" },
                    (284, 156, 106, 34),
                    13,
                    600,
                    if v.admin_busy {
                        MINT
                    } else if ready {
                        DARK
                    } else {
                        0x98e6d4
                    },
                    DT_CENTER,
                );
                for (days, label, x, w) in [
                    (7u32, "7 дн", 30, 120),
                    (30, "30 дн", 150, 120),
                    (0, "Бессрочно", 270, 120),
                ] {
                    let col = if v.admin_days == days { MINT } else { MUTE };
                    self.text(label, (x, 200, w, 32), 12, 600, col, DT_CENTER);
                }

                // 3) 3 Friend Key Cards (Concept 2 exact card hierarchy!)
                let list = v.admin_filtered_keys();
                let start = v.admin_page * ADMIN_PER_PAGE;
                if v.admin_data.is_none() {
                    let msg = if !v.admin_err.is_empty() {
                        v.admin_err.as_str()
                    } else {
                        "Загружаем список ключей…"
                    };
                    self.text(
                        msg,
                        (24, 340, 372, 32),
                        13,
                        500,
                        if !v.admin_err.is_empty() { GOLD } else { MUTE },
                        DT_CENTER,
                    );
                } else if list.is_empty() {
                    self.text(
                        "В этом списке пока никого нет",
                        (24, 340, 372, 32),
                        13,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                for (i, row) in list.iter().skip(start).take(ADMIN_PER_PAGE).enumerate() {
                    let y = 256 + 76 * i as i32;
                    let name = if row.label.is_empty() {
                        "Без имени"
                    } else {
                        row.label.as_str()
                    };
                    // Initial letter inside avatar circle
                    let initial: String = name
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_else(|| "?".into());
                    let av_col = if row.online {
                        MINT
                    } else if row.status == "new" {
                        CYAN
                    } else {
                        TEXT
                    };
                    self.text(&initial, (30, y + 16, 36, 36), 15, 700, av_col, DT_CENTER);

                    // Top-right colored status pill badge
                    let term = if row.days_left < 0 {
                        "∞".into()
                    } else {
                        format!("{}д", row.days_left)
                    };
                    let (badge_txt, b_fill, b_border, b_ink) = if row.online {
                        (format!("Онлайн · {term}"), 0x11352d, 0x2ec79b, 0x69ffd2)
                    } else if row.status == "new" {
                        (format!("Новый · {term}"), 0x122a40, 0x3582c8, 0x7acaff)
                    } else if row.status == "revoked" {
                        ("Отозван".into(), 0x2e171f, 0xa83a4f, CORAL)
                    } else if row.status == "expired" {
                        ("Истёк".into(), 0x2f2314, 0xab7732, GOLD)
                    } else {
                        (format!("Офлайн · {term}"), 0x1a2232, 0x2e3b50, MUTE)
                    };
                    let bw = (self
                        .text(&badge_txt, (0, 0, 140, 20), 11, 600, b_ink, DT_CALCRECT)
                        + 18)
                        .clamp(68, 134);
                    let bx = 390 - bw;
                    {
                        let mut surf = self.surface();
                        surf.rect(bx as f32, (y + 10) as f32, bw as f32, 21., 10.5, b_border);
                        surf.rect(
                            (bx + 1) as f32,
                            (y + 11) as f32,
                            (bw - 2) as f32,
                            19.,
                            9.5,
                            b_fill,
                        );
                    }
                    self.text(&badge_txt, (bx, y + 10, bw, 21), 11, 600, b_ink, DT_CENTER);

                    // Friend name (top-left) & code (bottom-left)
                    let name_w = (bx - 84).max(110);
                    let title_col = if row.status == "revoked" || row.status == "expired" {
                        MUTE
                    } else {
                        TEXT
                    };
                    self.text(name, (76, y + 10, name_w, 22), 14, 600, title_col, DT_LEFT);

                    let confirming = v.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    let btns = admin_row_buttons(row, i);
                    let code_right = if confirming {
                        230
                    } else {
                        btns.first().map(|(_, x, _)| x - 8).unwrap_or(386)
                    };
                    let code_w = (code_right - 76).max(100);
                    self.text(&row.code, (76, y + 38, code_w, 20), 12, 500, MUTE, DT_LEFT);

                    if confirming {
                        let prompt = match &v.admin_confirm {
                            Some(AdminPendingConfirm::Reset(_)) => "Сбросить ПК?",
                            _ => "Отозвать?",
                        };
                        self.text(prompt, (236, y + 36, 114, 25), 11, 600, TEXT, DT_CENTER);
                        self.text("×", (356, y + 36, 34, 25), 14, 600, TEXT, DT_CENTER);
                    } else {
                        for (item, x, w) in btns {
                            if matches!(item, Item::AdminExtend(_)) {
                                let hot = v.hot == item || v.focus == item;
                                self.text(
                                    "+30д",
                                    (x, y + 36, w, 25),
                                    11,
                                    600,
                                    if hot { MINT } else { TEXT },
                                    DT_CENTER,
                                );
                            }
                        }
                    }
                }

                // Pagination footer (y = 488..520)
                if list.len() > ADMIN_PER_PAGE {
                    if v.admin_page > 0 {
                        self.text("‹ Назад", (18, 488, 86, 32), 12, 500, TEXT, DT_CENTER);
                    }
                    let end = (start + ADMIN_PER_PAGE).min(list.len());
                    self.text(
                        &format!("{}–{} из {}", start + 1, end, list.len()),
                        (110, 488, 200, 32),
                        12,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                    if end < list.len() {
                        self.text("Далее ›", (316, 488, 86, 32), 12, 500, TEXT, DT_CENTER);
                    }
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
                    self.text("Этот компьютер", (22, 68, 376, 40), 15, 600, TEXT, DT_LEFT);
                } else {
                    self.text(
                        &f.path.to_string_lossy(),
                        (82, 68, 256, 40),
                        12,
                        500,
                        MUTE,
                        DT_LEFT,
                    );
                }
                if f.rows.is_empty() {
                    self.text(
                        if f.error {
                            "Нет доступа к папке"
                        } else {
                            "Нет папок и .exe файлов"
                        },
                        (24, 270, 372, 44),
                        14,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                for (i, (path, _)) in f.rows.iter().enumerate() {
                    let y = 126 + 48 * i as i32;
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    self.text(
                        &name,
                        (68, y, 318, 44),
                        14,
                        500,
                        highlight(Item::Entry(i)),
                        DT_LEFT,
                    );
                }
                if f.more || f.offset > 0 {
                    self.text(
                        &format!("{} – {}", f.offset + 1, f.offset + f.rows.len()),
                        (104, 486, 212, 40),
                        13,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                if f.offset > 0 {
                    self.text("‹ Назад", (18, 486, 78, 40), 12, 500, highlight(Item::Prev), DT_CENTER);
                }
                if f.more {
                    self.text("Далее ›", (324, 486, 78, 40), 12, 500, highlight(Item::Next), DT_CENTER);
                }
                self.text(
                    "Выбери главный .exe файл игры",
                    (24, 548, 372, 22),
                    12,
                    400,
                    SUBTLE,
                    DT_CENTER,
                );
            }
        }

        // Dock labels (drawn after page content, crisp 11px)
        if v.has_dock() {
            let n = v.dock_count();
            let slot_w = 372.0 / n as f32;
            let labels = ["Главная", "Игры", "Серверы", "Настройки", "Админ"];
            for (idx, lbl) in labels.iter().take(n).enumerate() {
                let active = dock_index_for(v.page) == Some(idx as f32);
                let hot = v.hot == Item::Dock(idx as u8) || v.focus == Item::Dock(idx as u8);
                let x = (24. + idx as f32 * slot_w).round() as i32;
                let w = slot_w.round() as i32;
                self.text(
                    lbl,
                    (x, 563, w, 15),
                    10,
                    if active { 600 } else { 500 },
                    if active {
                        MINT
                    } else if hot {
                        TEXT
                    } else {
                        MUTE
                    },
                    DT_CENTER,
                );
            }
        }

        // Floating Z-ordered Toast drawn VERY LAST (snapped cleanly to non-clashing slot!)
        if !v.anim.inline_toast.is_empty() {
            let border = if v.anim.inline_toast_warn { GOLD } else { MINT };
            let fill = if v.anim.inline_toast_warn {
                0x2b1f14
            } else {
                0x0f2728
            };
            let (tx, ty, tw, th, tr) = match v.page {
                Page::Admin => (18., 488., 384., 34., 12.),
                Page::Settings => (18., 456., 384., 58., 16.),
                _ => (24., 64., 372., 34., 13.),
            };
            {
                let mut surf = self.surface();
                surf.rect(tx, ty, tw, th, tr, border);
                surf.rect(tx + 1.2, ty + 1.2, tw - 2.4, th - 2.4, (tr - 1.2).max(1.), fill);
            }
            self.text(
                &v.anim.inline_toast,
                (tx as i32 + 12, ty as i32, tw as i32 - 24, th as i32),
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
        v.profile_label = "Владелец".into();
        v.ram = "8.2 МБ".into();
        let mut c = Canvas::new(dpi, &v).unwrap();
        assert!(!c.logo.is_null());
        if Path::new(STEAM_ICON).is_file() {
            assert!(!c.rob.is_null())
        }
        assert_eq!(
            v.hit(c.logical(c.px(340)), c.logical(c.px(120))),
            Item::Power
        );
        assert_eq!(v.hit(100, 300), Item::Game);
        assert_eq!(v.hit(300, 300), Item::HomeServer);
        c.draw(&v);
        preview(&mut c, "idle", dpi);
        let knob_px = (c.px(121) * c.width + c.px(363)) as usize;
        let off = c.surface().px[knob_px];

        v.mode = Mode::WaitingVpn;
        v.status = "Отключи другой VPN — жду…".into();
        c.draw(&v);
        preview(&mut c, "guard", dpi);

        v.mode = Mode::Running;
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
            42, 41, 41, 44, 43, 41, 40, 42, 46, 44, 43, 42, 41, 40, 39, 41, 42, 41, 40, 41, 43,
            42, 41, 40, 41, 41, 40, 42, 41, 41,
        ];
        v.history = sample;
        v.history_len = sample.len();
        v.update_status();
        c.draw(&v);
        preview(&mut c, "active", dpi);
        assert_ne!(c.surface().px[knob_px], off);

        // Games page
        v.mode = Mode::Idle;
        v.anim.power_t = 0.0;
        v.page(Page::Games);
        v.anim.dock_pos = 1.0;
        c.draw(&v);
        preview(&mut c, "games", dpi);

        // Servers page
        v.page(Page::Servers);
        v.anim.dock_pos = 2.0;
        v.server_pings = vec![Some(41)];
        v.bench_text = "Прямо 132 · VPS 43 мс".into();
        c.draw(&v);
        preview(&mut c, "servers", dpi);

        // Settings page
        v.page(Page::Settings);
        v.anim.dock_pos = 3.0;
        c.draw(&v);
        preview(&mut c, "settings", dpi);

        // Admin page (with sample friends matching Concept 2!)
        v.page(Page::Admin);
        v.anim.dock_pos = 4.0;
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
                    days_left: 28,
                    ip: "10.91.0.3".into(),
                    online: true,
                    ago: 12,
                },
                profile::AdminKeyRow {
                    code: "ROB-4M2P-Q8W1".into(),
                    label: "Артём".into(),
                    status: "active".into(),
                    days_left: 14,
                    ip: "10.91.0.4".into(),
                    online: false,
                    ago: 3600,
                },
                profile::AdminKeyRow {
                    code: "ROB-9N5V-K3L7".into(),
                    label: "Макс".into(),
                    status: "active".into(),
                    days_left: -1,
                    ip: "10.91.0.5".into(),
                    online: true,
                    ago: 5,
                },
            ],
        });
        c.draw(&v);
        preview(&mut c, "admin", dpi);

        // Activate page
        v.page(Page::Activate);
        v.code_input = "ROB-7X9K-M2Q4".into();
        c.draw(&v);
        preview(&mut c, "activate", dpi);
    }
}
