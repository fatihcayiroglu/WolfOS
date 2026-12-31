//! The settings GTK and Qt read, so that their programs have the colours of the
//! desktop (ADR-0629). Nothing in a program is changed: these are the files the
//! toolkits look for by themselves, and where a person has their own, that one is read.

use alloc::{format, string::String};

/// The colours, 0xAARRGGBB, and what else is told of the desktop.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Look {
    pub ground: u32,
    pub field: u32,
    pub button: u32,
    /// A button with the pointer on it, and around things.
    pub other: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub text: u32,
    pub dim: u32,
    /// The accent where the ground is light, with white on it.
    pub light_accent: u32,
    pub dark: bool,
    pub strong: bool,
    pub still: bool,
    /// How large text is, in percent.
    pub size: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum File {
    /// The settings of GTK 3 and 4, and their colours.
    Settings(u8),
    Colours(u8),
    /// What Qt takes its colours from.
    Qt,
    /// All of it as it is, for WolfDarwin and whoever wants to know.
    Desk,
}

const FILES: [(&str, File); 6] = [
    ("/home/.config/gtk-3.0/settings.ini", File::Settings(3)),
    ("/home/.config/gtk-4.0/settings.ini", File::Settings(4)),
    ("/home/.config/gtk-3.0/gtk.css", File::Colours(3)),
    ("/home/.config/gtk-4.0/gtk.css", File::Colours(4)),
    ("/etc/xdg/kdeglobals", File::Qt),
    ("/etc/wolfos/look", File::Desk),
];

pub fn file(full: &str) -> Option<File> {
    FILES.iter().find(|(path, _)| *path == full).map(|(_, file)| *file)
}

/// What a program finds around it so that Qt reads that file: it does for this theme
/// alone, which is a part of Qt itself.
pub const SURROUNDINGS: [&str; 2] = ["QT_QPA_PLATFORMTHEME=kde", "KDE_SESSION_VERSION=5"];

/// The ones for the size of text: none if it is as usual.
pub fn sized(size: u16) -> Option<String> {
    (size != 100).then(|| format!("QT_FONT_DPI={}", 96 * u32::from(size) / 100))
}

fn css(colour: u32) -> String {
    format!("#{:06x}", colour & 0xff_ffff)
}
fn three(colour: u32) -> String {
    format!("{},{},{}", colour >> 16 & 0xff, colour >> 8 & 0xff, colour & 0xff)
}

impl File {
    pub fn text(self, look: Look) -> String {
        match self {
            Self::Settings(version) => settings(version, look),
            Self::Colours(version) => colours(version, look),
            Self::Qt => qt(look),
            Self::Desk => desk(look),
        }
    }
}

fn desk(look: Look) -> String {
    let mut out = format!("dark={}\nstrong={}\nstill={}\nsize={}\n", u8::from(look.dark), u8::from(look.strong), u8::from(look.still), look.size);
    for (name, colour) in [
        ("ground", look.ground), ("field", look.field), ("button", look.button), ("other", look.other),
        ("accent", look.accent), ("on_accent", look.on_accent), ("text", look.text), ("dim", look.dim), ("light_accent", look.light_accent),
    ] {
        out += &format!("{name}={}\n", css(colour));
    }
    out
}

fn settings(version: u8, look: Look) -> String {
    let mut out = String::from("[Settings]\n");
    if look.strong {
        // GTK's own themes with all of it far apart.
        out += if version == 3 { "gtk-theme-name=HighContrastInverse\n" } else { "gtk-theme-name=Default-hc\n" };
    }
    out += &format!("gtk-application-prefer-dark-theme={}\n", u8::from(look.dark));
    if look.still {
        out += "gtk-enable-animations=0\n";
    }
    if look.size != 100 {
        out += &format!("gtk-xft-dpi={}\n", 96 * 1024 * u32::from(look.size) / 100);
    }
    out
}

fn colours(version: u8, look: Look) -> String {
    // The theme with all of it far apart is whole already.
    if look.strong {
        return String::new();
    }
    let [ground, field, button, other, accent, on, text, dim] =
        [look.ground, look.field, look.button, look.other, look.accent, look.on_accent, look.text, look.dim].map(css);
    let mut out = String::new();
    // What libadwaita and programs ask for by name.
    for (name, colour) in [
        ("accent_color", &accent), ("accent_bg_color", &accent), ("accent_fg_color", &on),
        ("window_bg_color", &ground), ("window_fg_color", &text), ("view_bg_color", &field), ("view_fg_color", &text),
        ("headerbar_bg_color", &button), ("headerbar_fg_color", &text), ("sidebar_bg_color", &field), ("sidebar_fg_color", &text),
        ("card_bg_color", &button), ("card_fg_color", &text), ("popover_bg_color", &button), ("popover_fg_color", &text), ("dialog_bg_color", &ground), ("dialog_fg_color", &text),
        ("theme_bg_color", &ground), ("theme_fg_color", &text), ("theme_base_color", &field), ("theme_text_color", &text),
        ("theme_selected_bg_color", &accent), ("theme_selected_fg_color", &on), ("borders", &other),
    ] {
        out += &format!("@define-color {name} {colour};\n");
    }
    // A button that means something by its colour keeps it, and text that is drawn by a
    // style of its own.
    let plain = "button:not(.flat):not(.suggested-action):not(.destructive-action):not(.titlebutton):not(.color)";
    let (bar, title) = if version == 3 { ("headerbar, .titlebar", ".titlebar") } else { ("headerbar", "headerbar") };
    out += &format!(
        "window.background, dialog.background {{ background-color: {ground}; color: {text}; }}
{bar} {{ background-image: none; background-color: {button}; border-color: {other}; color: {text}; box-shadow: none; }}
{title}:backdrop {{ color: {dim}; }}
textview:not(.sourceview) text, treeview.view:not(:selected), iconview:not(:selected), list, listview {{ background-color: {field}; color: {text}; }}
entry, spinbutton {{ background-image: none; background-color: {field}; border-color: {other}; color: {text}; }}
{plain} {{ background-image: none; background-color: {button}; border-color: {other}; color: {text}; text-shadow: none; box-shadow: none; }}
{plain}:hover {{ background-color: {other}; }}
{plain}:disabled {{ color: {dim}; }}
{plain}:checked, {plain}:active, button.suggested-action {{ background-image: none; background-color: {accent}; border-color: {accent}; color: {on}; text-shadow: none; box-shadow: none; }}
menu, .menu, popover.background, popover > contents {{ background-color: {button}; border-color: {other}; color: {text}; }}
*:selected, *:selected:focus, menuitem:hover, modelbutton:hover, selection, text selection, entry selection {{ background-image: none; background-color: {accent}; color: {on}; }}
check:checked, radio:checked, check:indeterminate, radio:indeterminate, switch:checked {{ background-image: none; background-color: {accent}; border-color: {accent}; color: {on}; }}
scale highlight, progressbar progress, levelbar block.filled {{ background-image: none; background-color: {accent}; border-color: {accent}; }}
entry:focus, spinbutton:focus {{ border-color: {accent}; box-shadow: inset 0 0 0 1px {accent}; }}
notebook > header tab:checked {{ box-shadow: inset 0 -3px {accent}; }}
"
    );
    out
}

fn qt(look: Look) -> String {
    let mut out = String::from("[General]\nColorScheme=WolfOS\n\n[KDE]\nwidgetStyle=Fusion\n");
    if look.still {
        out += "AnimationDurationFactor=0\n";
    }
    let part = |name: &str, ground: u32, text: u32, dim: u32| {
        format!(
            "\n[Colors:{name}]\nBackgroundNormal={}\nBackgroundAlternate={}\nForegroundNormal={}\nForegroundInactive={}\nForegroundLink={}\nForegroundVisited={}\nDecorationFocus={}\nDecorationHover={}\n",
            three(ground), three(ground), three(text), three(dim), three(look.accent), three(look.dim), three(look.accent), three(look.accent)
        )
    };
    out += &part("Window", look.ground, look.text, look.dim);
    out += &part("View", look.field, look.text, look.dim);
    out += &part("Button", look.button, look.text, look.dim);
    out += &part("Tooltip", look.button, look.text, look.dim);
    out += &part("Selection", look.accent, look.on_accent, look.on_accent);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIGHT: Look = Look {
        ground: 0xff18_1f2c, field: 0xff10_151f, button: 0xff24_2d3e, other: 0xff34_4056, accent: 0xfff5_a742, on_accent: 0xff12_1722,
        text: 0xffeb_f0f7, dim: 0xffa9_b5c8, light_accent: 0xff96_5200, dark: true, strong: false, still: false, size: 100,
    };

    #[test]
    fn only_these_files_are_told() {
        for (path, what) in FILES {
            assert_eq!(file(path), Some(what));
        }
        assert_eq!((file("/etc/gtk-3.0"), file("/home/.config/kdeglobals"), file("/etc/passwd")), (None, None, None));
    }

    #[test]
    fn gtk_is_told_its_settings() {
        assert_eq!(File::Settings(3).text(NIGHT), "[Settings]\ngtk-application-prefer-dark-theme=1\n");
        let strong = Look { strong: true, still: true, size: 150, ..NIGHT };
        assert_eq!(File::Settings(4).text(strong), "[Settings]\ngtk-theme-name=Default-hc\ngtk-application-prefer-dark-theme=1\ngtk-enable-animations=0\ngtk-xft-dpi=147456\n");
        assert_eq!(File::Colours(3).text(strong), "");
    }

    #[test]
    fn the_colours_are_those_of_the_desktop() {
        for version in [3, 4] {
            let css = File::Colours(version).text(NIGHT);
            assert!(css.contains("@define-color accent_bg_color #f5a742;") && css.contains("window.background, dialog.background { background-color: #181f2c; color: #ebf0f7; }"));
            assert_eq!((css.matches('{').count(), css.matches('(').count()), (css.matches('}').count(), css.matches(')').count()));
            // Nothing was left out of a line, and none is another's name.
            assert!(!css.contains("#;") && css.lines().all(|line| line.ends_with([';', '}'])));
        }
        let qt = File::Qt.text(NIGHT);
        assert!(qt.contains("[Colors:Window]\nBackgroundNormal=24,31,44\n") && qt.contains("[Colors:Selection]\nBackgroundNormal=245,167,66\n") && qt.contains("ForegroundNormal=18,23,34\n"));
        assert_eq!(File::Desk.text(NIGHT), "dark=1\nstrong=0\nstill=0\nsize=100\nground=#181f2c\nfield=#10151f\nbutton=#242d3e\nother=#344056\naccent=#f5a742\non_accent=#121722\ntext=#ebf0f7\ndim=#a9b5c8\nlight_accent=#965200\n");
        assert_eq!((sized(100), sized(125)), (None, Some("QT_FONT_DPI=120".into())));
    }
}
