//! 格子标题图标独立于所收纳的文件。保存内置编号、图标库名称或缩小后的透明像素。
use crate::{Badge, storage::Storage};
use base64::{Engine, engine::general_purpose::STANDARD};
use slint::{Image, SharedPixelBuffer};
use std::path::Path;

const SIDE: u32 = 64;
const BYTES: usize = (SIDE * SIDE * 4) as usize;

fn custom(bytes: &[u8]) -> Badge {
    Badge {
        kind: -1,
        symbol: Default::default(),
        picture: Image::from_rgba8(SharedPixelBuffer::clone_from_slice(bytes, SIDE, SIDE)),
    }
}

pub fn load(db: &Storage, id: i64, mapped: bool) -> Result<Badge, String> {
    let mut badge = Badge {
        kind: i32::from(mapped),
        ..Default::default()
    };
    if let Some(value) = db.get(&format!("grid.{id}.badge"))? {
        if let Some(name) = value.strip_prefix("tabler:") {
            if let Some(icon) = crate::icon_library::symbol(name) {
                return Ok(icon);
            }
        } else if let Some(encoded) = value.strip_prefix("rgba64:") {
            if encoded.len() == BYTES.div_ceil(3) * 4
                && let Ok(bytes) = STANDARD.decode(encoded)
                && bytes.len() == BYTES
            {
                return Ok(custom(&bytes));
            }
        } else if let Ok(index @ 0..=14) = value.parse::<i32>() {
            badge.kind = index;
        }
    }
    Ok(badge)
}

pub fn encode(badge: &Badge) -> Result<String, String> {
    if (0..=14).contains(&badge.kind) {
        return Ok(badge.kind.to_string());
    }
    if !badge.symbol.is_empty() {
        return Ok(format!("tabler:{}", badge.symbol));
    }
    let pixels = badge.picture.to_rgba8().ok_or("请先导入图标")?;
    if pixels.width() != SIDE || pixels.height() != SIDE {
        return Err("图标尺寸无效".into());
    }
    Ok(format!("rgba64:{}", STANDARD.encode(pixels.as_bytes())))
}

pub fn import(path: &Path) -> Result<Badge, String> {
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let icon = match ext.as_str() {
        "exe" | "lnk" | "url" => crate::shell::icon(path, SIDE)?,
        "png" | "jpg" | "jpeg" | "ico" | "bmp" | "webp" => {
            let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
            if file.metadata().map_err(|e| e.to_string())?.len() > 16 * 1024 * 1024 {
                return Err(crate::i18n::choose(
                    "请选择 16 MB 以内的图标",
                    "Select an icon up to 16 MB",
                )
                .into());
            }
            let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
                .with_guessed_format()
                .map_err(|e| e.to_string())?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(96 * 1024 * 1024);
            reader.limits(limits);
            let thumb = reader
                .decode()
                .map_err(|_| "无法读取图片，请使用不超过 4096 × 4096 的有效图片")?
                .thumbnail(SIDE, SIDE)
                .to_rgba8();
            let mut canvas = image::RgbaImage::new(SIDE, SIDE);
            image::imageops::overlay(
                &mut canvas,
                &thumb,
                ((SIDE - thumb.width()) / 2) as i64,
                ((SIDE - thumb.height()) / 2) as i64,
            );
            canvas
        }
        _ => return Err(crate::i18n::choose("不支持该图标格式", "Unsupported icon format").into()),
    };
    if !icon.pixels().any(|p| p[3] > 0) {
        return Err(crate::i18n::choose(
            "图片完全透明，请选择其他图标",
            "Choose a non-transparent icon",
        )
        .into());
    }
    Ok(custom(icon.as_raw()))
}

pub fn choose(window: &slint::Window) -> Option<Badge> {
    let parent = window.window_handle();
    let path = rfd::FileDialog::new()
        .set_title(crate::i18n::choose("选择格子图标", "Select box icon"))
        .set_parent(&parent)
        .add_filter(
            crate::i18n::choose("图片、图标或程序", "Images, icons or programs"),
            &[
                "png", "ico", "jpg", "jpeg", "webp", "bmp", "exe", "lnk", "url",
            ],
        )
        .pick_file()?;
    match import(&path) {
        Ok(b) => Some(b),
        Err(e) => {
            rfd::MessageDialog::new()
                .set_parent(&parent)
                .set_title(crate::i18n::choose("无法导入图标", "Could not import icon"))
                .set_description(e)
                .show();
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_icon_survives_source_removal_and_group_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("透明图标.png");
        image::RgbaImage::from_pixel(120, 60, image::Rgba([14, 123, 221, 255]))
            .save(&path)
            .unwrap();
        let icon = import(&path).unwrap();
        let db = Storage::open(tmp.path()).unwrap();
        let id = db.create_group("原名称", 0).unwrap();
        let key = format!("grid.{id}.badge");
        db.set(&key, &encode(&icon).unwrap()).unwrap();
        db.edit_group(id, "新名称", 2).unwrap();
        std::fs::remove_file(path).unwrap();
        drop(db);
        let db = Storage::open(tmp.path()).unwrap();
        let loaded = load(&db, id, false).unwrap();
        let pixels = loaded.picture.to_rgba8().unwrap();
        assert_eq!(pixels.as_bytes()[3], 0);
        assert_eq!(
            &pixels.as_bytes()[BYTES / 2..BYTES / 2 + 4],
            &[14, 123, 221, 255]
        );
        db.delete_group(id).unwrap();
        assert_eq!(db.get(&key).unwrap(), None);
    }
    #[test]
    fn defaults_and_damaged_data_fall_back() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Storage::open(tmp.path()).unwrap();
        assert_eq!(load(&db, 7, false).unwrap().kind, 0);
        assert_eq!(load(&db, 7, true).unwrap().kind, 1);
        db.set("grid.7.badge", "rgba64:bad").unwrap();
        assert_eq!(load(&db, 7, true).unwrap().kind, 1);
        db.set("grid.7.badge", "4").unwrap();
        assert_eq!(load(&db, 7, true).unwrap().kind, 4);
    }
}
