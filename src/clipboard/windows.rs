//! Never read a pre-existing or explicitly private clipboard entry.
use super::Content;
use clipboard_win::{
    self as win,
    formats::{CF_DIB, CF_UNICODETEXT, RawData},
};
pub fn sequence() -> u32 {
    win::seq_num().map_or(0, |n| n.get())
}
fn private() -> bool {
    [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CanIncludeInClipboardHistory",
        "Clipboard Viewer Ignore",
        "KeePass.ContainerFormat",
    ]
    .iter()
    .any(|s| win::register_format(s).is_some_and(|f| win::is_format_avail(f.get())))
}
fn decode(raw: &[u8]) -> String {
    String::from_utf16_lossy(
        &raw.chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .take_while(|v| *v != 0)
            .collect::<Vec<_>>(),
    )
}
pub fn read(seq: u32) -> Result<Option<Content>, ()> {
    let _guard = win::Clipboard::new_attempts(3).map_err(|_| ())?;
    if sequence() != seq || private() {
        return Ok(None);
    }
    let fits = |f, max| win::is_format_avail(f) && win::size(f).is_some_and(|s| s.get() <= max);
    if fits(CF_UNICODETEXT, 512 * 1024) {
        let raw: Vec<u8> = win::get(RawData(CF_UNICODETEXT)).map_err(|_| ())?;
        let text = decode(&raw);
        if !text.trim().is_empty() {
            return Ok(Some(Content::Text(text)));
        }
    }
    if fits(CF_DIB, 16 * 1024 * 1024) {
        let raw: Vec<u8> = win::get(RawData(CF_DIB)).map_err(|_| ())?;
        drop(_guard);
        if let Some((width, height, thumbnail)) = thumbnail(&raw) {
            return Ok(Some(Content::Image {
                raw,
                width,
                height,
                thumbnail,
            }));
        }
    }
    Ok(None)
}
pub fn copy(data: &Content) -> bool {
    match data {
        Content::Text(t) => win::set_clipboard_string(t).is_ok(),
        Content::Image { raw, .. } => win::set_clipboard(RawData(CF_DIB), raw).is_ok(),
    }
}
// Sample a small preview without allocating an image of clipboard-provided dimensions.
pub(super) fn thumbnail(d: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let field = |i: usize| Some(i32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
    let header = field(0)? as usize;
    let w = field(4)? as usize;
    let signed = field(8)?;
    let h = signed.unsigned_abs() as usize;
    let bytes = match d.get(14..16)? {
        [24, 0] => 3,
        [32, 0] => 4,
        _ => return None,
    };
    if !matches!(header, 40 | 52 | 56 | 108 | 124)
        || !matches!(field(16)?, 0 | 3)
        || !(1..=16384).contains(&w)
        || !(1..=16384).contains(&h)
        || field(32)? != 0
    {
        return None;
    }
    let start = header
        + if header == 40 && field(16)? == 3 {
            12
        } else {
            0
        };
    let stride = (w * bytes).next_multiple_of(4);
    if d.len() < start + stride * h {
        return None;
    }
    let mut preview = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        let row = if signed > 0 {
            h - 1 - y * h / 32
        } else {
            y * h / 32
        };
        for x in 0..32 {
            let i = start + row * stride + x * w / 32 * bytes;
            preview.extend_from_slice(&[d[i + 2], d[i + 1], d[i], 255]);
        }
    }
    Some((w, h, preview))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_stops_at_terminator_and_ignores_padding() {
        let value = "待办 🧩\r\n剪贴板";
        let mut bytes: Vec<_> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.extend([0, 0, 65, 0, 0]);
        assert_eq!(decode(&bytes), value);
    }
    #[test]
    fn bitmap_top_down_and_row_padding() {
        let mut dib = vec![0u8; 48];
        dib[0] = 40;
        dib[4] = 1;
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        dib[12] = 1;
        dib[14] = 24;
        dib[40..48].copy_from_slice(&[20, 30, 40, 0, 50, 60, 70, 0]);
        let pixels = thumbnail(&dib).unwrap().2;
        assert_eq!(&pixels[..4], &[40, 30, 20, 255]);
        assert_eq!(&pixels[pixels.len() - 4..], &[70, 60, 50, 255]);
    }
}
