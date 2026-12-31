//! Sheets, by the names printers have for them (PWG 5101.1): those say how large they are.

use alloc::{format, string::String};

/// What the older half of programs calls some of them.
const SHORT: [(&str, &str); 14] = [
    ("A3", "iso_a3_297x420mm"),
    ("A4", "iso_a4_210x297mm"),
    ("A5", "iso_a5_148x210mm"),
    ("A6", "iso_a6_105x148mm"),
    ("ISOB5", "iso_b5_176x250mm"),
    ("B5", "jis_b5_182x257mm"),
    ("Letter", "na_letter_8.5x11in"),
    ("Legal", "na_legal_8.5x14in"),
    ("Tabloid", "na_ledger_11x17in"),
    ("Executive", "na_executive_7.25x10.5in"),
    ("Statement", "na_invoice_5.5x8.5in"),
    ("Env10", "na_number-10_4.125x9.5in"),
    ("EnvDL", "iso_dl_110x220mm"),
    ("EnvC5", "iso_c5_162x229mm"),
];

/// A number like `8.5`, in thousandths.
fn thousandths(text: &str) -> Option<u32> {
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() || whole.len() > 5 || part.len() > 9 || !whole.bytes().chain(part.bytes()).all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut low = 0;
    for n in 0..3 {
        low = low * 10 + u32::from(part.as_bytes().get(n).map_or(0, |digit| digit - b'0'));
    }
    Some(whole.parse::<u32>().ok()? * 1000 + low)
}

/// How wide and high a sheet is, in hundredths of a millimetre, by its name.
pub fn size(name: &str) -> Option<(u32, u32)> {
    let sizes = name.rsplit('_').next()?;
    let (sizes, inches) = match sizes.strip_suffix("mm") {
        Some(sizes) => (sizes, false),
        None => (sizes.strip_suffix("in")?, true),
    };
    let (wide, high) = sizes.split_once('x')?;
    let of = |text| thousandths(text).map(|number| if inches { (u64::from(number) * 254 / 100) as u32 } else { number / 10 });
    Some((of(wide)?, of(high)?)).filter(|&(wide, high)| wide != 0 && high != 0)
}
/// The same in points, of which 72 are an inch.
pub fn points(size: (u32, u32)) -> (u32, u32) {
    let of = |number: u32| ((u64::from(number) * 72 + 1270) / 2540) as u32;
    (of(size.0), of(size.1))
}
/// What it is called where names have to be short; None if it can't be one of those.
pub fn short(name: &str) -> Option<String> {
    if let Some(one) = SHORT.iter().find(|one| one.1 == name) {
        return Some(one.0.into());
    }
    let (wide, high) = points(size(name)?);
    Some(format!("w{wide}h{high}"))
}
/// The printer's name of what a program means: a name of either kind, or how large it is,
/// as `Custom.210x297mm` or in points.
pub fn full(name: &str) -> Option<String> {
    // More may be said of it, as where it lies.
    let name = name.split(',').next().unwrap_or(name);
    if let Some(one) = SHORT.iter().find(|one| one.0.eq_ignore_ascii_case(name)) {
        return Some(one.1.into());
    }
    if size(name).is_some() && name.contains('_') {
        return Some(name.into());
    }
    let words = name.strip_prefix("Custom.");
    if let Some(words) = words.filter(|words| words.ends_with("mm") || words.ends_with("in")) {
        size(words)?;
        return Some(format!("custom_wolfos_{words}"));
    }
    let (wide, high) = words.and_then(|words| words.split_once('x')).or_else(|| name.strip_prefix('w')?.split_once('h'))?;
    // In tenths of a millimetre.
    let of = |text: &str| thousandths(text.strip_suffix("pt").unwrap_or(text)).filter(|&number| number != 0).map(|number| ((u64::from(number) * 254 + 36_000) / 72_000) as u32);
    let (wide, high) = (of(wide)?, of(high)?);
    // A sheet that has a name is that one.
    let near = |one: &&(&str, &str)| size(one.1).is_some_and(|size| size.0.abs_diff(wide * 10) < 60 && size.1.abs_diff(high * 10) < 60);
    Some(SHORT.iter().find(near).map_or_else(|| format!("custom_wolfos_{}.{}x{}.{}mm", wide / 10, wide % 10, high / 10, high % 10), |one| one.1.into()))
}
