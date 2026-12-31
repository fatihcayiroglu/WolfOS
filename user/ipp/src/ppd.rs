//! What a printer can, as the older half of programs wants to read it: a "PPD" file made of
//! what the printer said of itself.

use alloc::{format, string::String, vec::Vec};
use core::fmt::Write as _;

use crate::{
    media,
    message::Group,
    printer::{Known, takes},
};

/// The most sheets that are listed.
const SHEETS: usize = 64;

/// As it may stand between quotes there.
fn plain(text: &str) -> String {
    text.chars().filter(|one| matches!(one, ' '..='~') && !matches!(one, '"' | '<' | '>' | '(' | ')' | '*' | ':' | '/')).take(60).collect()
}
/// Something the person chooses one of.
fn choice(out: &mut String, order: u32, name: &str, words: &str, usual: &str, all: &[(String, String)]) {
    let _ = writeln!(out, "*OpenUI *{name}/{words}: PickOne\n*OrderDependency: {order} AnySetup *{name}\n*Default{name}: {usual}");
    for (one, words) in all {
        let _ = writeln!(out, "*{name} {one}/{words}: \"\"");
    }
    let _ = writeln!(out, "*CloseUI: *{name}");
}

pub fn make(known: &Known, printer: &Group) -> String {
    let model = Some(plain(printer.word("printer-make-and-model").unwrap_or(""))).filter(|model| !model.is_empty()).unwrap_or_else(|| known.name.clone());
    let maker = model.split(' ').next().unwrap_or("Printer");
    let colour = printer.yes("color-supported") == Some(true);
    let mut out = format!(
        "*PPD-Adobe: \"4.3\"\n*FormatVersion: \"4.3\"\n*FileVersion: \"1.0\"\n*LanguageVersion: English\n*LanguageEncoding: ISOLatin1\n*PCFileName: \"WOLFOS.PPD\"\n*Product: \"({model})\"\n*Manufacturer: \"{maker}\"\n*ModelName: \"{model}\"\n*ShortNickName: \"{:.31}\"\n*NickName: \"{model}\"\n*PSVersion: \"(3010.000) 0\"\n*LanguageLevel: \"3\"\n*FileSystem: False\n*ColorDevice: {}\n*DefaultColorSpace: {}\n*cupsVersion: 2.4\n*cupsLanguages: \"en\"\n",
        model,
        if colour { "True" } else { "False" },
        if colour { "RGB" } else { "Gray" },
    );
    for format in ["application/pdf", "image/jpeg", "image/png"] {
        if takes(printer, format) {
            let _ = writeln!(out, "*cupsFilter2: \"{format} {format} 0 -\"");
        }
    }

    // The sheets: name, wide, high, in points.
    let mut sheets: Vec<(String, u32, u32)> = Vec::new();
    let usual = printer.word("media-default").and_then(media::short);
    let all = printer.get("media-supported").map(|all| all.words().collect::<Vec<_>>()).unwrap_or_default();
    for name in printer.word("media-default").into_iter().chain(all) {
        // How small and how large one of your own can be is not a sheet.
        if name.starts_with("custom_min") || name.starts_with("custom_max") {
            continue;
        }
        if let (Some(short), Some(size)) = (media::short(name), media::size(name))
            && sheets.len() < SHEETS
            && sheets.iter().all(|one| one.0 != short)
        {
            let (wide, high) = media::points(size);
            sheets.push((short, wide, high));
        }
    }
    if sheets.is_empty() {
        sheets.push(("A4".into(), 595, 842));
    }
    let usual = usual.unwrap_or_else(|| sheets[0].0.clone());
    let named: Vec<(String, String)> = sheets.iter().map(|one| (one.0.clone(), one.0.clone())).collect();
    choice(&mut out, 10, "PageSize", "Sheet", &usual, &named);
    choice(&mut out, 10, "PageRegion", "Sheet", &usual, &named);
    // Where nothing can be printed, in points.
    let edge = |side: &str| printer.get(&format!("media-{side}-margin-supported")).and_then(|all| all.values.iter().filter_map(|one| one.as_number()).max()).map_or(12, |edge| media::points((edge.clamp(0, 5000) as u32, 0)).0);
    let (left, bottom, right, top) = (edge("left"), edge("bottom"), edge("right"), edge("top"));
    let _ = writeln!(out, "*DefaultImageableArea: {usual}");
    for (name, wide, high) in &sheets {
        let _ = writeln!(out, "*ImageableArea {name}: \"{left} {bottom} {} {}\"", wide.saturating_sub(right), high.saturating_sub(top));
    }
    let _ = writeln!(out, "*DefaultPaperDimension: {usual}");
    for (name, wide, high) in &sheets {
        let _ = writeln!(out, "*PaperDimension {name}: \"{wide} {high}\"");
    }

    let two = |one: &str, words: &str| (String::from(one), String::from(words));
    if printer.get("sides-supported").is_some_and(|all| all.words().any(|one| one.starts_with("two-sided"))) {
        let usual = match printer.word("sides-default") {
            Some("two-sided-long-edge") => "DuplexNoTumble",
            Some("two-sided-short-edge") => "DuplexTumble",
            _ => "None",
        };
        choice(&mut out, 20, "Duplex", "Both sides", usual, &[two("None", "Off"), two("DuplexNoTumble", "Long edge"), two("DuplexTumble", "Short edge")]);
    }
    if colour {
        let usual = if printer.word("print-color-mode-default").is_some_and(|mode| mode.contains("monochrome")) { "Gray" } else { "RGB" };
        choice(&mut out, 20, "ColorModel", "Colour", usual, &[two("Gray", "Black and white"), two("RGB", "Colour")]);
    }
    out.push_str("*DefaultFont: Courier\n*Font Courier: Standard \"(1.05)\" Standard ROM\n");
    out
}

/// What a program chose of that, as printers are told: the name and the value.
pub fn chosen(name: &str, value: &str) -> Option<(&'static str, String)> {
    Some(match (name, value) {
        ("PageSize" | "PageRegion" | "media", _) => ("media", media::full(value)?),
        ("Duplex", "None") => ("sides", "one-sided".into()),
        ("Duplex", "DuplexNoTumble") => ("sides", "two-sided-long-edge".into()),
        ("Duplex", "DuplexTumble") => ("sides", "two-sided-short-edge".into()),
        ("ColorModel", "Gray") => ("print-color-mode", "monochrome".into()),
        ("ColorModel", "RGB") => ("print-color-mode", "color".into()),
        _ => return None,
    })
}
