//! Native Win32 32-bit DIB renderer — clean dark Windows 11 / Linear surface (v2.1).
//! Flat neutral layers, 1px hairlines, single restrained accent, custom anti-aliased SDF vector icons,
//! flush native bottom tab bar, honest latency sparkline, and snappy 150ms state feedback.
//! All positions are logical pixels at 96 dpi (420 × 610).
use super::*;
use std::{
    collections::HashMap,
    f32::consts::TAU,
};

// === Neutral Dark Surface Layers (zero neon glows or hue-to-hue gradients) ===
const BG_CANVAS: u32 = 0x15181e;
const BG_CARD: u32 = 0x1c2028;
const BG_CARD_HOT: u32 = 0x222732;
const BG_CTRL: u32 = 0x262c38;
const BG_CTRL_HOT: u32 = 0x303746;
const BG_CTRL_DIS: u32 = 0x1f242e;
const BG_INPUT: u32 = 0x111419;
const BG_DOCK: u32 = 0x181c23;

const BORDER_CARD: u32 = 0x282f3c;
const BORDER_HOT: u32 = 0x3b4456;
const BORDER_CTRL: u32 = 0x384152;
const BORDER_DIV: u32 = 0x232934;

// === Typography ===
const TEXT: u32 = 0xf0f3f8;
const MUTE: u32 = 0x949eae;
const SUBTLE: u32 = 0x677282;
const INK_ACCENT: u32 = 0x071d17;

// === Single Restrained Accent (only active controls, CTA, selected radio, live telemetry) ===
const ACCENT: u32 = 0x2ec99f;
const ACCENT_HOT: u32 = 0x3ed9ae;
const ACCENT_SUBTLE: u32 = 0x1a2c29;
const ACCENT_BORDER: u32 = 0x2f5e53;

// === Strict Semantic Status (bound to real live state only) ===
const STATUS_OK: u32 = 0x45cf8e;
const STATUS_WARN: u32 = 0xe8ae4c;
const STATUS_WARN_BG: u32 = 0x2b2316;
const STATUS_WARN_BD: u32 = 0x664e29;
const STATUS_ERR: u32 = 0xeb6373;
const STATUS_ERR_BG: u32 = 0x2c191e;
const STATUS_ERR_BD: u32 = 0x6b2f39;
const STATUS_ERR_FILL: u32 = 0xc42b1c;
const STATUS_INFO: u32 = 0x5ab2f5;
const STATUS_INFO_BG: u32 = 0x172534;

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = (t.clamp(0., 1.) * 256. + 0.5) as u32;
    let c = |mask| ((a & mask) * (256 - t) + (b & mask) * t) >> 8 & mask;
    c(0xff00ff) | c(0xff00)
}
fn ease_out(t: f32) -> f32 {
    let u = 1. - t.clamp(0., 1.);
    1. - u * u * u
}
fn colorref(rgb: u32) -> u32 {
    (rgb & 255) << 16 | rgb & 0xff00 | rgb >> 16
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
    /// Clean flat Win11/Linear card with uniform 1px hairline border (zero gradients or flares).
    fn card(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: u32, border: u32) {
        self.rect(x, y, w, h, r, border);
        self.rect(x + 1., y + 1., w - 2., h - 2., (r - 1.).max(0.), fill);
    }
    fn tile(&mut self, x: f32, y: f32, w: f32, h: f32, hot: bool, focus: bool, selected: bool) {
        let fill = if selected {
            if hot { 0x1f3531 } else { ACCENT_SUBTLE }
        } else if hot {
            BG_CARD_HOT
        } else {
            BG_CARD
        };
        let border = if focus {
            ACCENT
        } else if selected {
            ACCENT_BORDER
        } else if hot {
            BORDER_HOT
        } else {
            BORDER_CARD
        };
        self.card(x, y, w, h, 8., fill, border);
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
    // Uniform-Stroke Anti-Aliased SDF Vector Icons (1.4-1.6px outline weight)
    // -------------------------------------------------------------------------
    fn ic_home(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx - 7.4, cy - 0.6), (cx, cy - 7.0), 1.5, c);
        self.line((cx, cy - 7.0), (cx + 7.4, cy - 0.6), 1.5, c);
        self.line((cx - 5.6, cy - 1.4), (cx - 5.6, cy + 6.4), 1.45, c);
        self.line((cx + 5.6, cy - 1.4), (cx + 5.6, cy + 6.4), 1.45, c);
        self.line((cx - 5.6, cy + 6.4), (cx + 5.6, cy + 6.4), 1.45, c);
        self.line((cx - 1.9, cy + 6.4), (cx - 1.9, cy + 2.4), 1.35, c);
        self.line((cx + 1.9, cy + 6.4), (cx + 1.9, cy + 2.4), 1.35, c);
        self.line((cx - 1.9, cy + 2.4), (cx + 1.9, cy + 2.4), 1.35, c);
    }
    fn ic_gamepad(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 8.2, cy - 5.0, 16.4, 10.2, 4.8, 1.45, c);
        self.line((cx - 5.4, cy + 0.1), (cx - 2.4, cy + 0.1), 1.3, c);
        self.line((cx - 3.9, cy - 1.4), (cx - 3.9, cy + 1.6), 1.3, c);
        self.dot(cx + 3.1, cy - 1.0, 1.0, c);
        self.dot(cx + 5.0, cy + 1.0, 1.0, c);
    }
    fn ic_server(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.4, cy - 6.6, 14.8, 5.6, 2.0, 1.4, c);
        self.stroke_rect(cx - 7.4, cy + 1.0, 14.8, 5.6, 2.0, 1.4, c);
        self.dot(cx - 4.2, cy - 3.8, 0.95, c);
        self.dot(cx - 4.2, cy + 3.8, 0.95, c);
        self.line((cx - 1.0, cy - 3.8), (cx + 4.2, cy - 3.8), 1.2, c);
        self.line((cx - 1.0, cy + 3.8), (cx + 4.2, cy + 3.8), 1.2, c);
    }
    fn ic_gear(&mut self, cx: f32, cy: f32, c: u32) {
        self.ring_circle(cx, cy, 4.8, 1.4, c);
        self.ring_circle(cx, cy, 1.9, 1.25, c);
        for i in 0..8 {
            let ang = i as f32 * TAU / 8.;
            let (sn, cs) = ang.sin_cos();
            self.line(
                (cx + 5.5 * cs, cy + 5.5 * sn),
                (cx + 7.3 * cs, cy + 7.3 * sn),
                1.65,
                c,
            );
        }
    }
    fn ic_users(&mut self, cx: f32, cy: f32, c: u32) {
        self.ring_circle(cx - 2.2, cy - 3.3, 2.6, 1.4, c);
        let s = self.s;
        self.shade((cx - 9., cy - 1., cx + 9., cy + 9.), |u, v, p| {
            let mut out = p;
            let d1 = (((u - (cx - 2.2)) / 5.3).powi(2) + ((v - (cy + 6.3)) / 4.1).powi(2)).sqrt();
            if v <= cy + 6.5 {
                let err = (d1 - 1.0).abs() * 4.5;
                out = mix(out, c, (0.75 - err) * s + 0.5);
            }
            let d2 = (((u - (cx + 4.3)) / 3.9).powi(2) + ((v - (cy + 6.3)) / 3.3).powi(2)).sqrt();
            if v <= cy + 6.5 && u >= cx + 2.3 {
                let err = (d2 - 1.0).abs() * 3.6;
                out = mix(out, c, (0.70 - err) * s + 0.5);
            }
            out
        });
        self.ring_circle(cx + 4.3, cy - 2.5, 2.0, 1.3, c);
    }
    fn ic_shield(&mut self, cx: f32, cy: f32, c: u32) {
        let top_y = cy - 7.8;
        let mid_y = cy - 5.0;
        let bot_y = cy + 8.0;
        let hw = 7.0;
        self.line((cx, top_y), (cx - hw, mid_y), 1.5, c);
        self.line((cx, top_y), (cx + hw, mid_y), 1.5, c);
        self.line((cx - hw, mid_y), (cx - hw, cy + 0.5), 1.5, c);
        self.line((cx + hw, mid_y), (cx + hw, cy + 0.5), 1.5, c);
        self.line((cx - hw, cy + 0.5), (cx - 4.2, cy + 5.3), 1.5, c);
        self.line((cx + hw, cy + 0.5), (cx + 4.2, cy + 5.3), 1.5, c);
        self.line((cx - 4.2, cy + 5.3), (cx, bot_y), 1.5, c);
        self.line((cx + 4.2, cy + 5.3), (cx, bot_y), 1.5, c);
    }
    fn ic_pulse(&mut self, cx: f32, cy: f32, c: u32) {
        let pts = [
            (cx - 8.5, cy + 0.4),
            (cx - 4.8, cy + 0.4),
            (cx - 2.4, cy - 6.2),
            (cx + 1.3, cy + 6.4),
            (cx + 4.2, cy - 1.5),
            (cx + 5.8, cy + 0.4),
            (cx + 8.5, cy + 0.4),
        ];
        for w in pts.windows(2) {
            self.line(w[0], w[1], 1.6, c);
        }
    }
    fn ic_globe(&mut self, cx: f32, cy: f32, c: u32) {
        let r = 7.4;
        self.ring_circle(cx, cy, r, 1.35, c);
        self.line((cx - r + 0.6, cy), (cx + r - 0.6, cy), 1.2, c);
        let s = self.s;
        self.shade((cx - 9., cy - 9., cx + 9., cy + 9.), |u, v, p| {
            let dx = (u - cx) / 3.7;
            let dy = (v - cy) / r;
            let e = (dx * dx + dy * dy).sqrt();
            let err = (e - 1.0).abs() * 4.1;
            let in_c = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() <= r + 0.2;
            if in_c {
                mix(p, c, (0.62 - err) * s + 0.5)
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
            let d = if dy < 0. && dx < -dy * 0.65 {
                let gx = r * 0.545;
                let gy = -r * 0.838;
                ((dx - gx).powi(2) + (dy - gy).powi(2)).sqrt()
            } else {
                ((dx * dx + dy * dy).sqrt() - r).abs()
            };
            mix(p, c, (stroke * 0.5 - d) * s + 0.5)
        });
        self.line((cx, cy - r - 1.3), (cx, cy - 0.8), stroke, c);
    }
    fn ic_signal(&mut self, x: f32, y: f32, active_bars: u8, active_c: u32) {
        for i in 0..4u8 {
            let bh = 3.2 + i as f32 * 2.3;
            let bx = x + i as f32 * 3.6;
            let col = if i < active_bars { active_c } else { 0x333c4c };
            self.rect(bx, y + 10.5 - bh, 2.2, bh, 0.8, col);
        }
    }
    fn ic_bolt(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx + 1.2, cy - 7.2), (cx - 3.8, cy + 0.5), 1.65, c);
        self.line((cx - 3.8, cy + 0.5), (cx + 1.0, cy + 0.5), 1.65, c);
        self.line((cx + 1.0, cy + 0.5), (cx - 1.6, cy + 7.2), 1.65, c);
        self.line((cx + 1.2, cy - 7.2), (cx + 3.4, cy - 0.8), 1.5, c);
        self.line((cx + 3.4, cy - 0.8), (cx - 1.6, cy + 7.2), 1.5, c);
    }
    fn ic_copy(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 4.8, cy - 2.2, 7.6, 8.2, 1.4, 1.3, c);
        self.line((cx - 1.8, cy - 5.0), (cx + 4.8, cy - 5.0), 1.3, c);
        self.line((cx + 4.8, cy - 5.0), (cx + 4.8, cy + 2.8), 1.3, c);
        self.line((cx - 1.8, cy - 5.0), (cx - 1.8, cy - 2.4), 1.3, c);
    }
    fn ic_reset(&mut self, cx: f32, cy: f32, c: u32) {
        let r = 5.0;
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
        let tip = (cx - 3.5, cy - 3.5);
        self.line(tip, (tip.0 + 3.6, tip.1 + 0.2), 1.3, c);
        self.line(tip, (tip.0 + 0.2, tip.1 + 3.6), 1.3, c);
    }
    fn ic_ban(&mut self, cx: f32, cy: f32, c: u32) {
        self.ring_circle(cx, cy, 5.2, 1.3, c);
        self.line((cx - 3.6, cy - 3.6), (cx + 3.6, cy + 3.6), 1.3, c);
    }
    fn ic_headset(&mut self, cx: f32, cy: f32, c: u32) {
        let s = self.s;
        let r = 6.6f32;
        let arc_cy = cy - 0.2;
        self.shade((cx - 9., cy - 8.5, cx + 9., cy + 2.5), |u, v, p| {
            if v > cy + 0.6 {
                return p;
            }
            let d = ((u - cx).hypot(v - arc_cy) - r).abs();
            let cap = ((cy + 0.6 - v) * s + 0.5).clamp(0., 1.);
            mix(p, c, ((0.70 - d) * s + 0.5).clamp(0., 1.) * cap)
        });
        self.stroke_rect(cx - 6.6, cy + 0.2, 3.4, 5.6, 1.3, 1.35, c);
        self.stroke_rect(cx + 3.2, cy + 0.2, 3.4, 5.6, 1.3, 1.35, c);
        self.line((cx + 5.4, cy + 5.8), (cx + 2.6, cy + 7.3), 1.3, c);
        self.line((cx + 2.6, cy + 7.3), (cx + 0.6, cy + 7.3), 1.3, c);
    }
    fn ic_check(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx - 4.8, cy + 0.3), (cx - 1.3, cy + 3.8), 1.8, c);
        self.line((cx - 1.3, cy + 3.8), (cx + 5.2, cy - 3.6), 1.8, c);
    }
    fn ic_chevron(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx - 2.2, cy - 4.2), (cx + 2.0, cy), 1.5, c);
        self.line((cx + 2.0, cy), (cx - 2.2, cy + 4.2), 1.5, c);
    }
    fn ic_folder(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.2, cy - 3.8, 14.4, 9.6, 1.8, 1.35, c);
        self.line((cx - 6.3, cy - 3.8), (cx - 4.8, cy - 5.9), 1.35, c);
        self.line((cx - 4.8, cy - 5.9), (cx - 0.5, cy - 5.9), 1.35, c);
        self.line((cx - 0.5, cy - 5.9), (cx + 1.0, cy - 3.8), 1.35, c);
    }
    fn ic_drive(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 7.2, cy - 4.3, 14.4, 8.6, 2.0, 1.4, c);
        self.line((cx - 4.2, cy + 1.1), (cx + 1.4, cy + 1.1), 1.25, c);
        self.dot(cx + 4.2, cy + 1.1, 1.0, c);
    }
    fn ic_up(&mut self, cx: f32, cy: f32, c: u32) {
        self.line((cx, cy - 5.4), (cx, cy + 5.8), 1.6, c);
        self.line((cx - 4.8, cy - 0.6), (cx, cy - 5.4), 1.6, c);
        self.line((cx + 4.8, cy - 0.6), (cx, cy - 5.4), 1.6, c);
    }
    fn ic_lock(&mut self, cx: f32, cy: f32, c: u32) {
        self.stroke_rect(cx - 4.6, cy - 0.6, 9.2, 6.8, 1.6, 1.3, c);
        let s = self.s;
        self.shade((cx - 6., cy - 7., cx + 6., cy + 1.), |u, v, p| {
            if v > cy - 0.6 {
                return p;
            }
            let d = (((u - cx).powi(2) + (v - (cy - 2.5)).powi(2)).sqrt() - 2.9).abs();
            mix(p, c, (0.68 - d) * s + 0.5)
        });
    }
    fn refresh_arc(&mut self, cx: f32, cy: f32, spin: f32, spinning: bool, c: u32) {
        let base_ang = if spinning { spin * TAU } else { -0.55 };
        let span = if spinning { 4.4 } else { 4.75 };
        let r = 6.2;
        let s = self.s;
        self.shade((cx - 10., cy - 10., cx + 10., cy + 10.), |u, v, p| {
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
                    0.30 + 0.70 * (ang / span)
                } else {
                    1.0
                };
                mix(p, c, ((0.85 - ring_d) * s + 0.5).clamp(0., 1.) * fade)
            } else {
                p
            }
        });
        let tip_ang = base_ang + span;
        let (sn, cs) = tip_ang.sin_cos();
        let tip = (cx + r * cs, cy + r * sn);
        let back1 = (
            tip.0 + 3.3 * (tip_ang - 2.15).cos(),
            tip.1 + 3.3 * (tip_ang - 2.15).sin(),
        );
        let back2 = (
            tip.0 + 3.3 * (tip_ang - 0.95).cos(),
            tip.1 + 3.3 * (tip_ang - 0.95).sin(),
        );
        self.line(tip, back1, 1.35, c);
        self.line(tip, back2, 1.35, c);
    }

    // -------------------------------------------------------------------------
    // Flat Calm Native Background (zero aurora fog, zero glowing dividers)
    // -------------------------------------------------------------------------
    fn draw_background_only(&mut self, show_divider: bool) {
        self.px.fill(BG_CANVAS);
        if show_divider {
            self.rect(0., 48., WIDTH as f32, 1., 0., BORDER_DIV);
        }
    }

    // -------------------------------------------------------------------------
    // Clean Flat Hero Power Switch (300..388, y = 94..140, 150ms ease_out)
    // -------------------------------------------------------------------------
    fn power_pill(&mut self, v: &View) {
        let pt = ease_out(v.anim.power_t);
        let warn_live = v.mode == Mode::Running && v.ping == u64::MAX;
        let busy = matches!(
            v.mode,
            Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
        );
        let hot = v.hot == Item::Power || v.focus == Item::Power;
        let pressed = v.hot == Item::Power && v.down == Item::Power;

        let (x, y, w, h) = (300.0f32, 94.0f32, 88.0f32, 46.0f32);
        let track_fill = if warn_live {
            STATUS_WARN_BG
        } else {
            mix(
                if hot { BG_CTRL_HOT } else { BG_CTRL },
                if hot { ACCENT_HOT } else { ACCENT },
                pt,
            )
        };
        let track_border = if busy || warn_live {
            STATUS_WARN
        } else if v.focus == Item::Power {
            TEXT
        } else {
            mix(if hot { BORDER_HOT } else { BORDER_CTRL }, ACCENT, pt)
        };
        self.rect(x, y, w, h, 23., track_border);
        self.rect(x + 1., y + 1., w - 2., h - 2., 22., track_fill);

        let kx = x + 23.0 + 42.0 * pt;
        let ky = y + 23.0;
        let kr = if pressed { 17.5 } else { 18.0 };
        let knob_fill = if warn_live {
            STATUS_WARN
        } else {
            mix(if hot { 0xe4e9f2 } else { 0xd2dae6 }, INK_ACCENT, pt)
        };
        self.dot(kx, ky, kr, knob_fill);

        // Orbiting spinner arc strictly during real async transitions
        if busy {
            let head = v.anim.spin * TAU;
            let orb_r = kr + 2.4;
            let s = self.s;
            self.shade((kx - 24., ky - 24., kx + 24., ky + 24.), |u, v, p| {
                let dx = u - kx;
                let dy = v - ky;
                let dist = (dx * dx + dy * dy).sqrt();
                let rd = (dist - orb_r).abs();
                if rd > 2.0 {
                    return p;
                }
                let mut ang = dy.atan2(dx) - head;
                while ang < 0. {
                    ang += TAU;
                }
                while ang >= TAU {
                    ang -= TAU;
                }
                if ang <= 2.2 {
                    let fade = (ang / 2.2).powf(1.3);
                    mix(p, STATUS_WARN, ((0.95 - rd) * s + 0.5).clamp(0., 1.) * fade)
                } else {
                    p
                }
            });
        }

        let ink = if busy {
            STATUS_WARN
        } else if warn_live {
            INK_ACCENT
        } else {
            mix(BG_CANVAS, if hot { ACCENT_HOT } else { ACCENT }, pt)
        };
        self.ic_power(kx, ky + 0.5, 6.6, 1.9, ink);
    }

    // -------------------------------------------------------------------------
    // Native WinUI 3 ToggleSwitch (40 × 20, crisp 150ms ease_out, no stretch)
    // -------------------------------------------------------------------------
    fn toggle_pill(&mut self, x: f32, y: f32, raw_t: f32) {
        let t = ease_out(raw_t);
        let track = mix(BG_CARD, ACCENT, t);
        let border = mix(0x636e80, ACCENT, t);
        self.rect(x, y, 40., 20., 10., border);
        self.rect(x + 1., y + 1., 38., 18., 9., track);
        let kx = x + 10. + 20. * t;
        let knob_c = mix(0xcfd6e2, INK_ACCENT, t);
        self.dot(kx, y + 10., 6.2, knob_c);
    }

    // -------------------------------------------------------------------------
    // Honest Latency Sparkline (zero fake idle wave, single baseline, crisp line)
    // -------------------------------------------------------------------------
    fn sparkline(&mut self, v: &View) {
        let (x, y, w, h) = (32.0f32, 174.0f32, 356.0f32, 50.0f32);
        let base_y = y + h - 2.;
        // Single calm baseline hairline
        self.rect(x, base_y, w, 1., 0., BORDER_DIV);

        if v.history_len == 0 {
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
            base_y - 5. - norm * (h - 12.)
        };

        let series_col = if v.loss_pct > 0 { STATUS_WARN } else { ACCENT };
        let s = self.s;
        let x0_px = (x * s).floor() as i32;
        let x1_px = ((x + w) * s).ceil().min(self.width as f32) as i32;
        let y0_px = (y * s).floor() as i32;
        let y1_px = ((base_y + 1.) * s).ceil().min(self.height as f32) as i32;

        for px_x in x0_px.max(0)..x1_px {
            let u = (px_x as f32 + 0.5) / s;
            let tx = ((u - x) / w).clamp(0., 1.);
            let fidx = if n <= 1 { 0.0 } else { tx * (n - 1) as f32 };
            let i0 = (fidx.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = fidx - i0 as f32;
            // Honest piecewise-linear interpolation (preserves real jitter spikes)
            let val = pts[i0] * (1. - frac) + pts[i1] * frac;
            let cy = y_of(val);

            for py in y0_px.max(0)..y1_px {
                let pv = (py as f32 + 0.5) / s;
                let idx = (py * self.width + px_x) as usize;
                let mut out = self.px[idx];
                if pv >= cy && pv < base_y {
                    let frac_y = 1. - ((pv - cy) / (base_y - cy).max(1.)).clamp(0., 1.);
                    out = mix(out, series_col, frac_y * frac_y * 0.09);
                }
                let d = (pv - cy).abs();
                if d < 1.3 {
                    let cov = ((0.85 - d) * s + 0.5).clamp(0., 1.);
                    out = mix(out, series_col, cov);
                }
                self.px[idx] = out;
            }
        }

        // Coral ticks for dropped packets (real data)
        if n > 1 {
            for (i, &val) in slice.iter().enumerate() {
                if val == 0 {
                    let sx = x + w * (i as f32 / (n - 1) as f32);
                    self.rect(sx - 1., base_y - 10., 2., 10., 0.8, STATUS_ERR);
                }
            }
        }

        // Crisp flat endpoint dot (zero bloom halo)
        let end_y = y_of(pts[n - 1]);
        self.dot(x + w - 1., end_y, 2.5, series_col);
    }

    // -------------------------------------------------------------------------
    // Flush Native Windows 11 Bottom Tab Bar (y = 536..610, zero neon/dots)
    // -------------------------------------------------------------------------
    fn draw_dock(&mut self, v: &View) {
        if !v.has_dock() {
            return;
        }
        self.rect(0., 536., WIDTH as f32, 74., 0., BG_DOCK);
        self.rect(0., 536., WIDTH as f32, 1., 0., BORDER_DIV);

        let n = v.dock_count();
        let slot_w = 388.0 / n as f32;
        let active_idx = dock_index_for(v.page);

        for idx in 0..n {
            let item = Item::Dock(idx as u8);
            let active = active_idx == Some(idx);
            let hot = v.hot == item || v.focus == item;
            let sx = 16. + idx as f32 * slot_w;
            let cx = sx + slot_w * 0.5;

            if active {
                self.rect(sx + 2., 544., slot_w - 4., 52., 4., BG_CTRL);
                // Crisp WinUI 3 bottom selection pill (16 × 2.5px)
                self.rect(cx - 8., 598., 16., 2.5, 1.25, ACCENT);
            } else if hot {
                self.rect(
                    sx + 2.,
                    544.,
                    slot_w - 4.,
                    52.,
                    4.,
                    if v.focus == item { BG_CTRL } else { BG_CARD },
                );
            }

            let col = if active {
                TEXT
            } else if hot {
                0xc8d0dc
            } else {
                MUTE
            };
            let cy = 561.0;
            match idx {
                0 => self.ic_home(cx, cy, col),
                1 => self.ic_gamepad(cx, cy, col),
                2 => self.ic_server(cx, cy, col),
                3 => self.ic_gear(cx, cy, col),
                4 => self.ic_users(cx, cy, col),
                _ => (),
            }
        }
    }

    // -------------------------------------------------------------------------
    // Rounded Anti-Aliased Country Flag (24 × 16, r = 2.5)
    // -------------------------------------------------------------------------
    fn flag(&mut self, x: f32, y: f32, code: &str) {
        self.rect(x - 1., y - 1., 26., 18., 3.5, BORDER_CTRL);
        let s = self.s;
        let (w, h, r) = (24., 16., 2.5);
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
                        0xdf4b52
                    } else if ly < 10.67 {
                        0xf0f2f7
                    } else {
                        0x3a6fe8
                    }
                }
                "DE" => {
                    if ly < 5.33 {
                        0x1c2028
                    } else if ly < 10.67 {
                        0xdc3f45
                    } else {
                        0xefc340
                    }
                }
                "FI" => {
                    if (6.0..10.0).contains(&ly) || (6.5..10.5).contains(&lx) {
                        0x2d68d8
                    } else {
                        0xf0f2f7
                    }
                }
                "SE" => {
                    if (6.4..9.6).contains(&ly) || (6.5..9.5).contains(&lx) {
                        0xefc340
                    } else {
                        0x2a69c7
                    }
                }
                "PL" => {
                    if ly < 8.0 { 0xf0f2f7 } else { 0xdc3f45 }
                }
                "FR" => {
                    if lx < 8.0 {
                        0x3262cf
                    } else if lx < 16.0 {
                        0xf0f2f7
                    } else {
                        0xdf4b52
                    }
                }
                "EE" => {
                    if ly < 5.33 {
                        0x3b86e8
                    } else if ly < 10.67 {
                        0x1a1e26
                    } else {
                        0xf0f2f7
                    }
                }
                "LV" => {
                    if (6.2..9.8).contains(&ly) {
                        0xf0f2f7
                    } else {
                        0x9c2c3c
                    }
                }
                "CH" => {
                    if ((10.5..13.5).contains(&lx) && (3.2..12.8).contains(&ly))
                        || ((7.2..16.8).contains(&lx) && (6.5..9.5).contains(&ly))
                    {
                        0xf0f2f7
                    } else {
                        0xdc3f45
                    }
                }
                _ => {
                    let cd = ((lx - 12.).powi(2) + (ly - 8.0).powi(2)).sqrt();
                    if cd < 3.2 { ACCENT } else { 0x2b55a8 }
                }
            };
            mix(p, c, cov)
        });
    }

    fn frame(&mut self, v: &View) {
        // Flush Windows 11 top-right titlebar controls (y = 0..36, cy = 18)
        if v.hot == Item::Close || v.focus == Item::Close {
            self.rect(374., 0., 46., 36., 0., STATUS_ERR_FILL);
        }
        if v.hot == Item::Minimize || v.focus == Item::Minimize {
            self.rect(330., 0., 44., 36., 0., BG_CARD_HOT);
        }
        if matches!(v.page, Page::Servers | Page::Admin)
            && (v.hot == Item::Refresh || v.focus == Item::Refresh)
        {
            self.rect(294., 0., 36., 36., 0., BG_CARD_HOT);
        }
        if v.page == Page::Files && (v.hot == Item::Back || v.focus == Item::Back) {
            self.rect(10., 8., 32., 32., 4., BG_CARD_HOT);
        }

        // Uniform cy = 18.0 titlebar glyphs
        self.line((347., 18.), (357., 18.), 1.3, MUTE);
        self.line((392., 13.), (402., 23.), 1.35, TEXT);
        self.line((392., 23.), (402., 13.), 1.35, TEXT);

        if v.page == Page::Files {
            self.line((20., 24.), (32., 24.), 1.65, TEXT);
            self.line((20., 24.), (25.5, 18.5), 1.65, TEXT);
            self.line((20., 24.), (25.5, 29.5), 1.65, TEXT);
        }

        if matches!(v.page, Page::Servers | Page::Admin) {
            let busy = if v.page == Page::Servers {
                v.ping_servers_busy
            } else {
                v.admin_busy
            };
            let ref_col = if busy || v.hot == Item::Refresh || v.focus == Item::Refresh {
                TEXT
            } else {
                MUTE
            };
            self.refresh_arc(312., 18., v.anim.spin, busy, ref_col);
        }

        match v.page {
            Page::Activate => {
                self.card(16., 224., 388., 168., 8., BG_CARD, BORDER_CARD);
                let box_focus = v.focus == Item::CodeBox;
                let box_hot = v.hot == Item::CodeBox;
                let box_bd = if !v.activate_err.is_empty() && !v.activate_busy {
                    STATUS_WARN
                } else if box_hot {
                    BORDER_HOT
                } else {
                    BORDER_CTRL
                };
                self.card(32., 264., 356., 48., 4., BG_INPUT, box_bd);
                if box_focus && !v.activate_busy {
                    self.rect(33., 310., 354., 2., 1., ACCENT);
                }
                let p_hot =
                    !v.activate_busy && (v.hot == Item::PasteCode || v.focus == Item::PasteCode);
                self.card(
                    300.,
                    270.,
                    82.,
                    36.,
                    4.,
                    if p_hot { BG_CTRL_HOT } else { BG_CTRL },
                    if p_hot { BORDER_HOT } else { BORDER_CTRL },
                );
                let ready = v.code_input.len() >= 8;
                let btn_hot = v.hot == Item::ActivateBtn || v.focus == Item::ActivateBtn;
                let (bfill, bbd) = if v.activate_busy || !ready {
                    (BG_CTRL_DIS, BORDER_CARD)
                } else if btn_hot {
                    (ACCENT_HOT, ACCENT_HOT)
                } else {
                    (ACCENT, ACCENT)
                };
                self.card(32., 328., 356., 48., 6., bfill, bbd);
            }

            Page::Home => {
                // Header update button (r = 4, neutral surface with accent border)
                if v.update.is_some() {
                    let hot = v.hot == Item::UpdateBanner || v.focus == Item::UpdateBanner;
                    let err = !v.update_err.is_empty();
                    let (uf, ub) = if err {
                        (STATUS_WARN_BG, STATUS_WARN_BD)
                    } else if hot {
                        (BG_CTRL_HOT, ACCENT)
                    } else {
                        (BG_CTRL, ACCENT_BORDER)
                    };
                    self.card(156., 10., 136., 28., 4., uf, ub);
                }

                // 1) Hero Telemetry + Power Card (16..404, y = 64..240)
                let live = v.mode == Mode::Running && v.ping != u64::MAX;
                let warn = matches!(
                    v.mode,
                    Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
                ) || (v.mode == Mode::Running && v.ping == u64::MAX);
                let hero_bd = if warn {
                    STATUS_WARN_BD
                } else if v.mode == Mode::Error {
                    STATUS_ERR_BD
                } else {
                    BORDER_CARD
                };
                self.card(16., 64., 388., 176., 8., BG_CARD, hero_bd);

                // Flat real-state status dot (no bloom halo)
                let dot_c = if live {
                    STATUS_OK
                } else if warn {
                    STATUS_WARN
                } else if v.mode == Mode::Error {
                    STATUS_ERR
                } else if v.prefs & 32 != 0 {
                    STATUS_INFO
                } else {
                    SUBTLE
                };
                self.dot(35.5, 84., 3.5, dot_c);

                self.power_pill(v);
                self.sparkline(v);

                // 2) Row 1: Game (16..204, live hot-swap!) + Server (216..404), y = 252..340
                self.tile(
                    16.,
                    252.,
                    188.,
                    88.,
                    v.can_pick_game() && v.hot == Item::Game,
                    v.focus == Item::Game,
                    false,
                );
                if v.can_pick_game() {
                    self.ic_chevron(186., 296., SUBTLE);
                } else {
                    self.ic_lock(183., 278., SUBTLE);
                }

                self.tile(
                    216.,
                    252.,
                    188.,
                    88.,
                    v.can_select() && v.hot == Item::HomeServer,
                    v.focus == Item::HomeServer,
                    false,
                );
                let srv = v.chosen_server();
                self.flag(232., 270., &srv.code);
                // Signal bars ONLY when genuinely connected with live ping (never fake 4/4 when idle!)
                if live && v.ping > 0 {
                    let bars = if v.ping <= 55 {
                        4
                    } else if v.ping <= 95 {
                        3
                    } else {
                        2
                    };
                    self.ic_signal(232., 317., bars, STATUS_OK);
                }
                if v.can_select() {
                    self.ic_chevron(386., 296., SUBTLE);
                } else {
                    self.ic_lock(383., 278., SUBTLE);
                }

                // 3) Row 2: DPI Cloak + Anti-Loss ×2 (ALWAYS calm neutral card — switch carries ON cue!)
                let cloak_on = v.prefs & 16 != 0 || (v.mode == Mode::Running && v.cloaked);
                self.tile(16., 352., 188., 88., v.hot == Item::Cloak, v.focus == Item::Cloak, false);
                self.ic_shield(39.4, 376., if cloak_on { TEXT } else { MUTE });
                self.toggle_pill(148., 366., v.anim.toggle[5]);

                let redund_on = v.prefs & 64 != 0 || (v.mode == Mode::Running && v.redundant);
                self.tile(
                    216.,
                    352.,
                    188.,
                    88.,
                    v.hot == Item::Redund,
                    v.focus == Item::Redund,
                    false,
                );
                self.ic_pulse(240.5, 376., if redund_on { TEXT } else { MUTE });
                self.toggle_pill(348., 366., v.anim.toggle[6]);

                // 4) Bottom Row: Full-width Only Europe for friends; balanced 2-col Bento (Only Europe | Discord) for owner
                let eu_on = v.prefs & 8 != 0;
                if v.can_use_discord() {
                    let disc_on = v.discord_enabled();
                    self.tile(16., 452., 188., 68., v.hot == Item::Eu, v.focus == Item::Eu, false);
                    self.ic_globe(39.6, 475., if eu_on { TEXT } else { MUTE });
                    self.toggle_pill(148., 465., v.anim.toggle[4]);

                    self.tile(
                        216.,
                        452.,
                        188.,
                        68.,
                        v.hot == Item::Discord,
                        v.focus == Item::Discord,
                        false,
                    );
                    self.ic_headset(239.4, 475., if disc_on { TEXT } else { MUTE });
                    self.toggle_pill(348., 465., v.anim.toggle[7]);
                } else {
                    self.tile(16., 452., 388., 58., v.hot == Item::Eu, v.focus == Item::Eu, false);
                    self.ic_globe(39.6, 481., if eu_on { TEXT } else { MUTE });
                    self.toggle_pill(348., 471., v.anim.toggle[4]);
                }
            }

            Page::Games => {
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 64. + 72. * i as f32;
                    let item = Item::GamePick(i);
                    let selected = g.as_os_str().eq_ignore_ascii_case(v.path.as_os_str());
                    self.tile(
                        16.,
                        y,
                        388.,
                        60.,
                        v.can_pick_game() && v.hot == item,
                        v.focus == item,
                        selected,
                    );
                    if selected {
                        self.ic_check(382., y + 30., ACCENT);
                    }
                }
                let by = v.games_browse_y() as f32;
                self.tile(
                    16.,
                    by,
                    388.,
                    60.,
                    v.can_pick_game() && v.hot == Item::Browse,
                    v.focus == Item::Browse,
                    false,
                );
                let plus_col = if v.can_pick_game() && (v.hot == Item::Browse || v.focus == Item::Browse)
                {
                    ACCENT
                } else {
                    MUTE
                };
                self.line((44., by + 30.), (56., by + 30.), 1.65, plus_col);
                self.line((50., by + 24.), (50., by + 36.), 1.65, plus_col);
                if v.can_pick_game() {
                    self.ic_chevron(386., by + 30., SUBTLE);
                }
            }

            Page::Servers => {
                let auto_sel = v.selected_server == "auto";
                self.tile(
                    16.,
                    64.,
                    388.,
                    60.,
                    v.can_select() && v.hot == Item::ServerAuto,
                    v.focus == Item::ServerAuto,
                    auto_sel,
                );
                self.ic_bolt(44., 94., if auto_sel { ACCENT } else { MUTE });
                if auto_sel {
                    self.ic_check(382., 94., ACCENT);
                }

                for (i, srv) in v.servers.iter().take(3).enumerate() {
                    let y = 136. + 72. * i as f32;
                    let item = Item::ServerPick(i);
                    let selected = v.selected_server.eq_ignore_ascii_case(&srv.id);
                    self.tile(
                        16.,
                        y,
                        388.,
                        60.,
                        v.can_select() && v.hot == item,
                        v.focus == item,
                        selected,
                    );
                    self.flag(32., y + 22., &srv.code);
                    if selected {
                        self.ic_check(382., y + 30., ACCENT);
                    }
                }

                // EU Ping Benchmark stacked directly below server list (zero dead gap!)
                let by = v.servers_bench_y() as f32;
                let bhot = !v.bench_busy && (v.hot == Item::Bench || v.focus == Item::Bench);
                self.tile(16., by, 388., 84., bhot, v.focus == Item::Bench, false);
                let (bfill, bbd) = if v.bench_busy {
                    (BG_CTRL_DIS, BORDER_CARD)
                } else if bhot {
                    (BG_CTRL_HOT, BORDER_HOT)
                } else {
                    (BG_CTRL, BORDER_CTRL)
                };
                self.card(296., by + 16., 92., 28., 4., bfill, bbd);

                if v.is_admin {
                    let ey = by + 96.;
                    let ehot = v.hot == Item::EditServers || v.focus == Item::EditServers;
                    self.tile(16., ey, 388., 56., ehot, v.focus == Item::EditServers, false);
                    self.line((38., ey + 28.), (50., ey + 28.), 1.6, if ehot { TEXT } else { MUTE });
                    self.line((44., ey + 22.), (44., ey + 34.), 1.6, if ehot { TEXT } else { MUTE });
                }
            }

            Page::Settings => {
                // 4 single-line rows × 52px (y = 64..272)
                self.card(16., 64., 388., 208., 8., BG_CARD, BORDER_CARD);
                for y in [116., 168., 220.] {
                    self.rect(32., y, 356., 1., 0., BORDER_DIV);
                }
                for (i, key) in [Item::Ping, Item::Mini, Item::AutoConn, Item::Auto]
                    .into_iter()
                    .enumerate()
                {
                    let ry = 64. + 52. * i as f32;
                    if v.hot == key || v.focus == key {
                        self.rect(
                            20.,
                            ry + 4.,
                            380.,
                            44.,
                            4.,
                            if v.focus == key { BG_CTRL } else { BG_CARD_HOT },
                        );
                    }
                    self.toggle_pill(348., ry + 16., v.anim.toggle[i]);
                }

                // Mid 2-col Bento: Traffic & Profile (y = 284..440, h = 156)
                self.card(16., 284., 188., 156., 8., BG_CARD, BORDER_CARD);
                self.card(216., 284., 188., 156., 8., BG_CARD, BORDER_CARD);

                // Subtle r = 4 tag ONLY when expiring soon (<= 3 days)
                if v.days_left >= 0 && v.days_left <= 3 {
                    self.rect(232., 374., 112., 22., 4., STATUS_WARN_BG);
                }

                // Bottom action row (y = 452..512, h = 60)
                let show_key = v.can_select() && !v.is_admin;
                if show_key {
                    self.tile(
                        16.,
                        452.,
                        188.,
                        60.,
                        v.hot == Item::CopyDiag,
                        v.focus == Item::CopyDiag,
                        false,
                    );
                    self.tile(
                        216.,
                        452.,
                        188.,
                        60.,
                        v.hot == Item::ChangeKey,
                        v.focus == Item::ChangeKey,
                        false,
                    );
                } else {
                    self.tile(
                        16.,
                        452.,
                        388.,
                        60.,
                        v.hot == Item::CopyDiag,
                        v.focus == Item::CopyDiag,
                        false,
                    );
                    self.ic_copy(
                        38.,
                        482.,
                        if v.hot == Item::CopyDiag || v.focus == Item::CopyDiag {
                            TEXT
                        } else {
                            MUTE
                        },
                    );
                }
            }

            Page::Admin => {
                // 1) Compact capacity summary (y = 64..90) + 3-segment honest filter bar (y = 98..130)
                self.card(16., 98., 388., 32., 4., BG_INPUT, BORDER_CARD);
                for (f, x, w) in [(0u8, 18., 127.), (1, 146., 128.), (2, 275., 127.)] {
                    let active = v.admin_filter == f;
                    let hot = v.hot == Item::AdminFilter(f) || v.focus == Item::AdminFilter(f);
                    if active {
                        self.rect(x, 100., w, 28., 3., BG_CTRL_HOT);
                    } else if hot {
                        self.rect(x, 100., w, 28., 3., BG_CARD);
                    }
                }

                // 2) Create Friend Key Card (16..404, y = 144..244)
                self.card(16., 144., 388., 100., 8., BG_CARD, BORDER_CARD);
                let name_focus = v.focus == Item::AdminName;
                let name_hot = v.hot == Item::AdminName;
                self.card(
                    32.,
                    156.,
                    244.,
                    32.,
                    4.,
                    BG_INPUT,
                    if name_hot { BORDER_HOT } else { BORDER_CTRL },
                );
                if name_focus && !v.admin_busy {
                    self.rect(33., 186., 242., 2., 1., ACCENT);
                }

                let ready = !v.admin_name.trim().is_empty();
                let add_hot = v.hot == Item::AdminCreate || v.focus == Item::AdminCreate;
                let (ct, cb) = if v.admin_busy || !ready {
                    (BG_CTRL_DIS, BORDER_CARD)
                } else if add_hot {
                    (ACCENT_HOT, ACCENT_HOT)
                } else {
                    (ACCENT, ACCENT)
                };
                self.card(284., 156., 104., 32., 4., ct, cb);

                // Segmented duration bar (32..388, y = 200..232)
                self.card(32., 200., 356., 32., 4., BG_INPUT, BORDER_CARD);
                for (days, x, w) in [(7u32, 34., 116.), (30, 152., 116.), (0, 270., 116.)] {
                    let active = v.admin_days == days;
                    let hot = v.hot == Item::AdminDays(days) || v.focus == Item::AdminDays(days);
                    if active {
                        self.rect(x, 202., w, 28., 3., BG_CTRL_HOT);
                    } else if hot {
                        self.rect(x, 202., w, 28., 3., BG_CARD);
                    }
                }

                // 3) 3 Spacious Friend Key Cards (y = 256..478, no decorative avatar circles!)
                let list = v.admin_filtered_keys();
                let start = v.admin_page * ADMIN_PER_PAGE;
                for (i, row) in list.iter().skip(start).take(ADMIN_PER_PAGE).enumerate() {
                    let y = 256. + 76. * i as f32;
                    self.card(16., y, 388., 68., 8., BG_CARD, BORDER_CARD);
                    if row.online {
                        self.dot(35.5, y + 21., 3.5, STATUS_OK);
                    }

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
                            24.,
                            4.,
                            if chot { 0xd93829 } else { STATUS_ERR_FILL },
                        );
                        let xhot = v.hot == Item::AdminCancel || v.focus == Item::AdminCancel;
                        self.rect(
                            354.,
                            y + 36.,
                            34.,
                            24.,
                            4.,
                            if xhot { BG_CTRL_HOT } else { BG_CTRL },
                        );
                    } else {
                        for (item, bx, bw) in admin_row_buttons(row, i) {
                            let hot = v.hot == item || v.focus == item;
                            let danger = matches!(item, Item::AdminRevoke(_));
                            let bg = if hot {
                                if danger { STATUS_ERR_FILL } else { BG_CTRL_HOT }
                            } else {
                                BG_CTRL
                            };
                            self.rect(bx as f32, y + 36., bw as f32, 24., 4., bg);
                            let cx = bx as f32 + bw as f32 * 0.5;
                            let cy = y + 48.;
                            match item {
                                Item::AdminCopy(_) => {
                                    self.ic_copy(cx, cy, if hot { TEXT } else { MUTE })
                                }
                                Item::AdminReset(_) => {
                                    self.ic_reset(cx, cy, if hot { STATUS_WARN } else { MUTE })
                                }
                                Item::AdminRevoke(_) => {
                                    self.ic_ban(cx, cy, if hot { TEXT } else { STATUS_ERR })
                                }
                                _ => (),
                            }
                        }
                    }
                }

                // Pagination buttons (y = 488..520, r = 4)
                if v.admin_page > 0 {
                    let hot = v.hot == Item::AdminPrev || v.focus == Item::AdminPrev;
                    self.card(
                        16.,
                        488.,
                        86.,
                        32.,
                        4.,
                        if hot { BG_CTRL_HOT } else { BG_CTRL },
                        if v.focus == Item::AdminPrev {
                            ACCENT
                        } else if hot {
                            BORDER_HOT
                        } else {
                            BORDER_CTRL
                        },
                    );
                }
                if start + ADMIN_PER_PAGE < list.len() {
                    let hot = v.hot == Item::AdminNext || v.focus == Item::AdminNext;
                    self.card(
                        318.,
                        488.,
                        86.,
                        32.,
                        4.,
                        if hot { BG_CTRL_HOT } else { BG_CTRL },
                        if v.focus == Item::AdminNext {
                            ACCENT
                        } else if hot {
                            BORDER_HOT
                        } else {
                            BORDER_CTRL
                        },
                    );
                }
            }

            Page::Files => {
                if !v.folder.path.as_os_str().is_empty() {
                    for (item, x) in [(Item::Up, 16.), (Item::Drives, 364.)] {
                        let hot = v.hot == item || v.focus == item;
                        self.card(
                            x,
                            64.,
                            40.,
                            40.,
                            4.,
                            if hot { BG_CTRL_HOT } else { BG_CARD },
                            if v.focus == item {
                                ACCENT
                            } else if hot {
                                BORDER_HOT
                            } else {
                                BORDER_CARD
                            },
                        );
                        let col = if hot { TEXT } else { MUTE };
                        if item == Item::Up {
                            self.ic_up(x + 20., 84., col);
                        } else {
                            self.ic_drive(x + 20., 84., col);
                        }
                    }
                    self.card(64., 64., 292., 40., 4., BG_INPUT, BORDER_CARD);
                }
                self.card(16., 116., 388., 400., 8., BG_CARD, BORDER_CARD);
                for (i, (_, folder)) in v.folder.rows.iter().enumerate() {
                    let y = 124. + i as f32 * 48.;
                    let item = Item::Entry(i);
                    let hot = v.hot == item || v.focus == item;
                    if hot {
                        self.rect(
                            20.,
                            y,
                            380.,
                            44.,
                            4.,
                            if v.focus == item { BG_CTRL } else { BG_CARD_HOT },
                        );
                    }
                    if *folder {
                        self.ic_folder(40., y + 22., if hot { TEXT } else { MUTE });
                    } else {
                        self.ic_gamepad(40., y + 22., ACCENT);
                    }
                }
                if v.folder.offset > 0 {
                    let hot = v.hot == Item::Prev || v.focus == Item::Prev;
                    self.card(
                        16.,
                        540.,
                        80.,
                        40.,
                        4.,
                        if hot { BG_CTRL_HOT } else { BG_CTRL },
                        if v.focus == Item::Prev {
                            ACCENT
                        } else if hot {
                            BORDER_HOT
                        } else {
                            BORDER_CTRL
                        },
                    );
                }
                if v.folder.more {
                    let hot = v.hot == Item::Next || v.focus == Item::Next;
                    self.card(
                        324.,
                        540.,
                        80.,
                        40.,
                        4.,
                        if hot { BG_CTRL_HOT } else { BG_CTRL },
                        if v.focus == Item::Next {
                            ACCENT
                        } else if hot {
                            BORDER_HOT
                        } else {
                            BORDER_CTRL
                        },
                    );
                }
            }
        }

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
    bg_key: Option<bool>,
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
                px(24),
                px(24),
                0,
            );
            let logo_big = LoadImageW(
                GetModuleHandleW(null()),
                1usize as _,
                IMAGE_ICON,
                px(56),
                px(56),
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
    fn ensure_background(&mut self, show_divider: bool) {
        let total = (self.width * self.height) as usize;
        if self.bg_key != Some(show_divider) || self.bg_cache.len() != total {
            self.bg_cache.resize(total, 0);
            let mut surf = Surface {
                px: &mut self.bg_cache,
                width: self.width,
                height: self.height,
                s: self.scale,
            };
            surf.draw_background_only(show_divider);
            self.bg_key = Some(show_divider);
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
                surf.rect(x as f32, y as f32, size as f32, size as f32, 6., BG_CTRL);
            }
            surf.ic_gamepad(
                x as f32 + size as f32 * 0.5,
                y as f32 + size as f32 * 0.5,
                MUTE,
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
            let r = (size as f32 * 0.22).max(5.5);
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
        self.ensure_background(v.page != Page::Activate);
        self.surface().frame(v);

        // Header title & bare logo (zero double-boxing!)
        if v.page == Page::Files {
            self.text("Выбор игры", (48, 0, 220, 48), 15, 600, TEXT, DT_LEFT);
        } else if v.page != Page::Activate {
            self.icon(self.logo, 16, 12, 24, true);
            self.text("RobRoute", (48, 0, 100, 48), 15, 600, TEXT, DT_LEFT);
        }

        match v.page {
            Page::Activate => {
                self.icon(self.logo_big, 182, 92, 56, true);
                self.text("RobRoute", (16, 164, 388, 30), 22, 600, TEXT, DT_CENTER);
                self.text("Ключ доступа", (32, 238, 220, 20), 12, 500, MUTE, DT_LEFT);
                let focused = v.focus == Item::CodeBox;
                if v.code_input.is_empty() {
                    self.text("ROB-XXXX-XXXX", (44, 264, 248, 48), 15, 500, SUBTLE, DT_LEFT);
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface().rect(43., 278., 1.8, 20., 0.9, ACCENT);
                    }
                } else {
                    let tw = self
                        .text(&v.code_input, (0, 0, 248, 48), 15, 600, TEXT, DT_CALCRECT)
                        .min(244);
                    self.text(&v.code_input, (44, 264, 248, 48), 15, 600, TEXT, DT_LEFT);
                    if focused && v.anim.caret_on && !v.activate_busy {
                        self.surface()
                            .rect((44 + tw + 2) as f32, 278., 1.8, 20., 0.9, ACCENT);
                    }
                }
                self.text(
                    "Вставить",
                    (300, 270, 82, 36),
                    12,
                    500,
                    if v.activate_busy { SUBTLE } else { TEXT },
                    DT_CENTER,
                );
                let ready = v.code_input.len() >= 8;
                self.text(
                    if v.activate_busy {
                        "Проверка ключа…"
                    } else {
                        "Активировать"
                    },
                    (32, 328, 356, 48),
                    14,
                    600,
                    if v.activate_busy || !ready {
                        SUBTLE
                    } else {
                        INK_ACCENT
                    },
                    DT_CENTER,
                );
                if !v.activate_err.is_empty() {
                    let col = if v.activate_busy { MUTE } else { STATUS_WARN };
                    self.text(&v.activate_err, (16, 408, 388, 24), 13, 500, col, DT_CENTER);
                }
                self.text(
                    "Ключ привязывается к этому ПК",
                    (16, 552, 388, 20),
                    12,
                    400,
                    SUBTLE,
                    DT_CENTER,
                );
            }

            Page::Home => {
                if let Some(rel) = &v.update {
                    let (banner, col) = if !v.update_err.is_empty() {
                        ("Ошибка обновления".into(), STATUS_WARN)
                    } else if v.update_busy {
                        ("Обновление…".into(), MUTE)
                    } else {
                        (format!("Обновить до {}", rel.version), TEXT)
                    };
                    self.text(&banner, (160, 10, 128, 28), 12, 500, col, DT_CENTER);
                }

                let live = v.mode == Mode::Running && v.ping != u64::MAX;
                let disc = v.discord_enabled();
                let status_label = match v.mode {
                    Mode::Running if v.ping == u64::MAX => "Сервер не отвечает",
                    Mode::Running if v.sent == 0 && v.direct == 0 => {
                        if disc { "Ожидание игры · Discord" } else { "Ожидание игры" }
                    }
                    Mode::Running if v.received == 0 && v.direct == 0 => "Ожидание трафика",
                    Mode::Running if disc => "Подключено · Discord",
                    Mode::Running => "Подключено",
                    Mode::Checking => "Проверка маршрута…",
                    Mode::Stopping => "Отключение…",
                    Mode::WaitingVpn => "Обнаружен другой VPN",
                    Mode::Reconnecting => "Переподключение…",
                    Mode::Error => "Ошибка запуска",
                    Mode::Idle if v.prefs & 32 != 0 => "Автоподключение",
                    Mode::Idle => "Отключено",
                };
                let status_col = if live {
                    TEXT
                } else if v.mode == Mode::Error {
                    STATUS_ERR
                } else if matches!(
                    v.mode,
                    Mode::Checking | Mode::Stopping | Mode::WaitingVpn | Mode::Reconnecting
                ) || (v.mode == Mode::Running && v.ping == u64::MAX)
                {
                    STATUS_WARN
                } else {
                    MUTE
                };
                self.text(status_label, (46, 74, 240, 20), 13, 500, status_col, DT_LEFT);

                // Hero primary figure + single concise contextual subline (zero botsplaining, zero Server duplicate!)
                let (big_text, big_size, big_col, sub) = match v.mode {
                    Mode::Running if v.ping > 0 && v.ping != u64::MAX => {
                        let s = if v.loss_pct > 0 {
                            format!("±{} мс, {}% потерь", v.jitter, v.loss_pct)
                        } else {
                            format!("±{} мс", v.jitter)
                        };
                        (format!("{} мс", v.ping), 32, TEXT, s)
                    }
                    Mode::Running if v.ping == u64::MAX => (
                        "Нет связи".into(),
                        24,
                        STATUS_WARN,
                        "Автоматическое переподключение…".into(),
                    ),
                    Mode::Running => (
                        "Маршрут активен".into(),
                        22,
                        ACCENT,
                        if disc {
                            format!("Запустите {} или Discord", v.game_name())
                        } else {
                            format!("Запустите {}", v.game_name())
                        },
                    ),
                    Mode::WaitingVpn => (
                        "Отключите VPN".into(),
                        22,
                        STATUS_WARN,
                        "Подключение начнётся автоматически".into(),
                    ),
                    Mode::Checking | Mode::Reconnecting | Mode::Stopping => (
                        if v.mode == Mode::Stopping {
                            "Отключение…"
                        } else {
                            "Подключение…"
                        }
                        .into(),
                        22,
                        STATUS_WARN,
                        String::new(),
                    ),
                    Mode::Error => ("Не удалось".into(), 22, STATUS_ERR, v.status.clone()),
                    Mode::Idle => (
                        "— мс".into(),
                        32,
                        SUBTLE,
                        if v.prefs & 32 != 0 {
                            format!("Включится при запуске {}", v.game_name())
                        } else {
                            String::new()
                        },
                    ),
                };
                self.text(&big_text, (32, 98, 256, 38), big_size, 600, big_col, DT_LEFT);
                if !sub.is_empty() {
                    self.text(&sub, (32, 140, 260, 18), 12, 400, MUTE, DT_LEFT);
                }

                // Bento Row 1: Game (left) + Server (right)
                let game_ic = if v.rob() && !self.rob.is_null() {
                    self.rob
                } else {
                    self.other
                };
                self.icon(game_ic, 32, 266, 24, true);
                let gname = v.game_name();
                self.text(&gname, (32, 296, 144, 20), 14, 600, TEXT, DT_LEFT);
                let ghint = games::profile_hint(&v.path);
                if !ghint.is_empty() {
                    self.text(ghint, (32, 316, 148, 18), 11, 400, MUTE, DT_LEFT);
                }

                let srv = v.chosen_server();
                self.text(&srv.name, (232, 296, 144, 20), 14, 600, TEXT, DT_LEFT);
                let srv_sub = if v.selected_server == "auto" && v.mode != Mode::Running {
                    "Автовыбор"
                } else {
                    srv.city.as_str()
                };
                let srv_sub_x = if live && v.ping > 0 { 250 } else { 232 };
                self.text(
                    srv_sub,
                    (srv_sub_x, 316, 388 - srv_sub_x, 18),
                    11,
                    400,
                    MUTE,
                    DT_LEFT,
                );

                // Bento Row 2: DPI Cloak + Anti-Loss ×2 (constant factual subtitles, never "Выключена"!)
                let cloak_on = v.prefs & 16 != 0 || (v.mode == Mode::Running && v.cloaked);
                self.text("Маскировка DPI", (32, 398, 156, 20), 13, 600, TEXT, DT_LEFT);
                self.text(
                    "Обход блокировок",
                    (32, 417, 156, 16),
                    11,
                    400,
                    if cloak_on { MUTE } else { SUBTLE },
                    DT_LEFT,
                );

                let redund_on = v.prefs & 64 != 0 || (v.mode == Mode::Running && v.redundant);
                self.text("Анти-потери ×2", (232, 398, 156, 20), 13, 600, TEXT, DT_LEFT);
                self.text(
                    "Дублирование пакетов",
                    (232, 417, 156, 16),
                    11,
                    400,
                    if redund_on { MUTE } else { SUBTLE },
                    DT_LEFT,
                );

                // Bottom Row: Only Europe (full-width for friends; 2-col Bento Only Europe | Discord for owner)
                if v.can_use_discord() {
                    self.text("Только Европа", (32, 491, 156, 20), 13, 600, TEXT, DT_LEFT);
                    self.text("Discord", (232, 491, 156, 20), 13, 600, TEXT, DT_LEFT);
                } else {
                    self.text("Только Европа", (58, 452, 280, 58), 13, 500, TEXT, DT_LEFT);
                }
            }

            Page::Games => {
                let shown = v.games.len().min(5);
                for (i, g) in v.games.iter().take(shown).enumerate() {
                    let y = 64 + 72 * i as i32;
                    let icon = if games::is_rob_run(g) && !self.rob.is_null() {
                        self.rob
                    } else {
                        self.game_icons.get(i).copied().unwrap_or(null_mut())
                    };
                    self.icon(icon, 32, y + 12, 36, true);
                    let title = games::display_name(g);
                    let hint = games::profile_hint(g);
                    if hint.is_empty() {
                        self.text(&title, (80, y, 284, 60), 14, 600, TEXT, DT_LEFT);
                    } else {
                        self.text(&title, (80, y + 10, 284, 22), 14, 600, TEXT, DT_LEFT);
                        self.text(hint, (80, y + 32, 284, 18), 12, 400, MUTE, DT_LEFT);
                    }
                }
                let by = v.games_browse_y();
                self.text(
                    "Добавить игру…",
                    (80, by, 288, 60),
                    14,
                    500,
                    if v.can_pick_game() { TEXT } else { MUTE },
                    DT_LEFT,
                );
                if !v.can_pick_game() {
                    self.text(
                        "Подождите завершения операции",
                        (16, 504, 388, 20),
                        11,
                        500,
                        STATUS_WARN,
                        DT_CENTER,
                    );
                } else if v.mode == Mode::Running && shown <= 4 {
                    self.text(
                        "Смена игры применяется сразу",
                        (16, 504, 388, 20),
                        11,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                } else if shown <= 4 {
                    self.text(
                        "Через маршрут идёт только выбранная игра",
                        (16, 504, 388, 20),
                        11,
                        400,
                        SUBTLE,
                        DT_CENTER,
                    );
                }
            }

            Page::Servers => {
                self.text("Автовыбор", (70, 74, 290, 22), 14, 600, TEXT, DT_LEFT);
                self.text("Сервер с минимальным пингом", (70, 96, 290, 18), 12, 400, MUTE, DT_LEFT);

                for (i, srv) in v.servers.iter().take(3).enumerate() {
                    let y = 136 + 72 * i as i32;
                    let selected = v.selected_server.eq_ignore_ascii_case(&srv.id);
                    let left_w = if selected { 190 } else { 220 };
                    self.text(&srv.name, (70, y + 10, left_w, 22), 14, 600, TEXT, DT_LEFT);
                    self.text(&srv.city, (70, y + 32, left_w, 18), 12, 400, MUTE, DT_LEFT);
                    if let Some(Some(ms)) = v.server_pings.get(i) {
                        let (ptxt, pcol) = match *ms {
                            0 => ("…".into(), MUTE),
                            u64::MAX => ("Нет ответа".into(), STATUS_ERR),
                            n if n <= 65 => (format!("{n} мс"), STATUS_OK),
                            n => (format!("{n} мс"), STATUS_WARN),
                        };
                        let rx = if selected { 280 } else { 306 };
                        self.text(&ptxt, (rx, y + 18, 82, 24), 13, 600, pcol, DT_RIGHT);
                    }
                }

                // EU Ping Benchmark
                let by = v.servers_bench_y();
                self.text("Тест пинга до Европы", (32, by + 16, 250, 28), 14, 600, TEXT, DT_LEFT);
                self.text(
                    if v.bench_busy { "Замер…" } else { "Замерить" },
                    (296, by + 16, 92, 28),
                    12,
                    500,
                    if v.bench_busy { SUBTLE } else { TEXT },
                    DT_CENTER,
                );
                let (btxt, bcol) = if v.bench_text.is_empty() {
                    ("Сравнение прямого маршрута и сервера", MUTE)
                } else if v.bench_busy
                    || v.bench_text.contains("Нет")
                    || v.bench_text.contains("Ошибка")
                {
                    (v.bench_text.as_str(), STATUS_WARN)
                } else {
                    (v.bench_text.as_str(), TEXT)
                };
                self.text(btxt, (32, by + 50, 356, 22), 12, 400, bcol, DT_LEFT);

                if v.is_admin {
                    let ey = by + 96;
                    self.text("Открыть servers.conf", (70, ey, 310, 56), 13, 500, TEXT, DT_LEFT);
                }
            }

            Page::Settings => {
                for (i, title) in [
                    "Пинг в трее",
                    "Сворачивать в трей при подключении",
                    "Подключать при запуске игры",
                    "Отключать при закрытии игры",
                ]
                .into_iter()
                .enumerate()
                {
                    let ry = 64 + 52 * i as i32;
                    if i == 3 && v.discord_enabled() && (v.prefs & 4 != 0) {
                        self.text(title, (32, ry + 8, 308, 18), 13, 500, TEXT, DT_LEFT);
                        self.text(
                            "На паузе, пока включён Discord",
                            (32, ry + 27, 308, 16),
                            11,
                            400,
                            MUTE,
                            DT_LEFT,
                        );
                    } else {
                        self.text(title, (32, ry, 308, 52), 13, 500, TEXT, DT_LEFT);
                    }
                }

                // Left telemetry card (16..204, y = 284..440)
                self.text("Трафик и память", (32, 298, 156, 20), 13, 600, TEXT, DT_LEFT);
                let tun_val = if v.sent > 0 || v.received > 0 {
                    format!("↑{} ↓{}", v.sent, v.received)
                } else {
                    "—".into()
                };
                for (row_i, (k, val, col)) in [
                    ("Пакеты", tun_val, TEXT),
                    (
                        "Потери",
                        format!("{}%", v.loss_pct),
                        if v.loss_pct > 0 { STATUS_WARN } else { TEXT },
                    ),
                    (
                        "Ошибки",
                        v.lost.to_string(),
                        if v.lost > 0 { STATUS_WARN } else { MUTE },
                    ),
                    (
                        "Память",
                        if v.ram.is_empty() {
                            "—".into()
                        } else {
                            v.ram.clone()
                        },
                        TEXT,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    let ry = 328 + row_i as i32 * 24;
                    self.text(k, (32, ry, 72, 20), 12, 400, MUTE, DT_LEFT);
                    self.text(&val, (104, ry, 84, 20), 12, 500, col, DT_RIGHT);
                }

                // Right profile card (216..404, y = 284..440)
                self.text("Профиль", (232, 298, 156, 20), 13, 600, TEXT, DT_LEFT);
                let owner_name = if v.profile_label.is_empty() {
                    if v.is_admin { "Владелец" } else { "Гость" }
                } else {
                    v.profile_label.as_str()
                };
                self.text(owner_name, (232, 328, 156, 20), 13, 600, TEXT, DT_LEFT);
                let code_txt = if v.profile_code.is_empty() {
                    "Не активирован"
                } else {
                    v.profile_code.as_str()
                };
                self.text(code_txt, (232, 350, 156, 18), 11, 400, MUTE, DT_LEFT);

                let expiring = v.days_left >= 0 && v.days_left <= 3;
                let term_txt = if v.days_left < 0 {
                    "Бессрочно".into()
                } else {
                    format!("Осталось {} дн.", v.days_left)
                };
                if expiring {
                    self.text(&term_txt, (232, 374, 112, 22), 11, 600, STATUS_WARN, DT_CENTER);
                } else {
                    self.text(&term_txt, (232, 376, 156, 20), 12, 500, MUTE, DT_LEFT);
                }
                let ver = format!("Версия {}", env!("CARGO_PKG_VERSION"));
                self.text(&ver, (232, 406, 156, 18), 11, 400, SUBTLE, DT_LEFT);

                // Bottom actions
                let show_key = v.can_select() && !v.is_admin;
                if show_key {
                    self.text("Диагностика", (20, 452, 180, 60), 13, 500, TEXT, DT_CENTER);
                    self.text(
                        "Сменить ключ",
                        (220, 452, 180, 60),
                        13,
                        500,
                        if v.hot == Item::ChangeKey || v.focus == Item::ChangeKey {
                            STATUS_WARN
                        } else {
                            MUTE
                        },
                        DT_CENTER,
                    );
                } else {
                    self.text(
                        "Скопировать диагностику",
                        (56, 452, 324, 60),
                        13,
                        500,
                        TEXT,
                        DT_LEFT,
                    );
                }
            }

            Page::Admin => {
                // 1) Clean capacity summary + honest 3-segment filter bar
                if let Some(d) = &v.admin_data {
                    let cap = format!("Активно: {} из {}", d.active, d.max_active);
                    self.text(&cap, (16, 64, 220, 26), 14, 600, TEXT, DT_LEFT);
                    let on_txt = format!("Онлайн: {}", d.online);
                    if d.online > 0 {
                        let tw = self.text(&on_txt, (0, 0, 164, 26), 13, 500, TEXT, DT_CALCRECT);
                        self.surface()
                            .dot((404 - tw - 10) as f32, 77., 3.5, STATUS_OK);
                    }
                    self.text(
                        &on_txt,
                        (240, 64, 164, 26),
                        13,
                        500,
                        if d.online > 0 { TEXT } else { MUTE },
                        DT_RIGHT,
                    );
                } else {
                    self.text("Ключи доступа", (16, 64, 240, 26), 14, 600, TEXT, DT_LEFT);
                }

                let (all_n, on_n, new_n) = v
                    .admin_data
                    .as_ref()
                    .map(|d| (d.keys.len(), d.online, d.new_count))
                    .unwrap_or((0, 0, 0));
                for (f, label, x, w) in [
                    (0u8, format!("Все ({all_n})"), 18, 127),
                    (1, format!("Онлайн ({on_n})"), 146, 128),
                    (2, format!("Новые ({new_n})"), 275, 127),
                ] {
                    let active = v.admin_filter == f;
                    self.text(
                        &label,
                        (x, 98, w, 32),
                        12,
                        if active { 600 } else { 400 },
                        if active { TEXT } else { MUTE },
                        DT_CENTER,
                    );
                }

                // 2) Create Invite text
                let name_focused = v.focus == Item::AdminName;
                if v.admin_name.is_empty() {
                    self.text("Имя друга…", (44, 156, 222, 32), 13, 400, SUBTLE, DT_LEFT);
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface().rect(43., 164., 1.8, 16., 0.9, ACCENT);
                    }
                } else {
                    let tw = self
                        .text(&v.admin_name, (0, 0, 222, 32), 13, 500, TEXT, DT_CALCRECT)
                        .min(218);
                    self.text(&v.admin_name, (44, 156, 222, 32), 13, 500, TEXT, DT_LEFT);
                    if name_focused && v.anim.caret_on && !v.admin_busy {
                        self.surface()
                            .rect((44 + tw + 2) as f32, 164., 1.8, 16., 0.9, ACCENT);
                    }
                }
                let ready = !v.admin_name.trim().is_empty();
                self.text(
                    if v.admin_busy { "…" } else { "Создать" },
                    (284, 156, 104, 32),
                    13,
                    600,
                    if v.admin_busy || !ready {
                        SUBTLE
                    } else {
                        INK_ACCENT
                    },
                    DT_CENTER,
                );
                for (days, label, x, w) in [
                    (7u32, "7 дн.", 34, 116),
                    (30, "30 дн.", 152, 116),
                    (0, "Бессрочно", 270, 116),
                ] {
                    let active = v.admin_days == days;
                    self.text(
                        label,
                        (x, 200, w, 32),
                        12,
                        if active { 600 } else { 400 },
                        if active { TEXT } else { MUTE },
                        DT_CENTER,
                    );
                }

                // 3) 3 Clean Friend Key Cards (no avatar circles -> generous space for name & code!)
                let list = v.admin_filtered_keys();
                let start = v.admin_page * ADMIN_PER_PAGE;
                if v.admin_data.is_none() {
                    let msg = if !v.admin_err.is_empty() {
                        v.admin_err.as_str()
                    } else {
                        "Загрузка…"
                    };
                    self.text(
                        msg,
                        (16, 340, 388, 28),
                        13,
                        500,
                        if !v.admin_err.is_empty() {
                            STATUS_WARN
                        } else {
                            MUTE
                        },
                        DT_CENTER,
                    );
                } else if list.is_empty() {
                    self.text("Ключей нет", (16, 340, 388, 28), 13, 400, MUTE, DT_CENTER);
                }
                for (i, row) in list.iter().skip(start).take(ADMIN_PER_PAGE).enumerate() {
                    let y = 256 + 76 * i as i32;
                    let name = if row.label.is_empty() {
                        "Без имени"
                    } else {
                        row.label.as_str()
                    };

                    // Right-aligned borderless status/term label
                    let term = if row.days_left < 0 {
                        "Бессрочно".into()
                    } else {
                        format!("{} дн.", row.days_left)
                    };
                    let (tag_txt, tag_bg, tag_ink) = if row.status == "new" {
                        (format!("Новый · {term}"), Some(STATUS_INFO_BG), STATUS_INFO)
                    } else if row.status == "revoked" {
                        ("Отозван".into(), Some(STATUS_ERR_BG), STATUS_ERR)
                    } else if row.status == "expired" {
                        ("Истёк".into(), Some(STATUS_WARN_BG), STATUS_WARN)
                    } else {
                        (term, None, MUTE)
                    };
                    let tw = (self
                        .text(&tag_txt, (0, 0, 150, 20), 11, 500, tag_ink, DT_CALCRECT)
                        + if tag_bg.is_some() { 14 } else { 2 })
                    .clamp(54, 146);
                    let tx = 388 - tw;
                    if let Some(bg) = tag_bg {
                        self.surface()
                            .rect(tx as f32, (y + 11) as f32, tw as f32, 20., 4., bg);
                    }
                    self.text(
                        &tag_txt,
                        (tx, y + 11, tw, 20),
                        11,
                        500,
                        tag_ink,
                        if tag_bg.is_some() { DT_CENTER } else { DT_RIGHT },
                    );

                    // Friend name (aligned at x = 32, or x = 44 after real-state online dot)
                    let name_x = if row.online { 44 } else { 32 };
                    let name_w = (tx - name_x - 8).max(110);
                    let title_col = if row.status == "revoked" || row.status == "expired" {
                        MUTE
                    } else {
                        TEXT
                    };
                    self.text(name, (name_x, y + 10, name_w, 22), 14, 600, title_col, DT_LEFT);

                    let confirming = v.admin_confirm.as_ref().is_some_and(|c| match c {
                        AdminPendingConfirm::Reset(code) | AdminPendingConfirm::Revoke(code) => {
                            code == &row.code
                        }
                    });
                    let btns = admin_row_buttons(row, i);
                    let code_right = if confirming {
                        228
                    } else {
                        btns.first().map(|(_, x, _)| x - 10).unwrap_or(388)
                    };
                    let code_w = (code_right - 32).max(110);
                    self.text(&row.code, (32, y + 38, code_w, 20), 12, 400, MUTE, DT_LEFT);

                    if confirming {
                        let prompt = match &v.admin_confirm {
                            Some(AdminPendingConfirm::Reset(_)) => "Сбросить ПК?",
                            _ => "Отозвать?",
                        };
                        self.text(prompt, (236, y + 36, 114, 24), 11, 600, TEXT, DT_CENTER);
                        self.text("×", (354, y + 36, 34, 24), 14, 600, TEXT, DT_CENTER);
                    } else {
                        for (item, x, w) in btns {
                            if matches!(item, Item::AdminExtend(_)) {
                                let hot = v.hot == item || v.focus == item;
                                self.text(
                                    "+30 дн.",
                                    (x, y + 36, w, 24),
                                    11,
                                    500,
                                    if hot { TEXT } else { MUTE },
                                    DT_CENTER,
                                );
                            }
                        }
                    }
                }

                // Pagination footer (y = 488..520)
                if list.len() > ADMIN_PER_PAGE {
                    if v.admin_page > 0 {
                        self.text("Назад", (16, 488, 86, 32), 12, 500, TEXT, DT_CENTER);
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
                        self.text("Далее", (318, 488, 86, 32), 12, 500, TEXT, DT_CENTER);
                    }
                }
            }

            Page::Files => {
                let f = &v.folder;
                let highlight = |i| {
                    if i == v.hot || i == v.focus {
                        TEXT
                    } else {
                        0xd8dfe9
                    }
                };
                if f.path.as_os_str().is_empty() {
                    self.text("Этот компьютер", (16, 64, 388, 40), 14, 600, TEXT, DT_LEFT);
                } else {
                    self.text(
                        &f.path.to_string_lossy(),
                        (74, 64, 272, 40),
                        12,
                        400,
                        MUTE,
                        DT_LEFT | DT_PATH_ELLIPSIS,
                    );
                }
                if f.rows.is_empty() {
                    self.text(
                        if f.error {
                            "Нет доступа к папке"
                        } else {
                            "Нет папок и .exe"
                        },
                        (16, 290, 388, 36),
                        13,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                for (i, (path, _)) in f.rows.iter().enumerate() {
                    let y = 124 + 48 * i as i32;
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    self.text(
                        &name,
                        (60, y, 328, 44),
                        13,
                        500,
                        highlight(Item::Entry(i)),
                        DT_LEFT,
                    );
                }
                if f.more || f.offset > 0 {
                    self.text(
                        &format!("{}–{}", f.offset + 1, f.offset + f.rows.len()),
                        (104, 540, 212, 40),
                        12,
                        400,
                        MUTE,
                        DT_CENTER,
                    );
                }
                if f.offset > 0 {
                    self.text("Назад", (16, 540, 80, 40), 12, 500, highlight(Item::Prev), DT_CENTER);
                }
                if f.more {
                    self.text("Далее", (324, 540, 80, 40), 12, 500, highlight(Item::Next), DT_CENTER);
                }
            }
        }

        // Bottom tab bar labels
        if v.has_dock() {
            let n = v.dock_count();
            let slot_w = 388.0 / n as f32;
            let active_idx = dock_index_for(v.page);
            let labels = ["Главная", "Игры", "Серверы", "Настройки", "Админ"];
            for (idx, lbl) in labels.iter().take(n).enumerate() {
                let active = active_idx == Some(idx);
                let hot = v.hot == Item::Dock(idx as u8) || v.focus == Item::Dock(idx as u8);
                let x = (16. + idx as f32 * slot_w).round() as i32;
                let w = slot_w.round() as i32;
                self.text(
                    lbl,
                    (x, 574, w, 16),
                    10,
                    if active { 600 } else { 400 },
                    if active {
                        TEXT
                    } else if hot {
                        0xc8d0dc
                    } else {
                        MUTE
                    },
                    DT_CENTER,
                );
            }
        }

        // Clean Z-ordered inline toast drawn LAST (r = 4..8, flat calm surface)
        if !v.anim.inline_toast.is_empty() {
            let (border, fill, ink) = if v.anim.inline_toast_warn {
                (STATUS_WARN_BD, STATUS_WARN_BG, STATUS_WARN)
            } else {
                (ACCENT_BORDER, ACCENT_SUBTLE, TEXT)
            };
            let (tx, ty, tw, th, tr) = match v.page {
                Page::Admin => (16., 488., 388., 32., 4.),
                Page::Settings => (16., 452., 388., 60., 8.),
                Page::Home => (32., 192., 356., 34., 6.),
                Page::Servers => (16., 64., 388., 60., 8.),
                _ => (16., 64., 388., 36., 6.),
            };
            self.surface().card(tx, ty, tw, th, tr, fill, border);
            self.text(
                &v.anim.inline_toast,
                (tx as i32 + 12, ty as i32, tw as i32 - 24, th as i32),
                12,
                500,
                ink,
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
        v.allow_discord = true;
        v.profile_code = "ADM-TEST-0001".into();
        v.profile_label = "Владелец".into();
        v.ram = "5.5 МБ".into();
        let mut c = Canvas::new(dpi, &v).unwrap();
        assert!(!c.logo.is_null());
        if Path::new(STEAM_ICON).is_file() {
            assert!(!c.rob.is_null())
        }
        assert_eq!(
            v.hit(c.logical(c.px(340)), c.logical(c.px(118))),
            Item::Power
        );
        assert_eq!(v.hit(100, 300), Item::Game);
        assert_eq!(v.hit(300, 300), Item::HomeServer);
        c.draw(&v);
        preview(&mut c, "idle", dpi);
        let knob_px = (c.px(117) * c.width + c.px(365)) as usize;
        let off = c.surface().px[knob_px];

        v.mode = Mode::WaitingVpn;
        v.status = "Отключите другой VPN".into();
        c.draw(&v);
        preview(&mut c, "guard", dpi);

        v.mode = Mode::Running;
        v.sent = 1247;
        v.received = 983;
        v.ping = 41;
        v.jitter = 1;
        v.cloaked = true;
        v.redundant = true;
        v.prefs |= 8 | 16 | 32 | 64 | 128;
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
        c.draw(&v);
        preview(&mut c, "games", dpi);

        // Servers page
        v.page(Page::Servers);
        v.server_pings = vec![Some(41)];
        v.bench_text = "Напрямую 132 мс, сервер 43 мс".into();
        c.draw(&v);
        preview(&mut c, "servers", dpi);

        // Settings page
        v.page(Page::Settings);
        c.draw(&v);
        preview(&mut c, "settings", dpi);

        // Admin page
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

        // Friend (non-admin) Settings view: 4-tab dock, expiring-soon tag, split ChangeKey action
        v.is_admin = false;
        v.allow_discord = false;
        v.prefs &= !128;
        v.anim = Anim::new(v.prefs);
        v.profile_code = "ROB-7X9K-M2Q4".into();
        v.profile_label = "Дима".into();
        v.days_left = 2;
        v.page(Page::Settings);
        assert_eq!(v.dock_count(), 4);
        assert_eq!(v.hit(100, 480), Item::CopyDiag);
        assert_eq!(v.hit(300, 480), Item::ChangeKey);
        c.draw(&v);
        preview(&mut c, "friend-settings", dpi);

        // Friend Home with Update pill (verifies full-width Only Europe row, NO Discord tile!)
        v.idle();
        v.page(Page::Home);
        assert_eq!(v.hit(300, 485), Item::Eu);
        v.update = Some(updater::ReleaseInfo {
            version: "2.4.0".into(),
            size: 720_000,
            sha256: "0".repeat(64),
            sig: "0".repeat(128),
            notes: String::new(),
        });
        assert_eq!(v.hit(220, 24), Item::UpdateBanner);
        c.draw(&v);
        preview(&mut c, "home-update", dpi);

        // Owner Settings with Discord ON (verifies quiet auto-disconnect pause subtitle!)
        v.is_admin = true;
        v.allow_discord = true;
        v.profile_code = "ADM-TEST-0001".into();
        v.profile_label = "Владелец".into();
        v.days_left = -1;
        v.prefs |= 4 | 128;
        v.anim = Anim::new(v.prefs);
        v.update = None;
        v.page(Page::Settings);
        c.draw(&v);
        preview(&mut c, "owner-settings-discord", dpi);
    }
}
