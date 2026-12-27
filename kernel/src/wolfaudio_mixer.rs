//! Bounded native signed PCM16 stereo mixer. This fixed-point model has
//! no allocations, floating point, device access or implicit amplification.
//! Data already belongs to the kernel. A device/application ABI must validate
//! its permissions and copy bounds before calling the mixer.

pub const MAX_STREAMS: usize = 8;
const UNITY: u16 = 256;
pub type Stereo = (i16, i16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gain(u16);

impl Gain {
    /// Q8 amplitude: zero mutes, 256 is unity, larger values are refused.
    pub const fn new(q8: u16) -> Option<Self> {
        if q8 <= UNITY { Some(Self(q8)) } else { None }
    }
}

/// One frame from each active stream. Sum with full precision, apply master
/// gain once, and saturate both channels independently. No signed wrapping.
/// Rounding is towards zero. Empty input is a silent frame.
pub fn mix_frame(inputs: &[(Stereo, Gain)], master: Gain) -> Option<Stereo> {
    if inputs.len() > MAX_STREAMS { return None; }
    let mut left = 0i64;
    let mut right = 0i64;
    for &((l, r), gain) in inputs {
        left += i64::from(l) * i64::from(gain.0);
        right += i64::from(r) * i64::from(gain.0);
    }
    let output = |v: i64| {
        (v * i64::from(master.0) / (i64::from(UNITY) * i64::from(UNITY)))
            .clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    };
    Some((output(left), output(right)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(q: u16) -> Gain { Gain::new(q).unwrap() }

    #[test]
    fn gain_range_and_mute() {
        assert_eq!(Gain::new(257), None);
        assert_eq!(Gain::new(u16::MAX), None);
        assert_eq!(mix_frame(&[], g(256)), Some((0, 0)));
        assert_eq!(mix_frame(&[((-1234, 4321), g(256))], g(0)), Some((0, 0)));
        assert_eq!(mix_frame(&[((-1234, 4321), g(0))], g(256)), Some((0, 0)));
    }

    #[test]
    fn channel_independent_mix_and_volume() {
        let inputs = [((1000, -3000), g(128)), ((2000, 4000), g(256))];
        assert_eq!(mix_frame(&inputs, g(256)), Some((2500, 2500)));
        assert_eq!(mix_frame(&inputs, g(128)), Some((1250, 1250)));
        assert_eq!(mix_frame(&[((-3, 3), g(128))], g(128)), Some((0, 0)));
        assert_eq!(mix_frame(&[((i16::MIN, i16::MAX), g(256))], g(256)), Some((i16::MIN, i16::MAX)));
    }

    #[test]
    fn bounded_saturation_and_no_early_clip() {
        let all = [((i16::MAX, i16::MIN), g(256)); MAX_STREAMS];
        assert_eq!(mix_frame(&all, g(256)), Some((i16::MAX, i16::MIN)));
        assert_eq!(mix_frame(&all, g(32)), Some((i16::MAX, i16::MIN)));
        assert_eq!(mix_frame(&all, g(16)), Some((16383, -16384)));
        let too_many = [((0, 0), g(256)); MAX_STREAMS + 1];
        assert_eq!(mix_frame(&too_many, g(256)), None);
    }
}
