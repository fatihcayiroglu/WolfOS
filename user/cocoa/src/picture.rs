//! Pictures in files: BMP, PNG and JPEG, read as WolfOS' own programs do.

use alloc::{boxed::Box, vec, vec::Vec};

use wolfos_model::{bmp, deflate, jpeg, png};

/// More than this many pixels are not read.
const MOST: usize = 64 << 20;

/// How wide and high a picture is, and its pixels from the top, each 0xAARRGGBB
/// with its colours already as strong as it is opaque.
pub fn read(bytes: &[u8]) -> Option<(usize, usize, Vec<u32>)> {
    let (width, height, mut pixels) = plain(bytes)?;
    pixels.iter_mut().for_each(|pixel| *pixel = strong(*pixel));
    Some((width, height, pixels))
}
/// The same with its colours as the file has them.
pub fn plain(bytes: &[u8]) -> Option<(usize, usize, Vec<u32>)> {
    if let Ok(picture) = bmp::Picture::parse(bytes) {
        let (width, height) = room(picture.width, picture.height)?;
        let pixels = (0..picture.height).flat_map(|y| (0..picture.width).map(move |x| (x, y))).map(|(x, y)| picture.pixel(x, y) | 0xff00_0000).collect();
        return Some((width, height, pixels));
    }
    if let Ok(picture) = png::Picture::parse(bytes) {
        let (width, height) = room(picture.width, picture.height)?;
        let mut pixels = Vec::with_capacity(width * height);
        let mut window = vec![0u8; deflate::WINDOW];
        let done = picture.rows(window.first_chunk_mut()?, &mut vec![Default::default(); picture.work()], &mut vec![Default::default(); picture.kept()], |_, row| {
            pixels.extend_from_slice(row);
            true
        });
        return (done.is_ok() && pixels.len() == width * height).then_some((width, height, pixels));
    }
    let picture = jpeg::Picture::parse(bytes).ok()?;
    let (width, height) = room(picture.width, picture.height)?;
    let mut pixels = Vec::with_capacity(width * height);
    let mut work = Box::new(jpeg::Work::EMPTY);
    let done = picture.rows(&mut work, &mut vec![Default::default(); picture.coefficients()], &mut vec![Default::default(); picture.samples()], &mut vec![0; width], |_, row| {
        pixels.extend(row.iter().map(|&pixel| pixel | 0xff00_0000));
        true
    });
    (done.is_ok() && pixels.len() == width * height).then_some((width, height, pixels))
}
fn room(width: u32, height: u32) -> Option<(usize, usize)> {
    let (width, height) = (width as usize, height as usize);
    width.checked_mul(height).filter(|&all| all <= MOST).map(|_| (width, height))
}
/// Its colours as strong as it is opaque.
fn strong(pixel: u32) -> u32 {
    let alpha = pixel >> 24;
    let part = |shift: u32| ((pixel >> shift & 0xff) * alpha + 127) / 255 << shift;
    alpha << 24 | part(16) | part(8) | part(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_and_a_damaged_one_is_not() {
        // Two by one: red and blue, bottom up with no fill to spare.
        let mut bmp = b"BM".to_vec();
        for one in [62u32, 0, 54, 40, 2, 1] {
            bmp.extend(one.to_le_bytes());
        }
        bmp.extend([1, 0, 24, 0]);
        bmp.extend([0; 24]);
        bmp.extend([0, 0, 255, 255, 0, 0, 0, 0]);
        assert_eq!(read(&bmp), Some((2, 1, vec![0xffff_0000, 0xff00_00ff])));
        assert_eq!(read(&bmp[..40]), None);
        assert_eq!(read(b"not a picture"), None);
        assert_eq!(strong(0x80ff_0040), 0x8080_0020);
    }
}
