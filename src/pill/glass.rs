//! Frosted glass for the panel, made by hand.
//!
//! Windows can blur what is behind a window, but only for windows that are
//! genuinely see-through, and on some graphics drivers an OpenGL window never
//! is: the driver presents it in a way Windows treats as solid. So the panel
//! does its own: when it opens it takes a small picture of the screen where
//! it is about to appear, blurs that, and draws it as its background.
//!
//! The picture is taken once per opening, so anything moving behind the panel
//! is frozen in the blur until the panel is opened again.

use eframe::egui::ColorImage;

/// How much smaller than the screen the picture is taken. The blur hides the
/// loss of detail, and a small picture is quick to take and to blur.
pub const SHRINK: i32 = 6;
/// Half-width of each blur pass, in pixels of the small picture.
const BLUR_RADIUS: usize = 4;
/// Blur passes. Three box blurs in a row are close to a smooth Gaussian.
const BLUR_PASSES: usize = 3;

/// A small RGB picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Three bytes per pixel, row by row from the top.
    pub rgb: Vec<u8>,
}

impl Picture {
    /// Turns the picture into one egui can draw.
    pub fn to_image(&self) -> ColorImage {
        ColorImage::from_rgb([self.width, self.height], &self.rgb)
    }
}

/// Blurs one line of `len` pixels that are `step` bytes apart, starting at
/// `start`, with a box of half-width `radius`. Edges repeat the end pixel.
fn blur_line(src: &[u8], dst: &mut [u8], start: usize, step: usize, len: usize, radius: usize) {
    if len == 0 {
        return;
    }
    let at = |i: isize, channel: usize| -> u32 {
        let clamped = i.clamp(0, len as isize - 1) as usize;
        u32::from(src[start + clamped * step + channel])
    };
    let window = (radius * 2 + 1) as u32;
    for channel in 0..3 {
        // A running total over the window, moved along one pixel at a time.
        let mut total: u32 = (-(radius as isize)..=radius as isize)
            .map(|i| at(i, channel))
            .sum();
        for i in 0..len {
            dst[start + i * step + channel] = ((total + window / 2) / window) as u8;
            let leaving = at(i as isize - radius as isize, channel);
            let entering = at(i as isize + radius as isize + 1, channel);
            total = total + entering - leaving;
        }
    }
}

/// Blurs `picture` in place.
pub fn blur(picture: &mut Picture) {
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || picture.rgb.len() != w * h * 3 {
        return;
    }
    let mut scratch = vec![0_u8; picture.rgb.len()];
    for _ in 0..BLUR_PASSES {
        // Across each row, then down each column.
        for y in 0..h {
            blur_line(&picture.rgb, &mut scratch, y * w * 3, 3, w, BLUR_RADIUS);
        }
        for x in 0..w {
            blur_line(&scratch, &mut picture.rgb, x * 3, w * 3, h, BLUR_RADIUS);
        }
    }
}

/// Takes a picture of the screen rectangle `(left, top, width, height)`, in
/// screen pixels, shrunk by [`SHRINK`]. `None` if Windows will not allow it.
pub fn capture(area: (i32, i32, i32, i32)) -> Option<Picture> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HALFTONE, ReleaseDC, SRCCOPY,
        SelectObject, SetStretchBltMode, StretchBlt,
    };

    let (left, top, width, height) = area;
    let (small_w, small_h) = ((width / SHRINK).max(1), (height / SHRINK).max(1));
    let mut pixels = vec![0_u8; (small_w * small_h * 4) as usize];
    // SAFETY: every handle created here is released here, and the pixel
    // buffer is exactly the size the bitmap header describes.
    let rows = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, small_w, small_h);
        let previous = SelectObject(memory, bitmap.into());
        // Halftone averages the pixels it shrinks, which is a first blur.
        SetStretchBltMode(memory, HALFTONE);
        let copied = StretchBlt(
            memory,
            0,
            0,
            small_w,
            small_h,
            Some(screen),
            left,
            top,
            width,
            height,
            SRCCOPY,
        )
        .as_bool();
        SelectObject(memory, previous);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: small_w,
                // A negative height asks for rows from the top down.
                biHeight: -small_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = if copied {
            GetDIBits(
                screen,
                bitmap,
                0,
                small_h as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        rows
    };
    if rows != small_h {
        return None;
    }
    // Windows stores blue first; egui wants red first, with no fourth byte.
    let rgb = pixels
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect();
    Some(Picture {
        width: small_w as usize,
        height: small_h as usize,
        rgb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: usize, height: usize, colour: [u8; 3]) -> Picture {
        Picture {
            width,
            height,
            rgb: colour.iter().copied().cycle().take(width * height * 3).collect(),
        }
    }

    fn pixel(picture: &Picture, x: usize, y: usize) -> [u8; 3] {
        let i = (y * picture.width + x) * 3;
        [picture.rgb[i], picture.rgb[i + 1], picture.rgb[i + 2]]
    }

    #[test]
    fn a_flat_picture_stays_exactly_the_same() {
        let mut picture = flat(40, 30, [200, 90, 10]);
        let before = picture.clone();
        blur(&mut picture);
        assert_eq!(picture, before);
    }

    #[test]
    fn a_hard_edge_becomes_a_gradual_one() {
        // Left half black, right half white.
        let mut picture = flat(60, 20, [0, 0, 0]);
        for y in 0..20 {
            for x in 30..60 {
                let i = (y * 60 + x) * 3;
                picture.rgb[i..i + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        blur(&mut picture);
        // Far from the edge nothing has changed.
        assert_eq!(pixel(&picture, 2, 10), [0, 0, 0]);
        assert_eq!(pixel(&picture, 57, 10), [255, 255, 255]);
        // At the edge it is mid-grey, and it rises steadily across it.
        let middle = pixel(&picture, 30, 10)[0];
        assert!((100..=160).contains(&middle), "{middle}");
        let row: Vec<u8> = (20..40).map(|x| pixel(&picture, x, 10)[0]).collect();
        assert!(row.windows(2).all(|pair| pair[0] <= pair[1]), "{row:?}");
        assert!(row[0] < 40 && row[19] > 215, "{row:?}");
    }

    #[test]
    fn a_single_bright_dot_is_spread_thin() {
        let mut picture = flat(41, 41, [0, 0, 0]);
        let centre = (20 * 41 + 20) * 3;
        picture.rgb[centre..centre + 3].copy_from_slice(&[255, 255, 255]);
        blur(&mut picture);
        // The dot itself is now faint, and its light has reached its neighbours.
        assert!(pixel(&picture, 20, 20)[0] < 20);
        assert!(pixel(&picture, 24, 20)[0] > 0);
        assert_eq!(pixel(&picture, 0, 0), [0, 0, 0]);
    }

    #[test]
    fn channels_do_not_bleed_into_each_other() {
        let mut picture = flat(30, 30, [255, 0, 0]);
        blur(&mut picture);
        assert!(picture.rgb.chunks_exact(3).all(|p| p == [255, 0, 0]));
    }

    #[test]
    fn odd_sizes_and_bad_data_are_left_alone() {
        let mut tiny = flat(1, 1, [9, 8, 7]);
        blur(&mut tiny);
        assert_eq!(tiny.rgb, [9, 8, 7]);
        let mut broken = Picture {
            width: 10,
            height: 10,
            rgb: vec![1, 2, 3],
        };
        blur(&mut broken);
        assert_eq!(broken.rgb, [1, 2, 3]);
        let mut empty = Picture {
            width: 0,
            height: 0,
            rgb: Vec::new(),
        };
        blur(&mut empty);
        assert!(empty.rgb.is_empty());
    }
}
