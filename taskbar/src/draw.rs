use super::*;
use tiny_skia::{
    Color, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path,
    PathBuilder, Pixmap, PixmapMut, PixmapPaint, Point, SpreadMode, Stroke, Transform,
};
pub const REDRAW: u32 = WM_APP + 13;
pub const MORE: i32 = -2;
pub const TRAY: i32 = 1;
pub fn margin(u: i32) -> i32 {
    u / 5
}
pub fn height(u: i32) -> i32 {
    u * 8 / 7
}
pub(crate) fn color(rgb: u32, a: u8) -> Color {
    Color::from_rgba8(rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, a)
}
pub(crate) fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w.min(h) * 0.5);
    let k = r * 0.5522848;
    let mut p = PathBuilder::new();
    let (b, d) = (x + w, y + h);
    p.move_to(x + r, y);
    p.line_to(b - r, y);
    p.cubic_to(b - r + k, y, b, y + r - k, b, y + r);
    p.line_to(b, d - r);
    p.cubic_to(b, d - r + k, b - r + k, d, b - r, d);
    p.line_to(x + r, d);
    p.cubic_to(x + r - k, d, x, d - r + k, x, d - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish().unwrap()
}
pub(crate) fn fill(p: &mut PixmapMut, path: &Path, c: Color) {
    let mut paint = Paint::default();
    paint.set_color(c);
    p.fill_path(
        path,
        &paint,
        Default::default(),
        Transform::identity(),
        None,
    );
}
pub(crate) fn gradient(p: &mut PixmapMut, path: &Path, stops: Vec<GradientStop>) {
    gradient_with_mode(p, path, stops, tiny_skia::BlendMode::SourceOver);
}
fn gradient_with_mode(
    p: &mut PixmapMut,
    path: &Path,
    stops: Vec<GradientStop>,
    blend_mode: tiny_skia::BlendMode,
) {
    let b = path.bounds();
    let paint = Paint {
        blend_mode,
        shader: LinearGradient::new(
            Point::from_xy(0., b.top()),
            Point::from_xy(0., b.bottom()),
            stops,
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap(),
        ..Default::default()
    };
    p.fill_path(
        path,
        &paint,
        Default::default(),
        Transform::identity(),
        None,
    );
}
pub(crate) fn edge(p: &mut PixmapMut, path: &Path, c: Color, width: f32) {
    let mut paint = Paint::default();
    paint.set_color(c);
    p.stroke_path(
        path,
        &paint,
        &Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );
}
type Key = (i32, i32, i32, u8, style::Palette, i32);
pub struct Canvas {
    pub key: Key,
    base: Pixmap,
    frame: surface::Surface,
}
impl Canvas {
    pub unsafe fn new(key: Key) -> Option<Self> {
        let base = backdrop(key)?;
        let frame = surface::Surface::new(base.width() as _, base.height() as _)?;
        Some(Self { key, base, frame })
    }
}
// Bake the soft shadow, rim light and tint once per size/appearance change.
fn backdrop((width, u, r, a, palette, body): Key) -> Option<Pixmap> {
    let m = margin(u);
    let mut base = Pixmap::new((width + 2 * m) as _, (body + 2 * m) as _)?;
    let mut p = base.as_mut();
    let (m, w, h, r) = (m as f32, width as f32, body as f32, r as f32);
    for i in (1..=14).rev() {
        let d = i as f32 * m / 20.;
        fill(
            &mut p,
            &rounded(m - d, m - d + m * 0.27, w + d * 2., h + d * 2., r + d),
            color(0x030917, ((16 - i) as u16 * a as u16 / 255) as u8),
        );
    }
    let path = rounded(m, m, w, h, r);
    // Replace the shadow under the body so the preset is the actual background alpha.
    gradient_with_mode(
        &mut p,
        &path,
        vec![
            GradientStop::new(0., color(palette.top, a)),
            GradientStop::new(0.34, color(palette.middle, a)),
            GradientStop::new(1., color(palette.bottom, a)),
        ],
        tiny_skia::BlendMode::Source,
    );
    edge(
        &mut p,
        &rounded(m + 0.6, m + 0.6, w - 1.2, h - 1.2, (r - 0.6).max(0.)),
        color(palette.ink, (a as u16 * 70 / 255) as u8),
        1.15,
    );
    Some(base)
}
fn slot(x: i32, width: i32, u: i32, offset: i32) -> i32 {
    let x = x - u / 4;
    if x < 0 || x >= (width - u / 2) / u * u {
        return -1;
    }
    let col = x / u;
    if col == 0 {
        0
    } else if col == (width - u / 2) / u - 1 {
        TRAY
    } else {
        col + 1 + offset
    }
}
fn tray_button(p: &mut PixmapMut, cx: f32, cy: f32, u: f32, open: bool, hot: bool, ink: u32) {
    let d = u * 0.66;
    let path = rounded(cx - d / 2., cy - d / 2., d, d, d * 0.24);
    gradient(
        p,
        &path,
        vec![
            GradientStop::new(0., color(0xb1d9ff, if hot { 82 } else { 40 })),
            GradientStop::new(1., color(0x8eb4ef, if hot { 42 } else { 14 })),
        ],
    );
    edge(p, &path, color(0xcce7ff, if hot { 128 } else { 66 }), 1.15);
    let s = if open { 1. } else { -1. };
    let mut arrow = PathBuilder::new();
    arrow.move_to(cx - u * 0.115, cy + s * u * 0.054);
    arrow.line_to(cx, cy - s * u * 0.054);
    arrow.line_to(cx + u * 0.115, cy + s * u * 0.054);
    edge(p, &arrow.finish().unwrap(), color(ink, 255), u * 0.036);
}
fn start(p: &mut PixmapMut, x: f32, y: f32, s: f32) {
    let gap = (s * 0.045).max(1.5);
    let side = (s - gap) / 2.;
    for i in 0..4 {
        let path = rounded(
            x + (i % 2) as f32 * (side + gap),
            y + (i / 2) as f32 * (side + gap),
            side,
            side,
            1.4,
        );
        let (a, b) = [
            (0x7ccaff, 0x3896ff),
            (0x54baff, 0x2471f3),
            (0x5aaeff, 0x227af9),
            (0x338bff, 0x105cf5),
        ][i];
        gradient(
            p,
            &path,
            vec![
                GradientStop::new(0., color(a, 255)),
                GradientStop::new(1., color(b, 255)),
            ],
        );
    }
}

impl State {
    // Left-click keeps the generous slot target. On right-click gaps between
    // icons and padding above/below them belong to the Dock itself.
    pub fn context_target(&self, x: i32, y: i32) -> i32 {
        let u = self.unit;
        let m = margin(u);
        let id = self.hit(x);
        let radius = if id == TRAY || id == self.zoomed && self.growth > 0 {
            u * 37 / 100
        } else {
            u * 32 / 100
        };
        let dx = (x - m - u / 4).rem_euclid(u) - u / 2;
        let dy = y - m - self.body_height() / 2;
        if dx.abs() <= radius && dy.abs() <= radius {
            id
        } else {
            -1
        }
    }
    pub fn inside(&self, x: i32, y: i32) -> bool {
        let m = margin(self.unit);
        let Some(canvas) = &self.canvas else {
            return false;
        };
        let r = canvas.key.2;
        let dx = (m + r - x).max(x + 1 - (m + self.width - r)).max(0);
        let dy = (m + r - y).max(y + 1 - (m + self.body_height() - r)).max(0);
        dx * dx + dy * dy <= r * r
    }
    pub fn hit(&self, x: i32) -> i32 {
        let id = slot(x - margin(self.unit), self.width, self.unit, self.offset);
        if id >= 2 && id - 2 == self.offset + self.visible {
            MORE
        } else {
            id
        }
    }
    pub unsafe fn paint(&mut self, h: HWND) {
        if let Some(mut canvas) = self.canvas.take() {
            let b = &canvas.base;
            let bytes = canvas.frame.bytes();
            bytes.copy_from_slice(b.data());
            if let Some(mut p) = PixmapMut::from_bytes(bytes, b.width(), b.height()) {
                self.content(&mut p, GetForegroundWindow());
            }
            if !canvas.frame.show(h) {
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            self.canvas = Some(canvas);
        }
    }
    fn content(&self, p: &mut PixmapMut, active: HWND) {
        let u = self.unit;
        let m = margin(u);
        let h = self.body_height();
        let cy = (m + h / 2) as f32;
        let step = u as f32;
        for col in 0..(self.width - u / 2) / u {
            let left = m + u / 4 + col * u;
            let i = self.hit(left + u / 2);
            let cx = (left + u / 2) as f32;
            if i == TRAY || (i >= 2 && i == self.apps.pins.len() as i32 + 2) {
                fill(
                    p,
                    &rounded(left as f32, cy - step * 0.275, 1.3, step * 0.55, 0.6),
                    color(self.palette.ink, 98),
                );
            }
            if i == TRAY {
                tray_button(
                    p,
                    cx,
                    cy,
                    step,
                    self.expanded,
                    i == self.hover || self.expanded,
                    self.palette.ink,
                );
                continue;
            }
            let t = if i == self.zoomed {
                self.growth as f32 / 6.
            } else {
                0.
            };
            let t = t * t * (3. - 2. * t);
            if i == self.hover {
                fill(
                    p,
                    &rounded(
                        cx - step * 0.425,
                        cy - step * 0.45,
                        step * 0.85,
                        step * 0.86,
                        step * 0.19,
                    ),
                    color(self.palette.ink, 24),
                );
            }
            if i == MORE {
                for dx in [-0.16, 0., 0.16] {
                    let dot = PathBuilder::from_circle(cx + step * dx, cy, (step * 0.045).max(1.5))
                        .unwrap();
                    fill(p, &dot, color(self.palette.ink, 245));
                }
                continue;
            }
            let s = (step * (0.5625 + t * 0.13)).round();
            let x = (cx - s / 2.).round();
            let y = (cy - s / 2. - step * 0.055 * t).round();
            if i == 0 {
                start(p, x, y, s);
                continue;
            }
            let Some(app) = self.apps.list.get((i - 2) as usize) else {
                continue;
            };
            if let Some(icon) = self.apps.icons.get(&app.path) {
                let scale = s / icon.width() as f32;
                let transform = Transform::from_row(scale, 0., 0., scale, x, y);
                p.draw_pixmap(
                    0,
                    0,
                    icon.as_ref(),
                    &PixmapPaint {
                        quality: FilterQuality::Bilinear,
                        ..Default::default()
                    },
                    transform,
                    None,
                );
            }
            if !app.hwnd.is_null() {
                let current = app.hwnd == active;
                let dot = if current {
                    (step * 0.052).max(3.)
                } else {
                    (step * 0.084).max(4.)
                };
                let len = if current { step * 0.32 } else { dot };
                let indicator = rounded(
                    cx - len / 2.,
                    (m + h) as f32 - (step * 0.15).min((h as f32 - step * 0.68) / 2.) - dot / 2.,
                    len,
                    dot,
                    dot / 2.,
                );
                fill(
                    p,
                    &indicator,
                    color(
                        if current {
                            self.palette.accent
                        } else {
                            self.palette.ink
                        },
                        255,
                    ),
                );
            }
        }
        if self.drag >= 2 && self.hover >= 2 && self.drag != self.hover {
            let col = (self.hover.min(self.apps.pins.len() as i32 + 2) - 1 - self.offset).max(1);
            fill(
                p,
                &rounded(
                    (m + u / 4 + col * u) as f32,
                    cy - step * 0.36,
                    2.,
                    step * 0.72,
                    1.,
                ),
                color(0x59e5ff, 255),
            );
        }
    }
}
#[test]
fn background_has_translucent_edges_and_opaque_foreground() {
    let mut b = backdrop((450, 60, 16, 190, style::DARK, height(60))).unwrap();
    assert_eq!(b.pixel(0, 0).unwrap().alpha(), 0);
    assert_eq!(b.pixel(40, 40).unwrap().alpha(), 190);
    assert_eq!(
        backdrop((450, 60, 16, 89, style::DARK, height(60)))
            .unwrap()
            .pixel(40, 40)
            .unwrap()
            .alpha(),
        89
    );
    start(&mut b.as_mut(), 30., 30., 36.);
    assert_eq!(b.pixel(40, 40).unwrap().alpha(), 255);
    assert!(b.pixel(40, 40).unwrap().red() > b.pixel(40, 40).unwrap().blue());
}
#[test]
fn scroll_only_changes_apps() {
    for offset in [0, 5, 23] {
        assert_eq!(slot(10, 570, 60, offset), -1);
        assert_eq!(slot(45, 570, 60, offset), 0);
        assert_eq!(slot(105, 570, 60, offset), offset + 2);
        assert_eq!(slot(525, 570, 60, offset), TRAY);
        assert_eq!(slot(565, 570, 60, offset), -1);
    }
}
