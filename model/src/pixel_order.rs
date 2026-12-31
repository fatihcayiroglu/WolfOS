//! The order of a framebuffer's colours (ADR-0606).
//!
//! The desktop composes 0x00RRGGBB pixels: blue in the lowest byte, the order
//! UEFI calls blue-green-red-reserved and most firmware sets up. Some GOP
//! implementations and video BIOSes give red in the lowest byte instead. Both
//! are told apart by the shifts Limine reports for each colour; any other
//! layout is not one the desktop draws on.

/// Where red, green and blue sit in a 32-bit pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Blue in bits 0..8, green 8..16, red 16..24.
    BlueFirst,
    /// Red in bits 0..8, green 8..16, blue 16..24.
    RedFirst,
}

impl Order {
    /// The order for Limine's red, green and blue shifts, with 8 bits each
    /// in a 32-bit pixel. `None` for any other placement.
    pub fn of(shifts: (u8, u8, u8)) -> Option<Self> {
        match shifts {
            (16, 8, 0) => Some(Self::BlueFirst),
            (0, 8, 16) => Some(Self::RedFirst),
            _ => None,
        }
    }

    /// The word to store for a composed 0x00RRGGBB pixel.
    #[inline(always)]
    pub fn put(self, rgb: u32) -> u32 {
        match self {
            Self::BlueFirst => rgb,
            Self::RedFirst => (rgb & 0x0000_ff00) | (rgb & 0x00ff_0000) >> 16 | (rgb & 0x0000_00ff) << 16,
        }
    }

    /// The name the log gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::BlueFirst => "bgrx",
            Self::RedFirst => "rgbx",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_two_orders_and_nothing_else() {
        assert_eq!(Order::of((16, 8, 0)), Some(Order::BlueFirst));
        assert_eq!(Order::of((0, 8, 16)), Some(Order::RedFirst));
        for other in [(24, 16, 8), (8, 16, 24), (11, 5, 0), (10, 5, 0), (16, 0, 8), (0, 0, 0)] {
            assert_eq!(Order::of(other), None, "{other:?}");
        }
    }

    #[test]
    fn places_each_colour_where_its_shift_says() {
        for (shifts, order) in [((16u8, 8u8, 0u8), Order::BlueFirst), ((0, 8, 16), Order::RedFirst)] {
            for (r, g, b) in [(0x12u32, 0x34u32, 0x56u32), (0xff, 0, 0), (0, 0xff, 0), (0, 0, 0xff), (0xff, 0xff, 0xff)] {
                let word = order.put(r << 16 | g << 8 | b);
                assert_eq!(word >> shifts.0 & 0xff, r, "{order:?}");
                assert_eq!(word >> shifts.1 & 0xff, g, "{order:?}");
                assert_eq!(word >> shifts.2 & 0xff, b, "{order:?}");
                assert_eq!(word >> 24, 0, "the reserved byte stays clear");
            }
        }
    }

    #[test]
    fn drops_what_composition_left_in_the_top_byte_only_when_reordering() {
        // The first order stores the word as composed, as before.
        assert_eq!(Order::BlueFirst.put(0xff12_3456), 0xff12_3456);
        assert_eq!(Order::RedFirst.put(0xff12_3456), 0x0056_3412);
    }
}
