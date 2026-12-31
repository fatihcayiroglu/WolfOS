//! What a picture's colours become while it is drawn: an `ImageAttributes`.

use alloc::vec::Vec;

/// Five by five: each of red, green, blue, alpha and one times a row.
pub type Table = [[f32; 5]; 5];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Effect {
    /// Nothing is changed, whatever else is here.
    pub off: bool,
    pub table: Option<Table>,
    /// For greys, another one or none at all.
    pub greys: Option<Option<Table>>,
    pub gamma: Option<f32>,
    pub threshold: Option<f32>,
    /// Colours from one to another are not there.
    pub keys: Option<(u32, u32)>,
    pub instead: Vec<(u32, u32)>,
}
impl Effect {
    pub fn is_none(&self) -> bool {
        self.off || *self == Self::default()
    }
    pub fn of(&self, mut c: u32) -> u32 {
        if self.off {
            return c;
        }
        if let Some((_, new)) = self.instead.iter().find(|(old, _)| *old == c) {
            c = *new;
        }
        let part = |c: u32, shift: u32| c >> shift & 255;
        if let Some((low, high)) = self.keys && [16, 8, 0].iter().all(|&s| (part(low, s)..=part(high, s)).contains(&part(c, s))) {
            return 0;
        }
        let mut all = [16, 8, 0, 24].map(|shift| part(c, shift) as f32 / 255.);
        let grey = part(c, 16) == part(c, 8) && part(c, 8) == part(c, 0);
        if let Some(table) = self.greys.filter(|_| grey).unwrap_or(self.table) {
            let old = [all[0], all[1], all[2], all[3], 1.];
            all = core::array::from_fn(|to| (0..5).map(|from| old[from] * table[from][to]).sum::<f32>().clamp(0., 1.));
        }
        if let Some(edge) = self.threshold {
            all[..3].iter_mut().for_each(|n| *n = if *n > edge { 1. } else { 0. });
        }
        if let Some(gamma) = self.gamma {
            all[..3].iter_mut().for_each(|n| *n = libm::powf(*n, gamma));
        }
        let one = |n: usize| (all[n] * 255. + 0.5) as u32;
        one(3) << 24 | one(0) << 16 | one(1) << 8 | one(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAME: Table = [[1., 0., 0., 0., 0.], [0., 1., 0., 0., 0.], [0., 0., 1., 0., 0.], [0., 0., 0., 1., 0.], [0., 0., 0., 0., 1.]];

    #[test]
    fn colours_are_changed_in_order() {
        let mut e = Effect::default();
        assert!(e.is_none() && e.of(0x1234_5678) == 0x1234_5678);
        // Half as opaque, and red and blue changed.
        e.table = Some([SAME[2], SAME[1], SAME[0], [0., 0., 0., 0.5, 0.], SAME[4]]);
        assert_eq!(e.of(0xff10_2030), 0x8030_2010);
        e.greys = Some(None);
        assert_eq!((e.of(0xff20_2020), e.of(0xff20_2021) >> 24), (0xff20_2020, 0x80));
        e = Effect { keys: Some((0x00f0_0000, 0x00ff_1010)), instead: [(0xff00_ff00, 0xffff_0000)].to_vec(), ..Effect::default() };
        assert_eq!((e.of(0xffff_0000), e.of(0xff00_ff00), e.of(0xffef_0000)), (0, 0, 0xffef_0000));
        e.off = true;
        assert_eq!(e.of(0xffff_0000), 0xffff_0000);
        e = Effect { threshold: Some(0.5), ..Effect::default() };
        assert_eq!(e.of(0xff90_1080), 0xffff_00ff);
        e = Effect { gamma: Some(2.), ..Effect::default() };
        assert_eq!(e.of(0xff80_00ff), 0xff40_00ff);
    }
}
