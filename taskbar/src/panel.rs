use super::*;
use crate::draw::{color, edge, fill, gradient, rounded};
use tiny_skia::{FilterQuality, GradientStop, Pixmap, PixmapMut, PixmapPaint, Transform};

const BUTTON: usize = usize::MAX - 16;
const POWER: usize = BUTTON + 8;
enum Content {
    Opacity {
        value: i32,
        original: u8,
        drag: bool,
    },
    Start(launcher::Launcher),
    Windows(window_picker::Picker),
    Tray(Vec<tray::Item>),
}
pub struct Panel {
    pub hwnd: HWND,
    watch: Option<dismiss::Watch>,
    arrow: Option<i32>,
    tip: tooltip::Tip,
    power: bool,
    pressed: Option<usize>,
    buttons: Vec<commands::Command>,
    palette: style::Palette,
    content: Content,
    frame: surface::Surface,
    width: i32,
    height: i32,
    pad: i32,
    cell: i32,
    cols: i32,
    hover: Option<usize>,
    english: bool,
}
pub const CLOSE: u32 = WM_APP + 22;
pub unsafe extern "system" fn proc(h: HWND, m: u32, p: usize, l: isize) -> isize {
    if m == WM_ACTIVATE && p & 65535 == WA_INACTIVE as usize || m == WM_CLOSE {
        PostMessageW(
            WINDOW.load(Ordering::Relaxed) as HWND,
            CLOSE,
            h as usize,
            (m == WM_ACTIVATE) as isize,
        );
        return 0;
    }
    let result = STATE.with(|s| s.try_borrow_mut().ok()?.as_mut()?.panel_event(h, m, p, l));
    result.unwrap_or_else(|| DefWindowProcW(h, m, p, l))
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            drop(self.watch.take());
            drop(std::mem::take(&mut self.tip));
            DestroyWindow(self.hwnd);
        }
    }
}
impl Panel {
    pub fn picker_index(&self) -> Option<usize> {
        match &self.content {
            Content::Windows(list) => Some(list.index),
            _ => None,
        }
    }
    pub fn more(&self) -> bool {
        self.arrow.is_some() && self.picker_index().is_none()
    }
    pub fn stale_apps(&self, dock: &apps::Apps, visible: std::ops::Range<usize>) -> bool {
        if let Content::Windows(w) = &self.content {
            return w.stale(dock, visible);
        }
        matches!(&self.content,Content::Start(list) if list.overflow && !list.matches_hidden(dock,visible))
    }
    pub fn context_open(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.context.is_some())
    }
    pub fn tray(&self) -> bool {
        matches!(self.content, Content::Tray(_))
    }
    fn power_origin(&self) -> (i32, i32) {
        (
            self.width - self.pad - 4 * self.cell,
            self.height - self.pad - 4 * self.cell - self.pad / 2,
        )
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if self.power {
            let (left, top) = self.power_origin();
            return (x >= left && x < self.width - self.pad && y >= top && y < top + 3 * self.cell)
                .then(|| POWER + ((y - top) / self.cell) as usize);
        }
        let (x, y) = (x - self.pad, y - self.pad);
        if x < 0 || x >= self.width - 2 * self.pad || y < 0 || y >= self.height - 2 * self.pad {
            return None;
        }
        match &self.content {
            Content::Opacity { .. } => None,
            Content::Windows(list) => {
                let row = (y / self.cell) as usize;
                (row < list.rows()).then_some(list.top + row)
            }
            Content::Tray(items) => {
                let i = ((y / self.cell) * self.cols + x / self.cell) as usize;
                (i < items.len()).then_some(i)
            }
            Content::Start(apps) => {
                if !self.buttons.is_empty() && y >= self.height - 2 * self.pad - self.cell {
                    return Some(
                        BUTTON
                            + (x * self.buttons.len() as i32 / (self.width - 2 * self.pad))
                                as usize,
                    );
                }
                let row = y / self.cell - i32::from(!apps.overflow);
                if row < 0 || row >= apps.rows() as i32 {
                    return None;
                }
                let index = apps.top + row as usize;
                (index < apps.len()).then_some(index)
            }
        }
    }
    unsafe fn paint(&mut self) {
        let (w, h, c, d) = (self.width, self.height, self.cell, self.pad);
        let mut labels = vec![];
        let label = |zh: &str, en: &str| {
            if self.english {
                en.to_string()
            } else {
                zh.to_string()
            }
        };
        let (px, py) = self.power_origin();
        let buf = self.frame.bytes();
        buf.fill(0);
        let mut p = PixmapMut::from_bytes(buf, w as _, h as _).unwrap();
        let tail = if self.arrow.is_some() { d * 2 / 3 } else { 0 };
        let path = rounded(
            1.,
            1.,
            (w - 2) as f32,
            (h - tail - 2) as f32,
            d as f32 * 1.4,
        );
        gradient(
            &mut p,
            &path,
            vec![
                GradientStop::new(0., color(self.palette.top, 254)),
                GradientStop::new(1., color(self.palette.bottom, 254)),
            ],
        );
        edge(&mut p, &path, color(0xb6d3ef, 100), 1.25);
        if let Some(cx) = self.arrow {
            let mut triangle = tiny_skia::PathBuilder::new();
            let y = (h - tail - 3) as f32;
            triangle.move_to((cx - tail - 2) as f32, y);
            triangle.line_to(cx as f32, (h - 1) as f32);
            triangle.line_to((cx + tail + 2) as f32, y);
            triangle.close();
            fill(
                &mut p,
                &triangle.finish().unwrap(),
                color(self.palette.bottom, 255),
            );
        }
        match &mut self.content {
            Content::Opacity { value, .. } => {
                labels.push((
                    format!("{}    {}%", label("Dock 不透明度", "Dock opacity"), value),
                    d * 2,
                    d,
                    w - d,
                    d + c,
                ));
                let track = (w - 4 * d) as f32;
                let y = (d + c + c / 2) as f32;
                let x = track * (*value as f32 / 100.);
                fill(
                    &mut p,
                    &rounded((2 * d) as f32, y - 2., track, 4., 2.),
                    color(self.palette.ink, 64),
                );
                if x > 0. {
                    fill(
                        &mut p,
                        &rounded((2 * d) as f32, y - 2., x, 4., 2.),
                        color(self.palette.accent, 255),
                    );
                }
                let r = c as f32 / 6.;
                fill(
                    &mut p,
                    &rounded((2 * d) as f32 + x - r, y - r, r * 2., r * 2., r),
                    color(self.palette.ink, 255),
                );
            }
            Content::Windows(list) => {
                let active = GetForegroundWindow();
                for row in 0..list.rows() {
                    let i = list.top + row;
                    let item = &list.windows[i];
                    let y = d + row as i32 * c;
                    if self.hover == Some(i) {
                        highlight(&mut p, self.palette.ink, d, y, w - 2 * d, c);
                    }
                    if item.hwnd == active {
                        fill(
                            &mut p,
                            &rounded(
                                d as _,
                                (y + c / 4) as _,
                                (d / 4).max(3) as _,
                                (c / 2) as _,
                                2.,
                            ),
                            color(self.palette.ink, 224),
                        );
                    }
                    if let Some(img) = &list.icon {
                        icon(&mut p, img, d + c / 2, y + c / 2, c * 3 / 5);
                    }
                    labels.push((item.title.clone(), d + c, y, w - d * 2, y + c));
                }
                if list.windows.len() > list.rows() {
                    let track = c * list.rows() as i32;
                    let thumb = (track * list.rows() as i32 / list.windows.len() as i32).max(12);
                    let y = d
                        + (track - thumb) * list.top as i32
                            / (list.windows.len() - list.rows()) as i32;
                    fill(
                        &mut p,
                        &rounded((w - d / 2 - 2) as _, y as _, 3., thumb as _, 1.5),
                        color(self.palette.ink, 135),
                    );
                }
            }
            Content::Tray(items) => {
                for (i, item) in items.iter().enumerate() {
                    let x = d + i as i32 % self.cols * c;
                    let y = d + i as i32 / self.cols * c;
                    if self.hover == Some(i) {
                        highlight(&mut p, self.palette.ink, x, y, c, c);
                    }
                    icon(&mut p, &item.image, x + c / 2, y + c / 2, c * 4 / 5);
                }
                let title = self
                    .hover
                    .and_then(|i| items.get(i))
                    .map(|t| t.name.lines().next().unwrap_or_default().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| label("通知区域", "Notification area"));
                labels.push((title, d, h - d - c / 2, w - d, h - d));
            }
            Content::Start(apps) => {
                if !apps.overflow {
                    let title = if apps.query.is_empty() {
                        label("输入应用名称搜索", "Type to search apps")
                    } else {
                        apps.query.clone()
                    };
                    highlight(&mut p, self.palette.ink, d, d, w - 2 * d, c);
                    labels.push((title, d * 2, d, w - 2 * d, d + c));
                }
                let current = self.hover.filter(|n| *n < BUTTON).unwrap_or(apps.selected);
                for row in 0..apps.rows() {
                    let i = apps.top + row;
                    let y = d + (row as i32 + i32::from(!apps.overflow)) * c;
                    let Some((name, img)) = apps.row(i) else {
                        break;
                    };
                    if current == i {
                        highlight(&mut p, self.palette.ink, d, y, w - 2 * d, c)
                    }
                    if let Some(image) = img {
                        icon(&mut p, image, d + c / 2, y + c / 2, c * 2 / 3)
                    }
                    labels.push((name.to_owned(), d + c, y, w - d * 2, y + c));
                }
                let status = if apps.len() == 0 {
                    label("没有匹配的应用", "No matching apps")
                } else {
                    format!(
                        "{}   ·   {} / {}",
                        label("应用", "Apps"),
                        current + 1,
                        apps.len()
                    )
                };
                let end = if self.buttons.is_empty() {
                    h - d
                } else {
                    h - d - c
                };
                if !apps.overflow {
                    labels.push((status, 2 * d, end - c / 2, w - 2 * d, end));
                } else if apps.len() > apps.rows() {
                    let track = c * apps.rows() as i32;
                    let thumb = (track * apps.rows() as i32 / apps.len() as i32).max(12);
                    let y =
                        d + (track - thumb) * apps.top as i32 / (apps.len() - apps.rows()) as i32;
                    fill(
                        &mut p,
                        &rounded((w - d / 2 - 2) as _, y as _, 3., thumb as _, 1.5),
                        color(self.palette.ink, 135),
                    );
                }
                let count = self.buttons.len() as i32;
                for (i, cmd) in self.buttons.iter().enumerate() {
                    let x = d + (w - 2 * d) * i as i32 / count;
                    let right = d + (w - 2 * d) * (i as i32 + 1) / count;
                    if self.hover == Some(BUTTON + i)
                        || (self.power && *cmd == commands::Command::Power)
                    {
                        highlight(&mut p, self.palette.ink, x + 2, end, right - x - 4, c);
                    }
                    glyphs::draw(
                        &mut p,
                        *cmd,
                        self.palette.ink,
                        (x + right) / 2,
                        end + c / 2,
                        c,
                    );
                }
                if self.power {
                    for (_, _, _, right, bottom) in &mut labels {
                        if *bottom > py - d / 2 {
                            *right = px - d;
                        }
                    }
                    let menu = rounded(
                        px as _,
                        (py - d / 3) as _,
                        (4 * c) as _,
                        (3 * c + 2 * (d / 3)) as _,
                        d as _,
                    );
                    fill(&mut p, &menu, color(self.palette.middle, 255));
                    edge(&mut p, &menu, color(self.palette.ink, 52), 1.);
                    for (i, action) in commands::POWER_ACTIONS.iter().enumerate() {
                        let y = py + c * i as i32;
                        if self.hover == Some(POWER + i) {
                            highlight(&mut p, self.palette.ink, px + 4, y, 4 * c - 8, c);
                        }
                        glyphs::draw(&mut p, *action, self.palette.ink, px + c / 2, y + c / 2, c);
                        labels.push((
                            action.label(self.english).to_owned(),
                            px + c,
                            y,
                            w - d * 2,
                            y + c,
                        ));
                    }
                }
            }
        }
        let dc = self.frame.dc;
        let font = CreateFontW(
            -c / 3,
            0,
            0,
            0,
            FW_NORMAL as _,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            ANTIALIASED_QUALITY as _,
            0,
            if self.english {
                w!("Segoe UI")
            } else {
                w!("Microsoft YaHei UI")
            },
        );
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, style::bgr(self.palette.ink));
        for (s, left, top, right, bottom) in labels {
            let mut text = apps::wide(s.as_ref());
            DrawTextW(
                dc,
                text.as_mut_ptr(),
                -1,
                &mut RECT {
                    left,
                    top,
                    right,
                    bottom,
                },
                DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | DT_SINGLELINE,
            );
        }
        GdiFlush();
        SelectObject(dc, old);
        DeleteObject(font);
        // DrawText resets alpha in the glyphs. Keep the rounded outside edge transparent.
        let data = self.frame.bytes();
        for y in d..h - d - tail {
            for a in data[((y * w + d) * 4 + 3) as usize..((y * w + w - d) * 4) as usize]
                .iter_mut()
                .step_by(4)
            {
                *a = 255;
            }
        }
        self.frame.show(self.hwnd);
    }
}
fn highlight(p: &mut PixmapMut, ink: u32, x: i32, y: i32, w: i32, h: i32) {
    fill(
        p,
        &rounded(x as f32, y as f32 + 2., w as f32, (h - 4) as f32, 10.),
        color(ink, 25),
    );
}
fn icon(p: &mut PixmapMut, img: &Pixmap, x: i32, y: i32, s: i32) {
    let k = s as f32 / img.width() as f32;
    p.draw_pixmap(
        0,
        0,
        img.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        },
        Transform::from_row(k, 0., 0., k, (x - s / 2) as f32, (y - s / 2) as f32),
        None,
    );
}
impl State {
    pub unsafe fn close_panel(&mut self, h: HWND) {
        if self
            .panel
            .as_ref()
            .is_some_and(|v| matches!(v.content, Content::Opacity { .. }))
        {
            self.settings.save(&self.dir);
            if GetCapture() == self.panel.as_ref().unwrap().hwnd {
                ReleaseCapture();
            }
        }
        self.panel = None;
        self.expanded = false;
        PostMessageW(h, draw::REDRAW, 0, 0);
    }
    pub unsafe fn toggle_panel(&mut self, h: HWND, tray: bool) {
        let same = self
            .panel
            .as_ref()
            .is_some_and(|p| p.arrow.is_none() && p.tray() == tray);
        self.close_panel(h);
        if same {
            return;
        }
        let content = if tray {
            let mut icons = tray::icons(&self.tray_cache);
            // A hidden toolbar may refuse to paint new icons. Re-snapshot only
            // if its membership changed; never leave the old shell exposed.
            if self.replace
                && !self.tray_cache.is_empty()
                && tray::incomplete(&icons, &self.tray_cache)
            {
                native::reveal();
                for _ in 0..10 {
                    if native::visible() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                let fresh = tray::icons(&[]);
                native::suppress();
                if fresh.len() >= icons.len() {
                    icons = fresh;
                }
            }
            if !icons.is_empty() {
                self.tray_cache = icons.clone();
            }
            if icons.is_empty() {
                // On newer Explorer layouts without a toolbar, show the real tray temporarily.
                self.show_system_tray(h);
                return;
            }
            // Recolour the panel copy only. Cached artwork stays theme-neutral.
            for icon in &mut icons {
                tray_pixels::contrast(&mut icon.image, self.palette.ink);
            }
            Content::Tray(icons)
        } else {
            Content::Start(launcher::Launcher::new(&self.apps.pins, self.english))
        };
        self.open_panel(h, content);
    }
    pub unsafe fn toggle_more(&mut self, h: HWND) {
        let same = self.panel.as_ref().is_some_and(Panel::more);
        self.close_panel(h);
        if !same {
            let apps = launcher::Launcher::more(&self.apps, self.visible_apps());
            if apps.len() > 0 {
                self.open_panel(h, Content::Start(apps));
            }
        }
    }
    pub unsafe fn open_opacity(&mut self, h: HWND) {
        self.close_panel(h);
        let original = self.settings.opacity;
        self.open_panel(
            h,
            Content::Opacity {
                value: (original as i32 * 100 + 127) / 255,
                original,
                drag: false,
            },
        );
    }
    pub unsafe fn show_picker(&mut self, h: HWND, picker: window_picker::Picker) {
        self.open_panel(h, Content::Windows(picker));
    }
    unsafe fn open_panel(&mut self, h: HWND, content: Content) {
        self.tip.cancel(h);
        let tray = matches!(content, Content::Tray(_));
        let more = matches!(&content,Content::Start(apps) if apps.overflow);
        let picker = matches!(&content, Content::Windows(_));
        let buttons: Vec<_> = commands::COMMANDS
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, c)| (!more && !picker && self.settings.commands[i]).then_some(c))
            .collect();
        let mut r = RECT::default();
        GetWindowRect(h, &mut r);
        let scale = GetDpiForWindow(h) as i32;
        let pad = (12 * scale / 96).max(8);
        let mut cell = (42 * scale / 96).max(32);
        let (cols, rows, width) = match &content {
            Content::Tray(v) => {
                let cols = (v.len() as f32).sqrt().ceil().max(4.) as i32;
                let rows = (v.len() as i32 + cols - 1) / cols;
                cell = cell.min((r.top - 2 * pad) / (rows + 1)).max(20);
                (cols, rows, cols * cell + 2 * pad)
            }
            Content::Opacity { .. } => (1, 2, 265 * scale / 96),
            Content::Windows(list) => {
                let rows = list.rows() as i32;
                cell = (36 * scale / 96).min((r.top - 3 * pad) / rows).max(20);
                (
                    1,
                    rows,
                    (336 * scale / 96).min(GetSystemMetrics(SM_CXSCREEN)),
                )
            }
            Content::Start(apps) if more => {
                let rows = apps.rows() as i32;
                cell = cell.min((r.top - 3 * pad) / rows).max(20);
                (
                    1,
                    rows,
                    (238 * scale / 96).min(GetSystemMetrics(SM_CXSCREEN)),
                )
            }
            Content::Start(_) => {
                let rows = launcher::ROWS as i32 + 1 + i32::from(!buttons.is_empty());
                cell = cell.min(((r.top - 2 * pad) * 2 / (rows * 2 + 1)).max(24));
                (1, rows, 352 * scale / 96)
            }
        };
        let height = rows * cell
            + (if more || picker {
                pad * 2 / 3
            } else {
                cell / 2
            })
            + pad * 2;
        let center = if let Content::Windows(list) = &content {
            list.center
        } else if matches!(content, Content::Opacity { .. }) {
            (r.left + r.right) / 2
        } else if more {
            r.left
                + draw::margin(self.unit)
                + self.unit / 4
                + (self.visible + 1) * self.unit
                + self.unit / 2
        } else if tray {
            r.right - self.unit
        } else {
            r.left + self.unit
        };
        let x = (center - width / 2).clamp(0, (GetSystemMetrics(SM_CXSCREEN) - width).max(0));
        let y = (r.top - height).max(0);
        let Some(frame) = surface::Surface::new(width, height) else {
            return;
        };
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | if picker { WS_EX_NOACTIVATE } else { 0 },
            w!("Boom.Dock.Panel"),
            if matches!(content, Content::Opacity { .. }) {
                w!("Boom Opacity")
            } else if more {
                w!("Boom More Apps")
            } else if picker {
                w!("Boom Window Picker")
            } else if tray {
                w!("Boom Notifications")
            } else {
                w!("Boom Start")
            },
            WS_POPUP,
            x,
            y,
            width,
            height,
            h,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut panel = Panel {
            arrow: (more || picker).then_some(center - x),
            buttons,
            power: false,
            pressed: None,
            watch: if tray || more || picker {
                dismiss::Watch::start(hwnd)
            } else {
                None
            },
            tip: Default::default(),
            palette: self.palette,
            hwnd,
            content,
            frame,
            width,
            height,
            pad,
            cell,
            cols,
            hover: None,
            english: self.english,
        };
        panel.paint();
        self.panel = Some(panel);
        self.expanded = tray;
        if picker {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetTimer(hwnd, window_picker::TIMER, 60, None);
        } else {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
        }
        PostMessageW(h, draw::REDRAW, 0, 0);
    }
    unsafe fn show_system_tray(&mut self, h: HWND) {
        self.native_open = self.replace;
        native::reveal();
        shortcut(b'B');
        if self.replace {
            SetTimer(h, 9, 8000, None);
        }
    }
    unsafe fn panel_event(&mut self, h: HWND, m: u32, p: usize, l: isize) -> Option<isize> {
        let owner = WINDOW.load(Ordering::Relaxed) as HWND;
        let panel = self.panel.as_mut().filter(|v| v.hwnd == h)?;
        if let Content::Windows(list) = &mut panel.content {
            match m {
                WM_MOUSEACTIVATE => return Some(MA_NOACTIVATE as _),
                WM_TIMER if p == window_picker::TIMER => {
                    let mut pt = POINT::default();
                    let mut r = RECT::default();
                    let inside = GetCursorPos(&mut pt) != 0
                        && GetWindowRect(h, &mut r) != 0
                        && (PtInRect(&r, pt) != 0
                            || (GetWindowRect(owner, &mut r) != 0
                                && PtInRect(&r, pt) != 0
                                && (pt.x - list.center).abs() <= self.unit / 2));
                    if list.expired(inside, std::time::Instant::now()) {
                        self.close_panel(owner);
                    }
                    return Some(0);
                }
                WM_MOUSEWHEEL => {
                    list.scroll(-((p >> 16) as i16).signum() as isize);
                    panel.hover = None;
                    panel.pressed = None;
                    panel.paint();
                    return Some(0);
                }
                _ => {}
            }
        }
        if m == WM_INPUT {
            if panel.watch.as_mut().is_some_and(|w| w.outside(h, owner, l)) {
                PostMessageW(owner, CLOSE, h as usize, 0);
            }
            return None;
        }
        if m == WM_TIMER && p == tray_menu::TIMER {
            if let Some(ctx) = panel.watch.as_mut().and_then(|w| w.context.as_mut()) {
                ctx.poll(h);
            }
            return Some(0);
        }
        if matches!(m, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
            if let Some(w) = &mut panel.watch {
                w.cancel();
            }
        }
        if let Content::Opacity {
            value,
            original,
            drag,
        } = &mut panel.content
        {
            let x = l as i16 as i32;
            let y = (l >> 16) as i16 as i32;
            let mut close = false;
            let mut revert = false;
            match m {
                WM_LBUTTONDOWN if (y - panel.pad - panel.cell * 3 / 2).abs() < panel.cell / 2 => {
                    SetCapture(h);
                    *drag = true;
                }
                WM_MOUSEMOVE if *drag => {}
                WM_LBUTTONUP if *drag => {
                    *drag = false;
                    ReleaseCapture();
                }
                WM_CAPTURECHANGED => {
                    *drag = false;
                    return Some(0);
                }
                WM_KEYDOWN => match p as u16 {
                    VK_LEFT | VK_DOWN => *value -= 1,
                    VK_RIGHT | VK_UP => *value += 1,
                    VK_HOME => *value = 0,
                    VK_END => *value = 100,
                    VK_RETURN => close = true,
                    VK_ESCAPE => {
                        close = true;
                        revert = true;
                    }
                    _ => return None,
                },
                _ => return None,
            }
            if m != WM_KEYDOWN {
                let width = panel.width - 4 * panel.pad;
                *value = ((x - 2 * panel.pad) * 100 + width / 2) / width;
            }
            *value = (*value).clamp(0, 100);
            self.settings.opacity = if revert {
                *original
            } else {
                ((*value * 255 + 50) / 100).max(1) as u8
            };
            if !*drag {
                self.settings.save(&self.dir);
            }
            if close {
                self.close_panel(owner);
            } else {
                panel.paint();
            }
            self.place(owner, 0);
            return Some(0);
        }
        let hit = panel.hit(l as i16 as i32, (l >> 16) as i16 as i32);
        let mut launch = None;
        match m {
            WM_LBUTTONDOWN => {
                panel.pressed = hit;
                panel.tip.cancel(h);
                return Some(0);
            }
            WM_TIMER if p == tooltip::TIMER => {
                panel.tip.cancel(h);
                if let Some(i) = panel.hover.filter(|i| (BUTTON..POWER).contains(i)) {
                    let mut r = RECT::default();
                    GetWindowRect(h, &mut r);
                    let i = i - BUTTON;
                    let center = r.left
                        + panel.pad
                        + (panel.width - 2 * panel.pad) * (2 * i + 1) as i32
                            / (2 * panel.buttons.len() as i32);
                    panel.tip.show(
                        h,
                        panel.buttons[i].label(self.english),
                        center,
                        r.bottom - panel.pad - panel.cell - 10,
                        panel.palette,
                    );
                }
                return Some(0);
            }
            0x02A3 => {
                panel.tip.cancel(h);
                panel.hover = None;
            }
            WM_MOUSEMOVE => {
                if panel.hover == hit {
                    return Some(0);
                }
                panel.tip.cancel(h);
                if hit.is_some() {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    });
                    if self.settings.tips && hit.is_some_and(|i| (BUTTON..POWER).contains(&i)) {
                        SetTimer(h, tooltip::TIMER, 300, None);
                    }
                }
                panel.hover = hit;
            }
            WM_KEYDOWN | WM_CHAR | WM_MOUSEWHEEL if panel.power => {
                if m == WM_KEYDOWN && p == VK_ESCAPE as usize {
                    panel.power = false;
                    panel.hover = None;
                } else {
                    return Some(0);
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP if panel.power => {
                panel.power = false;
                panel.hover = None;
                if m == WM_LBUTTONUP && hit == panel.pressed.take() {
                    if let Some(i) = hit {
                        let action = commands::POWER_ACTIONS[i - POWER];
                        self.close_panel(owner);
                        action.run(owner, self.english);
                        return Some(0);
                    }
                }
            }
            WM_KEYDOWN if p == VK_ESCAPE as usize => {
                self.close_panel(owner);
                return Some(0);
            }
            WM_KEYDOWN | WM_CHAR | WM_MOUSEWHEEL => {
                let Content::Start(apps) = &mut panel.content else {
                    return None;
                };
                panel.tip.cancel(h);
                panel.hover = None;
                if m == WM_CHAR {
                    if apps.overflow {
                        return Some(0);
                    }
                    if let Some(c) = char::from_u32(p as u32) {
                        apps.filter(c);
                    }
                } else if m == WM_MOUSEWHEEL {
                    let amount = -((p >> 16) as i16).signum() as isize * 3;
                    apps.top = apps
                        .top
                        .saturating_add_signed(amount)
                        .min(apps.len().saturating_sub(apps.rows()));
                    apps.selected = apps.top;
                } else {
                    match p as u16 {
                        VK_UP => apps.step(-1),
                        VK_DOWN => apps.step(1),
                        VK_PRIOR => apps.step(-7),
                        VK_NEXT => apps.step(7),
                        VK_RETURN => launch = apps.target(apps.selected),
                        _ => return None,
                    }
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_LBUTTONDBLCLK => {
                let Some(i) = hit else { return Some(0) };
                match &panel.content {
                    Content::Windows(list)
                        if m == WM_LBUTTONUP && panel.pressed.take() == Some(i) =>
                    {
                        let target = list.windows.get(i).filter(|w| w.valid()).map(|w| w.hwnd);
                        let path = list.path.clone();
                        self.close_panel(owner);
                        if let Some(window) = target {
                            activation::activate(owner, window, &path, self.english);
                        }
                        return Some(0);
                    }
                    Content::Start(_) if i >= BUTTON && m == WM_LBUTTONUP => {
                        if panel.pressed.take() != hit {
                            return Some(0);
                        }
                        let command = panel.buttons[i - BUTTON];
                        if command == commands::Command::Power {
                            panel.power = true;
                            panel.hover = None;
                            panel.tip.cancel(h);
                            panel.paint();
                            return Some(0);
                        }
                        self.close_panel(owner);
                        command.run(owner, self.english);
                        return Some(0);
                    }
                    Content::Start(apps) if m == WM_LBUTTONUP => launch = apps.target(i),
                    Content::Tray(items) => {
                        let right = m == WM_RBUTTONUP;
                        let double = m == WM_LBUTTONDBLCLK;
                        if let Some(watch) = &mut panel.watch {
                            if right {
                                let mut anchor = POINT {
                                    x: l as i16 as i32,
                                    y: (l >> 16) as i16 as i32,
                                };
                                ClientToScreen(h, &mut anchor);
                                watch.begin(&items[i], anchor);
                            } else {
                                watch.cancel();
                                if double {
                                    watch.allow_host(&items[i]);
                                }
                            }
                        }
                        self.tray_dispatch.send(
                            owner,
                            self.replace && !self.native_open,
                            &items[i],
                            right,
                            double,
                        );
                        if double {
                            self.close_panel(owner);
                        }
                        return Some(0);
                    }
                    _ => return Some(0),
                }
            }
            _ => return None,
        }
        if let Some(path) = launch {
            let more = panel.arrow.is_some();
            self.close_panel(owner);
            if more {
                if let Some(i) = self.apps.list.iter().position(|item| item.path == path) {
                    self.apps.click(i, owner, self.english);
                }
                return Some(0);
            }
            ShellExecuteW(
                owner,
                null(),
                apps::wide(path.as_os_str()).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        } else {
            panel.paint();
        }
        Some(0)
    }
}
