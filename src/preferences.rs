//! 应用外观、显示和操作偏好。系统模式只读系统色彩设置，用户配色单独保留。
use crate::{
    AppWindow, Preferences, Scheme, catalog::pref, startup, storage::Storage, system_theme,
};
use slint::{Color, SharedString};
use std::time::Duration;

const CUSTOM: [&str; 3] = ["#22263A", "#F3F5FF", "#A8B5FF"];
const INTERVALS: [u64; 4] = [3, 5, 15, 30];

pub fn period(p: &Preferences) -> Duration {
    Duration::from_secs(INTERVALS[p.interval.clamp(0, 3) as usize])
}

fn parse(value: &str) -> Option<Color> {
    let digits = value.trim().strip_prefix('#')?;
    if digits.len() != 6 || !digits.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    Some(Color::from_argb_encoded(
        0xff000000 | u32::from_str_radix(digits, 16).ok()?,
    ))
}
fn rgb(n: u32) -> Color {
    Color::from_argb_encoded(0xff000000 | n)
}

fn luminance(c: Color) -> f32 {
    let linear = |v: u8| {
        let x = v as f32 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.red()) + 0.7152 * linear(c.green()) + 0.0722 * linear(c.blue())
}
fn contrast(a: Color, b: Color) -> f32 {
    let a = luminance(a);
    let b = luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn mix(a: Color, b: Color, f: f32) -> Color {
    let component = |a: u8, b: u8| (a as f32 * (1. - f) + b as f32 * f).round() as u8;
    Color::from_rgb_u8(
        component(a.red(), b.red()),
        component(a.green(), b.green()),
        component(a.blue(), b.blue()),
    )
}
fn build(surface: Color, ink: Color, accent: Color) -> Scheme {
    let dark = luminance(surface) < 0.22;
    let canvas = if dark {
        mix(surface, rgb(0), 0.24)
    } else {
        mix(surface, rgb(0x61769b), 0.065)
    };
    let on_accent = if luminance(accent) > 0.19 {
        rgb(0x0b1020)
    } else {
        rgb(0xffffff)
    };
    let text = if contrast(surface, ink) < 6. {
        ink
    } else {
        mix(surface, ink, 0.84)
    };
    let muted = mix(surface, ink, 0.67);
    Scheme {
        surface,
        ink,
        accent,
        on_accent,
        canvas,
        dark,
        text,
        muted: if contrast(surface, muted) < 3.5 {
            text
        } else {
            muted
        },
        tint: mix(surface, accent, if dark { 0.18 } else { 0.11 }),
        hover: mix(surface, ink, 0.075),
        paper: mix(surface, ink, 0.05),
        line: mix(surface, ink, 0.16),
    }
}
pub fn standard(dark: bool) -> Scheme {
    if dark {
        build(rgb(0x20232b), rgb(0xf0f2f6), rgb(0xa2afff))
    } else {
        build(rgb(0xffffff), rgb(0x172236), rgb(0x495bd2))
    }
}
fn custom(p: &Preferences) -> Scheme {
    build(
        parse(&p.bg_hex).unwrap_or(rgb(0x22263a)),
        parse(&p.ink_hex).unwrap_or(rgb(0xf3f5ff)),
        parse(&p.accent_hex).unwrap_or(rgb(0xa8b5ff)),
    )
}
pub fn palette(p: &Preferences) -> Scheme {
    match p.mode {
        1 => standard(false),
        2 => standard(true),
        3 => custom(p),
        _ => standard(system_theme::dark()),
    }
}

fn load(db: &Storage) -> Result<Preferences, String> {
    let hex = |index: usize, key: &str| -> Result<SharedString, String> {
        Ok(db
            .get(key)?
            .filter(|s| parse(s).is_some())
            .unwrap_or_else(|| CUSTOM[index].to_string())
            .into())
    };
    let flag = |key: &str, default: i32| pref(db, key, default, 1).map(|v| v == 1);
    Ok(Preferences {
        login: startup::enabled().unwrap_or(false),
        manage: flag("manage", 0)?,
        restore_on_exit: crate::session::mode(db)? != crate::session::KEEP,
        exit_mode: crate::session::mode(db)?,
        recovery: flag(crate::session::GUARD, 1)?,
        monitor: flag("monitor", 0)?,
        todo: flag("todo", 0)?,
        todo_default: pref(db, "todo-default", 1, 5)?,
        language: pref(
            db,
            "language",
            if std::env::current_exe()
                .ok()
                .and_then(|p| std::fs::read_to_string(p.with_file_name("boom-language.txt")).ok())
                .as_deref()
                == Some("en")
            {
                1
            } else {
                0
            },
            1,
        )?,
        auto_update: flag("auto-update", 1)?,
        interval: pref(db, "interval", 1, 3)?,
        mode: pref(db, "mode", 0, 3)?,
        opacity: pref(db, "opacity", 90, 100)?.max(60),
        title_icon: flag("title-icon", 1)?,
        counts: flag("counts", 1)?,
        text_size: pref(db, "text-size", 12, 16)?.max(11),
        extensions: flag("extensions", 1)?,
        snap: flag("snap", 1)?,
        edge_hide: flag("edge-hide", 0)?,
        backdrop: pref(db, "backdrop", 0, 3)?,
        hover_expand: flag("hover-expand", 0)?,
        bg_hex: hex(0, "bg")?,
        ink_hex: hex(1, "ink")?,
        accent_hex: hex(2, "accent")?,
    })
}

pub fn init(db: &Storage, w: &AppWindow) -> Result<(), String> {
    let p = load(db)?;
    crate::i18n::select(p.language)?;
    w.set_version(env!("CARGO_PKG_VERSION").into());
    w.set_radius(pref(db, "radius", 12, 24)?);
    w.set_custom_palette(custom(&p));
    w.set_palette(palette(&p));
    w.set_options(p);
    Ok(())
}

fn range(key: &str) -> Option<(i32, i32)> {
    match key {
        "mode" | "backdrop" | "interval" => Some((0, 3)),
        "todo-default" => Some((0, 5)),
        "radius" => Some((0, 24)),
        "text-size" => Some((11, 16)),
        "opacity" => Some((60, 100)),
        crate::session::EXIT_MODE => Some((0, 2)),
        crate::session::GUARD
        | "todo"
        | "language"
        | "auto-update"
        | "monitor"
        | "manage"
        | "title-icon"
        | "counts"
        | "extensions"
        | "snap"
        | "edge-hide"
        | "hover-expand" => Some((0, 1)),
        _ => None,
    }
}

pub fn change(db: &Storage, w: &AppWindow, key: &str, value: i32) -> Result<(), String> {
    if key == "login" {
        startup::set(value != 0)?;
    } else {
        let (min, max) = range(key).ok_or("未知设置")?;
        let value = value.clamp(min, max);
        if key == "opacity" {
            crate::layout::all_opacity(db, value)?;
        } else {
            db.set(key, &value.to_string())?;
        }
        if key == "radius" {
            w.set_radius(value);
            return Ok(());
        }
        if key == "opacity" || key == "text-size" {
            let mut p = w.get_options();
            if key == "opacity" {
                p.opacity = value;
            } else {
                p.text_size = value;
            }
            w.set_options(p);
            return Ok(());
        }
    }
    if key == "mode" {
        w.set_color_error("".into());
    }
    init(db, w)
}

pub fn color(db: &Storage, w: &AppWindow, key: &str, value: &str) -> Result<(), String> {
    let reject = |text: &str| {
        w.set_color_error(text.into());
        Ok(())
    };
    let mut p = w.get_options();
    let value = value.trim().to_ascii_uppercase();
    if key != "reset" && parse(&value).is_none() {
        return reject("颜色格式应为 #RRGGBB，例如 #3265C5");
    }
    match key {
        "reset" => {
            p.bg_hex = CUSTOM[0].into();
            p.ink_hex = CUSTOM[1].into();
            p.accent_hex = CUSTOM[2].into();
        }
        "bg" => p.bg_hex = value.into(),
        "ink" => p.ink_hex = value.into(),
        "accent" => p.accent_hex = value.into(),
        _ => return Err("未知颜色".into()),
    }
    let bg = parse(&p.bg_hex).ok_or("背景色无效")?;
    let ink = parse(&p.ink_hex).ok_or("文字颜色无效")?;
    let accent = parse(&p.accent_hex).ok_or("强调色无效")?;
    let mut tip = "";
    if key == "bg" {
        // 跨越浅色和深色时先配上可读的文字，避免用户无法切换背景。
        if contrast(bg, ink) < 4.5 {
            p.ink_hex = if luminance(bg) > 0.18 {
                "#000000"
            } else {
                "#FFFFFF"
            }
            .into();
            tip = "已调整文字颜色以保持清晰";
        }
        if contrast(bg, accent) < 3. {
            p.accent_hex = if luminance(bg) > 0.18 {
                "#20245B"
            } else {
                "#C6D1FF"
            }
            .into();
            tip = "已同步调整配色以保持清晰";
        }
    } else if contrast(bg, ink) < 4.5 || contrast(bg, accent) < 3. {
        return reject("当前颜色与背景太接近，请换一种更容易看清的颜色");
    }
    db.set_many(&[
        ("bg", p.bg_hex.as_str()),
        ("ink", p.ink_hex.as_str()),
        ("accent", p.accent_hex.as_str()),
        ("mode", "3"),
    ])?;
    p.mode = 3;
    w.set_color_error(tip.into());
    w.set_custom_palette(custom(&p));
    w.set_palette(palette(&p));
    w.set_options(p);
    w.set_revision(w.get_revision().wrapping_add(1));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_follows_system_and_persists_user_choices() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(tmp.path()).unwrap();
        let p = load(&db).unwrap();
        assert_eq!(p.mode, 0);
        assert_eq!(palette(&p).dark, system_theme::dark());
        assert_eq!(period(&p), Duration::from_secs(5));
        db.set("mode", "3").unwrap();
        db.set("bg", "#345678").unwrap();
        db.set("interval", "3").unwrap();
        db.set("text-size", "234").unwrap();
        drop(db);
        let db = Storage::open(tmp.path()).unwrap();
        let p = load(&db).unwrap();
        assert_eq!(palette(&p).surface, rgb(0x345678));
        assert_eq!(period(&p), Duration::from_secs(30));
        assert_eq!(p.text_size, 16);
    }
    #[test]
    fn valid_hex_and_readable_palettes() {
        assert_eq!(parse("#AbC123"), Some(rgb(0xabc123)));
        for code in ["123456", "#GG9988", "#fff", "#12 +ab"] {
            assert!(parse(code).is_none());
        }
        for dark in [true, false] {
            let colors = standard(dark);
            assert_eq!(colors.dark, dark);
            assert!(contrast(colors.surface, colors.ink) > 7.);
            assert!(contrast(colors.accent, colors.on_accent) > 4.5);
        }
    }
}
