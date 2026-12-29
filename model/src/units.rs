//! Units and how they become each other (ADR-0527), for the calculator.

/// A unit: its sign, its name, and what one of it is in the group's first
/// unit; for temperatures also what is added before.
pub struct Unit {
    pub sign: &'static str,
    pub name: &'static str,
    times: f64,
    before: f64,
}

const fn unit(sign: &'static str, name: &'static str, times: f64) -> Unit {
    Unit { sign, name, times, before: 0.0 }
}

pub struct Group {
    pub name: &'static str,
    pub units: &'static [Unit],
}

/// Those whose size is laid down by a convention are exact.
pub const GROUPS: [Group; 12] = [
    Group { name: "Length", units: &[
        unit("m", "metres", 1.0), unit("mm", "millimetres", 1e-3), unit("cm", "centimetres", 1e-2), unit("km", "kilometres", 1e3),
        unit("um", "micrometres", 1e-6), unit("in", "inches", 0.0254), unit("ft", "feet", 0.3048), unit("yd", "yards", 0.9144),
        unit("mi", "miles", 1609.344), unit("nmi", "nautical miles", 1852.0),
    ] },
    Group { name: "Mass", units: &[
        unit("kg", "kilograms", 1.0), unit("g", "grams", 1e-3), unit("mg", "milligrams", 1e-6), unit("t", "tonnes", 1e3),
        unit("oz", "ounces", 0.028_349_523_125), unit("lb", "pounds", 0.453_592_37), unit("st", "stones", 6.350_293_18),
    ] },
    Group { name: "Heat", units: &[
        Unit { sign: "C", name: "degrees Celsius", times: 1.0, before: 0.0 },
        Unit { sign: "F", name: "degrees Fahrenheit", times: 5.0 / 9.0, before: -32.0 },
        Unit { sign: "K", name: "kelvins", times: 1.0, before: -273.15 },
    ] },
    Group { name: "Area", units: &[
        unit("m2", "square metres", 1.0), unit("cm2", "square centimetres", 1e-4), unit("km2", "square kilometres", 1e6),
        unit("ha", "hectares", 1e4), unit("da", "decares (donum)", 1e3), unit("ft2", "square feet", 0.092_903_04), unit("ac", "acres", 4_046.856_422_4),
    ] },
    Group { name: "Volume", units: &[
        unit("l", "litres", 1.0), unit("ml", "millilitres", 1e-3), unit("m3", "cubic metres", 1e3),
        unit("tsp", "US teaspoons", 0.004_928_921_593_75), unit("cup", "US cups", 0.236_588_236_5), unit("floz", "US fluid ounces", 0.029_573_529_562_5),
        unit("gal", "US gallons", 3.785_411_784), unit("igal", "imperial gallons", 4.546_09),
    ] },
    Group { name: "Speed", units: &[
        unit("m/s", "metres a second", 1.0), unit("km/h", "kilometres an hour", 1.0 / 3.6), unit("mph", "miles an hour", 0.447_04), unit("kn", "knots", 1852.0 / 3600.0),
    ] },
    Group { name: "Time", units: &[
        unit("s", "seconds", 1.0), unit("ms", "milliseconds", 1e-3), unit("min", "minutes", 60.0), unit("h", "hours", 3600.0),
        unit("d", "days", 86_400.0), unit("wk", "weeks", 604_800.0), unit("yr", "years of 365.25 days", 31_557_600.0),
    ] },
    Group { name: "Data", units: &[
        unit("B", "bytes", 1.0), unit("bit", "bits", 0.125), unit("kB", "kilobytes", 1e3), unit("MB", "megabytes", 1e6), unit("GB", "gigabytes", 1e9), unit("TB", "terabytes", 1e12),
        unit("KiB", "kibibytes", 1024.0), unit("MiB", "mebibytes", 1_048_576.0), unit("GiB", "gibibytes", 1_073_741_824.0), unit("TiB", "tebibytes", 1_099_511_627_776.0),
    ] },
    Group { name: "Pressure", units: &[
        unit("Pa", "pascals", 1.0), unit("hPa", "hectopascals", 100.0), unit("kPa", "kilopascals", 1e3), unit("bar", "bars", 1e5),
        unit("atm", "atmospheres", 101_325.0), unit("psi", "pounds a square inch", 6_894.757_293_168_361), unit("mmHg", "millimetres of mercury", 133.322_387_415),
    ] },
    Group { name: "Energy", units: &[
        unit("J", "joules", 1.0), unit("kJ", "kilojoules", 1e3), unit("cal", "calories", 4.184), unit("kcal", "kilocalories", 4184.0),
        unit("Wh", "watt hours", 3600.0), unit("kWh", "kilowatt hours", 3.6e6), unit("eV", "electronvolts", 1.602_176_634e-19),
    ] },
    Group { name: "Power", units: &[
        unit("W", "watts", 1.0), unit("kW", "kilowatts", 1e3), unit("MW", "megawatts", 1e6), unit("hp", "mechanical horsepower", 745.699_871_582_270_2), unit("PS", "metric horsepower", 735.498_75),
    ] },
    Group { name: "Angle", units: &[
        unit("deg", "degrees", 1.0), unit("rad", "radians", 180.0 / super::real::PI), unit("grad", "gradians", 0.9), unit("turn", "turns", 360.0),
        unit("'", "minutes of arc", 1.0 / 60.0), unit("\"", "seconds of arc", 1.0 / 3600.0),
    ] },
];

impl Unit {
    /// `value` of this unit in `to`, one of the same group.
    pub fn in_other(&self, value: f64, to: &Unit) -> f64 {
        if core::ptr::eq(self, to) { value } else { (value + self.before) * self.times / to.times - to.before }
    }
}

/// The unit with this sign: as it is written, or else in any letters, as long
/// as that leaves one only.
pub fn find(sign: &str) -> Option<(usize, usize)> {
    let all = || GROUPS.iter().enumerate().flat_map(|(group, all)| all.units.iter().enumerate().map(move |(n, unit)| (group, n, unit)));
    if let Some((group, n, _)) = all().find(|(_, _, unit)| unit.sign == sign) {
        return Some((group, n));
    }
    let mut like = all().filter(|(_, _, unit)| unit.sign.eq_ignore_ascii_case(sign));
    let (group, n, _) = like.next()?;
    like.next().is_none().then_some((group, n))
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::super::real;
    use super::*;
    use std::string::{String, ToString};

    fn becomes(value: f64, from: &str, to: &str) -> String {
        let ((group, from), (other, to)) = (find(from).unwrap(), find(to).unwrap());
        assert_eq!(group, other);
        let units = GROUPS[group].units;
        real::write(units[from].in_other(value, &units[to]), &mut [0; real::TEXT]).to_string()
    }

    #[test]
    fn units_become_each_other() {
        for (value, from, to, want) in [
            (5.0, "km", "mi", "3.10685596119"), (1.0, "mi", "m", "1609.344"), (12.0, "in", "ft", "1"), (100.0, "C", "F", "212"), (32.0, "F", "C", "0"),
            (0.0, "K", "C", "-273.15"), (-40.0, "F", "C", "-40"), (1.0, "lb", "g", "453.59237"), (1.0, "ac", "m2", "4046.8564224"), (2.0, "ha", "da", "20"),
            (100.0, "km/h", "m/s", "27.7777777778"), (1.0, "GiB", "MB", "1073.741824"), (8.0, "bit", "B", "1"), (1.0, "atm", "mmhg", "759.999891726"),
            (1.0, "kWh", "kJ", "3600"), (1.0, "turn", "rad", "6.28318530718"), (1.0, "gal", "l", "3.785411784"), (1.0, "wk", "h", "168"), (90.0, "'", "deg", "1.5"),
        ] {
            assert_eq!(becomes(value, from, to), want, "{value} {from} in {to}");
        }
    }

    #[test]
    fn each_unit_has_its_own_sign_and_comes_back() {
        for (group, all) in GROUPS.iter().enumerate() {
            for (n, unit) in all.units.iter().enumerate() {
                assert_eq!(find(unit.sign), Some((group, n)), "{}", unit.sign);
                for to in all.units {
                    let back = to.in_other(unit.in_other(37.5, to), unit);
                    assert!((back - 37.5).abs() < 1e-12, "{} {} {back}", unit.sign, to.sign);
                }
            }
        }
        // mW is not MW, and there is no such unit here.
        assert_eq!((find("KM"), find("none"), find("")), (find("km"), None, None));
    }
}
