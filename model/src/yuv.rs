//! Pictures as cameras send them, YUY2 (ADR-0486), in red, green and blue.

/// The bytes of a YUY2 picture; None if its width is odd or it has none.
pub const fn yuy2_bytes(width: u16, height: u16) -> Option<usize> {
    if width == 0 || height == 0 || width % 2 != 0 { None } else { Some(width as usize * height as usize * 2) }
}

/// Two neighbours, Y U Y V, as 0xffRRGGBB: BT.601 with black at 16 and white
/// at 235, which a camera that says nothing else has (UVC 1.5, 3.9.2.6).
pub fn rgb([y0, u, y1, v]: [u8; 4]) -> [u32; 2] {
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    [y0, y1].map(|y| {
        let y = 298 * (i32::from(y) - 16) + 128;
        let part = |value: i32| (value >> 8).clamp(0, 255) as u32;
        0xff00_0000 | part(y + 409 * v) << 16 | part(y - 100 * u - 208 * v) << 8 | part(y + 516 * u)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colours() {
        assert_eq!(rgb([16, 128, 235, 128]), [0xff00_0000, 0xffff_ffff]);
        // Red, green and blue at their fullest, and beyond what there is.
        for (yuv, colour) in [([81, 90, 240], 0xff0000), ([145, 54, 34], 0x00ff00), ([41, 240, 110], 0x0000ff)] {
            let [y, u, v] = yuv;
            let [pixel, _] = rgb([y, u, y, v]);
            for shift in [0, 8, 16] {
                assert!((pixel >> shift & 255).abs_diff(colour >> shift & 255) <= 2, "{pixel:x}");
            }
        }
        for extreme in [[0, 0, 0, 0], [255; 4], [255, 0, 0, 255]] { rgb(extreme); }
        assert_eq!((yuy2_bytes(320, 240), yuy2_bytes(321, 240), yuy2_bytes(320, 0)), (Some(153_600), None, None));
    }
}
