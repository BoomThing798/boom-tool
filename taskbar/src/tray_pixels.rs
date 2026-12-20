//! Explorer can return either premultiplied BGRA, a painted RGB toolbar,
//! or transparent artwork composited onto the caller's DC.
use tiny_skia::Pixmap;

fn peak(p: &[u8]) -> u8 {
    p[0].max(p[1]).max(p[2])
}

pub fn extract(dark: &[u8], light: Option<&[u8]>, stride: usize, side: usize) -> Option<Pixmap> {
    let mut image = Pixmap::new(side as _, side as _)?;
    let bg = &dark[..4];
    let dual = light.filter(|white| peak(bg) == 0 && white[..3] == [255; 3]);
    let mut painted = 0;
    for y in 0..side {
        for x in 0..side {
            let i = y * stride + x * 4;
            let p = &dark[i..i + 4];
            let j = (y * side + x) * 4;
            let dst = &mut image.data_mut()[j..j + 4];
            let intensity = peak(p);
            let alpha = if let Some(white) = dual {
                let w = &white[i..i + 4];
                let diff = [
                    w[0].saturating_sub(p[0]),
                    w[1].saturating_sub(p[1]),
                    w[2].saturating_sub(p[2]),
                ];
                // Reject pixels that changed colour between the two captures.
                if peak(&diff) - *diff.iter().min().unwrap() <= 3 {
                    255 - peak(&diff)
                } else if p[..3] == bg[..3] {
                    0
                } else {
                    255
                }
            } else if bg == [0; 4] && p[3] != 0 && p[3] >= intensity {
                p[3]
            } else if p[..3] == bg[..3] {
                0
            } else if peak(bg) <= 12 && x > 0 && x + 1 < side && y > 0 && y + 1 < side {
                // Flattened RGB: soften only exterior pixels adjacent to a
                // brighter stroke. Preserve dark interiors and solid outlines.
                let mut exterior = false;
                let mut bright = intensity;
                for k in [i - 4, i + 4, i - stride, i + stride] {
                    let other = &dark[k..k + 3];
                    exterior |= other == &bg[..3];
                    bright = bright.max(peak(other));
                }
                if exterior && bright > intensity.saturating_add(24) {
                    (255 * intensity as u16 / bright as u16) as u8
                } else {
                    255
                }
            } else {
                255
            };
            if alpha == 0 {
                continue;
            }
            dst[..3].copy_from_slice(&p[..3]);
            dst[3] = alpha.max(intensity);
            painted += 1;
        }
    }
    (painted >= 4).then_some(image)
}
// System glyphs can be all-white on a light Dock or all-black on a dark one.
// Leave coloured logos and high-contrast monochrome artwork unchanged.
pub fn contrast(image: &mut Pixmap, ink: u32) {
    let dark_ink = ink >> 16 < 128;
    let mut samples = 0;
    let mut faint = 0;
    for p in image.data().chunks_exact(4).filter(|p| p[3] >= 48) {
        let min = *p[..3].iter().min().unwrap();
        if peak(p) - min > 12 {
            return;
        }
        samples += 1;
        if (dark_ink && min as u16 * 10 >= p[3] as u16 * 8)
            || (!dark_ink && peak(p) as u16 * 5 <= p[3] as u16)
        {
            faint += 1;
        }
    }
    if samples == 0 || faint * 10 < samples * 9 {
        return;
    }
    for p in image.data_mut().chunks_exact_mut(4) {
        let alpha = p[3] as u32;
        for (n, ch) in p[..3].iter_mut().enumerate() {
            *ch = ((((ink >> (n * 8)) & 255) * alpha + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adapts_white_glyphs_but_preserves_coloured_artwork() {
        let mut icon = Pixmap::new(2, 1).unwrap();
        icon.data_mut()
            .copy_from_slice(&[255, 255, 255, 255, 128, 128, 128, 128]);
        contrast(&mut icon, 0x162337);
        assert_eq!(icon.data(), &[55, 35, 22, 255, 28, 18, 11, 128]);
        icon.data_mut()[0] = 150;
        let old = icon.clone();
        contrast(&mut icon, 0xffffff);
        assert_eq!(icon.data(), old.data());
    }
    #[test]
    fn preserves_translucent_edges_and_opaque_black() {
        let mut dark = [0; 64];
        let mut light = [255; 64];
        for n in [5, 6, 9, 10] {
            dark[n * 4..n * 4 + 4].copy_from_slice(&[32, 55, 96, 128]);
            light[n * 4..n * 4 + 4].copy_from_slice(&[159, 182, 223, 255]);
        }
        dark[24..28].copy_from_slice(&[0, 0, 0, 255]);
        light[24..28].copy_from_slice(&[0, 0, 0, 255]);
        for matte in [Some(&light[..]), None] {
            let image = extract(&dark, matte, 16, 4).unwrap();
            assert_eq!(&image.data()[20..28], &[32, 55, 96, 128, 0, 0, 0, 255]);
            assert_eq!(image.pixel(0, 0).unwrap().alpha(), 0);
        }
    }
    #[test]
    fn flattened_rgb_softens_only_the_rim() {
        let mut buf = [0u8; 100];
        for i in [6, 7, 8, 11, 12, 13, 16, 17, 18] {
            buf[i * 4] = 220;
        }
        buf[28] = 44;
        buf[48] = 24;
        let img = extract(&buf, None, 20, 5).unwrap();
        assert_eq!(img.pixel(2, 1).unwrap().alpha(), 51);
        assert_eq!(img.pixel(2, 2).unwrap().alpha(), 255);
        assert!(extract(&[0; 100], None, 20, 5).is_none());
    }
}
