//! Decode once off the UI thread. Desktop boxes share a bounded Slint pixel buffer.
use crate::{AppWindow, storage::Storage, workspace::Outcome};
use image::RgbaImage;
use slint::{Image, SharedPixelBuffer};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Default)]
pub struct Backdrop {
    pub image: Image,
    pending: Option<Receiver<Result<RgbaImage, String>>>,
}

fn wallpaper() -> Option<PathBuf> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETDESKWALLPAPER, SystemParametersInfoW,
    };
    let mut buf = vec![0u16; 32768];
    if unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            buf.as_mut_ptr().cast(),
            0,
        )
    } == 0
    {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0)?;
    (end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..end])))
}

fn decode(path: &Path, blur: bool) -> Result<RgbaImage, String> {
    let mut reader = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode().map_err(|e| e.to_string())?;
    let side = if blur { 320 } else { 1440 };
    let small = source.thumbnail(side, side).into_rgba8();
    Ok(if blur {
        image::imageops::blur(&small, 6.0)
    } else {
        small
    })
}

impl Backdrop {
    pub fn request(&mut self, w: &AppWindow, db: &Storage) -> Outcome {
        let mode = w.get_options().backdrop;
        self.image = Image::default();
        self.pending = None;
        if mode == 0 {
            return Ok(());
        }
        let custom = db.get("backdrop.file")?.map(PathBuf::from);
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let path = if mode == 1 { wallpaper() } else { custom };
            let _ = tx.send(
                path.ok_or_else(|| "No wallpaper".to_string())
                    .and_then(|p| decode(&p, mode != 2)),
            );
        });
        Ok(())
    }
    pub fn poll(&mut self, w: &AppWindow) -> Outcome {
        let Some(rx) = &self.pending else {
            return Ok(());
        };
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return Ok(()),
            Err(_) => Err("Decoder stopped".into()),
            Ok(res) => res,
        };
        self.pending = None;
        w.set_revision(w.get_revision().wrapping_add(1));
        let data = result.map_err(|e| {
            format!(
                "{} {e}",
                crate::i18n::choose(
                    "格子背景读取失败，已回退到主题色。",
                    "Cannot load background. Using theme color."
                )
            )
        })?;
        self.image = Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            data.as_raw(),
            data.width(),
            data.height(),
        ));
        Ok(())
    }
}

#[test]
fn frosted_image_softens_edges_and_limits_memory() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("wall.png");
    RgbaImage::from_fn(640, 320, |x, _| {
        image::Rgba(if x < 320 { [0, 0, 0, 255] } else { [255; 4] })
    })
    .save(&path)
    .unwrap();
    let glass = decode(&path, true).unwrap();
    assert_eq!(glass.dimensions(), (320, 160));
    assert!((1..255).contains(&glass.get_pixel(159, 50)[0]));
    assert_eq!(decode(&path, false).unwrap().get_pixel(319, 50)[0], 0);
}
