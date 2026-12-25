//! The look of Onda: the KoemaOS palette and type, carried here as Onda's own copy, and the choice
//! between light and dark, text size, contrast and motion.
//!
//! On KoemaOS the choice is the one made in the settings panel, which Onda only reads (the files
//! `shell.toml` and `appearance.toml` in the `koema` folder of the user's configuration folder). Where
//! there is no such file, Onda follows the desktop's own light or dark setting.
//!
//! The copy: the palette and the high-contrast palette are those of the identity's `tokens.json`
//! (version 2), and `base.css` is the base of the settings panel's sheet (title bar, window controls,
//! side bar, buttons, tooltips) with the class renamed. The test `tests/look.rs` holds the values, so
//! that a test on the other side can tell when the copy drifts.

use std::path::Path;

use serde::Deserialize;

/// A palette: the colours the sheets name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub background: (u8, u8, u8),
    pub card: (u8, u8, u8),
    pub text: (u8, u8, u8),
    pub dimmed: (u8, u8, u8),
    pub border: (u8, u8, u8),
    pub accent: (u8, u8, u8),
    pub on_accent: (u8, u8, u8),
}

pub const DARK: Palette = Palette {
    background: (26, 31, 39),
    card: (42, 49, 60),
    text: (241, 244, 248),
    dimmed: (169, 178, 191),
    border: (50, 58, 70),
    accent: (106, 174, 240),
    on_accent: (11, 30, 54),
};

pub const LIGHT: Palette = Palette {
    background: (243, 245, 248),
    card: (255, 255, 255),
    text: (27, 31, 36),
    dimmed: (91, 100, 114),
    border: (225, 230, 237),
    accent: (31, 95, 168),
    on_accent: (255, 255, 255),
};

/// Every text colour on its background at least 7 to 1, the borders as strong as the text.
pub const DARK_HIGH_CONTRAST: Palette = Palette {
    background: (0, 0, 0),
    card: (0, 0, 0),
    text: (255, 255, 255),
    dimmed: (190, 190, 190),
    border: (255, 255, 255),
    accent: (130, 190, 255),
    on_accent: (0, 0, 0),
};

pub const LIGHT_HIGH_CONTRAST: Palette = Palette {
    background: (255, 255, 255),
    card: (255, 255, 255),
    text: (0, 0, 0),
    dimmed: (64, 64, 64),
    border: (0, 0, 0),
    accent: (0, 64, 160),
    on_accent: (255, 255, 255),
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub dark: bool,
    /// 1.0, 1.25 or 1.5.
    pub text_scale: f64,
    pub high_contrast: bool,
    pub reduce_motion: bool,
    /// How many times faster than usual, from 0.25 to 4.
    pub motion_speed: f64,
    /// The level of the animations is "none".
    pub motion_off: bool,
}

impl Look {
    pub fn new(dark: bool) -> Self {
        Self {
            dark,
            text_scale: 1.0,
            high_contrast: false,
            reduce_motion: false,
            motion_speed: 1.0,
            motion_off: false,
        }
    }

    pub fn palette(&self) -> Palette {
        match (self.dark, self.high_contrast) {
            (true, false) => DARK,
            (false, false) => LIGHT,
            (true, true) => DARK_HIGH_CONTRAST,
            (false, true) => LIGHT_HIGH_CONTRAST,
        }
    }

    /// Whether anything animates.
    pub fn animates(&self) -> bool {
        !self.reduce_motion && !self.motion_off
    }
}

#[derive(Deserialize, Default)]
struct ShellFile {
    theme: Option<String>,
}

#[derive(Deserialize, Default)]
struct AppearanceFile {
    #[serde(default)]
    accessibility: AccessibilityFile,
    #[serde(default)]
    motion: MotionFile,
}

#[derive(Deserialize, Default)]
struct AccessibilityFile {
    text_scale: Option<f64>,
    high_contrast: Option<bool>,
    reduce_motion: Option<bool>,
}

#[derive(Deserialize, Default)]
struct MotionFile {
    level: Option<String>,
    speed: Option<f64>,
}

/// Reads the look from the settings panel's files in `koema_dir`, never writing to them.
/// `desktop_dark` is what the desktop says, for a machine where there is no `shell.toml`.
pub fn read(koema_dir: &Path, desktop_dark: bool) -> Look {
    let mut look = Look::new(desktop_dark);
    if let Ok(text) = std::fs::read_to_string(koema_dir.join("shell.toml")) {
        let file: ShellFile = toml::from_str(&text).unwrap_or_default();
        look.dark = theme_is_dark(koema_dir, file.theme.as_deref().unwrap_or(""));
    }
    if let Ok(text) = std::fs::read_to_string(koema_dir.join("appearance.toml"))
        && let Ok(file) = toml::from_str::<AppearanceFile>(&text)
    {
        let a = file.accessibility;
        // the sizes the settings panel offers, and nothing else
        look.text_scale = a
            .text_scale
            .filter(|s| [1.0, 1.25, 1.5].contains(s))
            .unwrap_or(1.0);
        look.high_contrast = a.high_contrast.unwrap_or(false);
        look.reduce_motion = a.reduce_motion.unwrap_or(false);
        look.motion_off = file.motion.level.as_deref() == Some("none");
        look.motion_speed = file
            .motion
            .speed
            .filter(|s| (0.25..=4.0).contains(s))
            .unwrap_or(1.0);
    }
    look
}

/// The one rule of KoemaOS: a built-in theme says by its name; a theme of a CSS file says with
/// `-koema-color-scheme: light|dark`; one that says nothing, or whose file is not there, is dark.
fn theme_is_dark(koema_dir: &Path, theme: &str) -> bool {
    match theme {
        "" | "Koema Escuro" => true,
        "Koema Claro" => false,
        file => {
            let path = koema_dir.join("themes").join(file);
            let css = std::fs::read_to_string(path).unwrap_or_default();
            declared_scheme(&css).unwrap_or(true)
        }
    }
}

fn declared_scheme(css: &str) -> Option<bool> {
    const NAME: &str = "-koema-color-scheme";
    let mut text = String::new();
    let mut rest = css;
    while let Some(open) = rest.find("/*") {
        text.push_str(&rest[..open]);
        rest = rest[open + 2..].split_once("*/").map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    text.match_indices(NAME).find_map(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + NAME.len()..].trim_start().strip_prefix(':')?;
        let value = after.split([';', '}']).next()?.trim();
        before
            .is_none_or(|c| c.is_whitespace() || c == '{' || c == ';')
            .then(|| match value {
                "light" => Some(false),
                "dark" => Some(true),
                _ => None,
            })?
    })
}

/// Each `font-size: Npx` as `N * scale` px: GTK scales text that has no size of its own, not a size
/// in pixels.
pub fn scale_text(css: &str, scale: f64) -> String {
    const NAME: &str = "font-size:";
    if scale == 1.0 {
        return css.to_owned();
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find(NAME) {
        let (head, tail) = rest.split_at(at + NAME.len());
        out.push_str(head);
        let value = tail.trim_start();
        let number = value
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(value.len());
        match (value[..number].parse::<f64>(), value[number..].strip_prefix("px")) {
            (Ok(size), Some(after)) => {
                out.push_str(&tail[..tail.len() - value.len()]);
                out.push_str(&format!("{}px", (size * scale * 100.0).round() / 100.0));
                rest = after;
            }
            _ => rest = tail,
        }
    }
    out.push_str(rest);
    out
}

/// Divides the time of each transition by `speed`; with no animation, makes them none.
pub fn scale_motion(css: &str, speed: f64, animates: bool) -> String {
    let mut out = Vec::new();
    for line in css.lines() {
        let Some(at) = line.find("transition:") else {
            out.push(line.to_owned());
            continue;
        };
        if !animates {
            // only the declaration: what follows it on the line closes the rule
            let after = line[at..].split_once(';').map_or("", |(_, after)| after);
            out.push(format!("{}transition: none;{after}", &line[..at]));
            continue;
        }
        let mut line = line.to_owned();
        if speed != 1.0
            && let Some(ms) = line.find("83ms")
        {
            line.replace_range(ms..ms + 4, &format!("{}ms", (83.0 / speed).round()));
        }
        out.push(line);
    }
    out.join("\n")
}

fn define(name: &str, (r, g, b): (u8, u8, u8)) -> String {
    format!("@define-color koema_{name} rgb({r}, {g}, {b});\n")
}

/// The style sheet in force: the palette as named colours, then the base and Onda's own rules.
pub fn css(look: &Look) -> String {
    let p = look.palette();
    let (hover, pressed, close_hover, close_pressed) = if look.dark {
        (
            "rgba(255, 255, 255, 0.10)",
            "rgba(255, 255, 255, 0.05)",
            "rgb(196, 43, 28)",
            "rgb(168, 36, 24)",
        )
    } else {
        (
            "rgba(0, 0, 0, 0.06)",
            "rgba(0, 0, 0, 0.10)",
            "rgb(196, 43, 28)",
            "rgb(168, 36, 24)",
        )
    };
    let mut head = String::new();
    for (name, color) in [
        ("background", p.background),
        ("card", p.card),
        ("text", p.text),
        ("dimmed", p.dimmed),
        ("border", p.border),
        ("accent", p.accent),
        ("on_accent", p.on_accent),
    ] {
        head += &define(name, color);
    }
    head += &format!(
        "@define-color koema_button_hover {hover};\n@define-color koema_button_pressed {pressed};\n@define-color koema_close_hover {close_hover};\n@define-color koema_close_pressed {close_pressed};\n@define-color koema_close_icon rgb(255, 255, 255);\n"
    );
    let rules = format!(
        "{}\n{}",
        include_str!("look/base.css"),
        include_str!("look/onda.css")
    );
    let rules = scale_motion(
        &scale_text(&rules, look.text_scale),
        look.motion_speed,
        look.animates(),
    );
    head + &rules
}

/// The class a window carries: the base class and which scheme it is in.
pub fn classes(look: &Look) -> [&'static str; 2] {
    ["koema-onda", if look.dark { "escuro" } else { "claro" }]
}
