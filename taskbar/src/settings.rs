use super::*;
use serde_json::{json, Value};

const OPACITY: [i32; 4] = [89, 190, 235, 255];

const HEIGHTS: [i32; 7] = [80, 90, 100, 110, 120, 130, 150];
const WIDTHS: [i32; 8] = [30, 40, 50, 60, 70, 80, 90, 100];
pub struct Settings {
    pub hide_full: bool,
    pub tips: bool,
    pub commands: [bool; commands::COMMANDS.len()],
    pub theme: u8,
    pub tint: u32,
    pub height_percent: i32,
    pub max_width: i32,
    pub size: i32,
    pub opacity: u8,
    pub radius: i32,
    pub zoom: bool,
    pub clock: bool,
    pub font: i32,
}
impl Settings {
    pub fn load(dir: &std::path::Path) -> Self {
        let v: Value = std::fs::read(dir.join("dock.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self::from_json(v)
    }
    pub fn defaults() -> Self {
        Self::from_json(Value::Null)
    }
    fn from_json(v: Value) -> Self {
        let number = |key: &str, default: i64, min, max| {
            v[key].as_i64().unwrap_or(default).clamp(min, max) as i32
        };
        Self {
            hide_full: v["hideFull"].as_bool().unwrap_or(false),
            tips: v["tips"].as_bool().unwrap_or(true),
            commands: std::array::from_fn(|i| v["buttons"][i].as_bool().unwrap_or(true)),
            theme: number("theme", 0, 0, 3) as u8,
            tint: number("tint", 0x25354e, 0, 0xffffff) as u32,
            height_percent: number("heightPercent", 100, 80, 150),
            max_width: number("maxWidth", 60, 30, 100),
            size: number("size", 66, 44, 76),
            opacity: number("opacity", OPACITY[0] as i64, 1, 255) as u8,
            radius: number("radius", 16, 0, 32),
            zoom: v["zoom"].as_bool().unwrap_or(true),
            clock: v["clock"].as_bool().unwrap_or(true),
            font: number("font", 88, 64, 112),
        }
    }
    pub fn save(&self, dir: &std::path::Path) {
        let data = json!({"heightPercent":self.height_percent,"maxWidth":self.max_width,"hideFull":self.hide_full,"tips":self.tips,"buttons":self.commands,"theme":self.theme,"tint":self.tint,"size":self.size,"opacity":self.opacity,"radius":self.radius,"zoom":self.zoom,"clock":self.clock,"font":self.font});
        let _ = std::fs::write(dir.join("dock.json"), data.to_string());
    }
    pub unsafe fn menu(&self, menu: HMENU, en: bool) {
        let label = |zh, eng| if en { eng } else { zh };
        for (id, name, on) in [
            (
                10,
                label(w!("显示桌面时间"), w!("Desktop clock")),
                self.clock,
            ),
            (
                12,
                label(
                    w!("全屏或最大化时自动隐藏"),
                    w!("Auto-hide in full screen or when maximized"),
                ),
                self.hide_full,
            ),
            (
                13,
                label(w!("显示悬停提示"), w!("Show tooltips")),
                self.tips,
            ),
            (11, label(w!("悬停放大"), w!("Hover zoom")), self.zoom),
        ] {
            AppendMenuW(menu, if on { MF_CHECKED } else { 0 }, id, name);
        }
        let buttons = CreatePopupMenu();
        for (i, cmd) in commands::COMMANDS.iter().enumerate() {
            AppendMenuW(
                buttons,
                if self.commands[i] { MF_CHECKED } else { 0 },
                70 + i,
                apps::wide(cmd.label(en).as_ref()).as_ptr(),
            );
        }
        AppendMenuW(
            menu,
            MF_POPUP,
            buttons as _,
            label(w!("开始面板按钮"), w!("Start buttons")),
        );
        let theme = CreatePopupMenu();
        for (i, title) in [
            label(w!("跟随系统"), w!("System")),
            label(w!("深色"), w!("Dark")),
            label(w!("浅色"), w!("Light")),
            label(w!("自定义颜色…"), w!("Custom color…")),
        ]
        .into_iter()
        .enumerate()
        {
            AppendMenuW(
                theme,
                if self.theme as usize == i {
                    MF_CHECKED
                } else {
                    0
                },
                60 + i,
                title,
            );
        }
        AppendMenuW(
            menu,
            MF_POPUP,
            theme as _,
            label(w!("Dock 风格"), w!("Dock style")),
        );
        for (base, name, current, options) in [
            (
                20,
                label(w!("图标大小"), w!("Icon size")),
                self.size,
                &[44, 66, 76][..],
            ),
            (
                120,
                label(w!("Dock 高度"), w!("Dock height")),
                self.height_percent,
                &HEIGHTS[..],
            ),
            (
                130,
                label(w!("最大宽度"), w!("Maximum width")),
                self.max_width,
                &WIDTHS[..],
            ),
            (
                30,
                label(w!("不透明度"), w!("Opacity")),
                self.opacity as i32,
                &OPACITY[..],
            ),
            (
                40,
                label(w!("圆角"), w!("Corner radius")),
                self.radius,
                &[0, 16, 30][..],
            ),
            (
                50,
                label(w!("时间字号"), w!("Clock size")),
                self.font,
                &[64, 88, 112][..],
            ),
        ] {
            let sub = CreatePopupMenu();
            for (n, value) in options.iter().copied().enumerate() {
                let text = match base {
                    120 if value == 100 => if en {
                        "100% (default)"
                    } else {
                        "100%（默认）"
                    }
                    .to_owned(),
                    130 if value == 60 => if en {
                        "60% (default)"
                    } else {
                        "60%（默认）"
                    }
                    .to_owned(),
                    120 | 130 => format!("{value}%"),
                    30 => format!("{}%", (value * 100 + 127) / 255),
                    20 => format!("{} px", value * 9 / 16),
                    _ => format!("{value} px"),
                };
                AppendMenuW(
                    sub,
                    if value == current { MF_CHECKED } else { 0 },
                    base + n,
                    apps::wide(text.as_ref()).as_ptr(),
                );
            }
            if base == 30 {
                AppendMenuW(sub, MF_SEPARATOR, 0, null());
                let percent = (current * 100 + 127) / 255;
                let title = if en {
                    format!("Custom… ({percent}%)")
                } else {
                    format!("自定义…（{percent}%）")
                };
                AppendMenuW(
                    sub,
                    if options.contains(&current) {
                        0
                    } else {
                        MF_CHECKED
                    },
                    34,
                    apps::wide(title.as_ref()).as_ptr(),
                );
            }
            AppendMenuW(menu, MF_POPUP, sub as _, name);
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            0,
            80,
            label(w!("恢复默认设置…"), w!("Restore defaults…")),
        );
    }
    pub fn change(&mut self, id: i32) -> bool {
        let n = (id % 10) as usize;
        match id {
            10 => self.clock = !self.clock,
            12 => self.hide_full = !self.hide_full,
            13 => self.tips = !self.tips,
            60..=62 => self.theme = id as u8 - 60,
            70..=74 => self.commands[n] = !self.commands[n],
            11 => self.zoom = !self.zoom,
            20..=22 => self.size = [44, 66, 76][n],
            120..=126 => self.height_percent = HEIGHTS[n],
            130..=137 => self.max_width = WIDTHS[n],
            30..=33 => self.opacity = OPACITY[n] as u8,
            40..=42 => self.radius = [0, 16, 30][n],
            50..=52 => self.font = [64, 88, 112][n],
            _ => return false,
        }
        true
    }
}
#[test]
fn settings_roundtrip() {
    let dir = std::env::temp_dir().join(format!("dock-settings-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut s = Settings::load(&dir);
    for id in [12, 13, 62, 74, 73, 10, 11, 22, 30, 40, 52, 124, 131] {
        assert!(s.change(id));
    }
    s.save(&dir);
    let s = Settings::load(&dir);
    assert_eq!(
        (s.clock, s.zoom, s.size, s.opacity, s.radius, s.font),
        (false, false, 76, 89, 0, 112)
    );
    assert!(s.hide_full && !s.tips && !s.commands[4] && !s.commands[3] && s.theme == 2);
    let defaults = Settings::defaults();
    assert_eq!((s.height_percent, s.max_width), (120, 40));
    assert_eq!((defaults.height_percent, defaults.max_width), (100, 60));
    assert_eq!(defaults.opacity, 89);
    assert!(!defaults.hide_full && defaults.tips && defaults.commands.iter().all(|b| *b));
    std::fs::remove_file(dir.join("dock.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
#[test]
fn opacity_presets_and_custom_preferences() {
    let mut s = Settings::from_json(json!({"opacity":59,"hideFull":true}));
    assert!(s.hide_full);
    assert_eq!(s.opacity, 59);
    for (id, percentage) in [(30, 35), (31, 75), (32, 92), (33, 100)] {
        assert!(s.change(id));
        assert_eq!((s.opacity as i32 * 100 + 127) / 255, percentage);
    }
    assert!(!s.change(34));
}
