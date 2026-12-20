//! The copy of the look, and how the choice of the settings panel is read.

mod common;

use koema_onda::look::*;

fn koema_dir(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

#[test]
fn the_palette_is_the_one_of_the_identity() {
    // the values of `tokens.json` version 2 that the copy holds: a test on the other side compares them
    assert_eq!(DARK.background, (26, 31, 39));
    assert_eq!(DARK.card, (42, 49, 60));
    assert_eq!(DARK.text, (241, 244, 248));
    assert_eq!(DARK.dimmed, (169, 178, 191));
    assert_eq!(DARK.border, (50, 58, 70));
    assert_eq!(DARK.accent, (106, 174, 240));
    assert_eq!(DARK.on_accent, (11, 30, 54));
    assert_eq!(LIGHT.background, (243, 245, 248));
    assert_eq!(LIGHT.card, (255, 255, 255));
    assert_eq!(LIGHT.text, (27, 31, 36));
    assert_eq!(LIGHT.dimmed, (91, 100, 114));
    assert_eq!(LIGHT.border, (225, 230, 237));
    assert_eq!(LIGHT.accent, (31, 95, 168));
    assert_eq!(LIGHT.on_accent, (255, 255, 255));
    assert_eq!(DARK_HIGH_CONTRAST.dimmed, (190, 190, 190));
    assert_eq!(LIGHT_HIGH_CONTRAST.accent, (0, 64, 160));
}

#[test]
fn with_no_koema_the_desktop_decides() {
    common::setup();
    let none = koema_dir(&[]);
    assert!(read(none.path(), true).dark);
    assert!(!read(none.path(), false).dark);
    assert_eq!(read(none.path(), false).text_scale, 1.0);
}

#[test]
fn on_koemaos_the_theme_and_the_accessibility_options_are_followed() {
    common::setup();
    let light = koema_dir(&[
        ("shell.toml", "theme = \"Koema Claro\"\n"),
        (
            "appearance.toml",
            "[accessibility]\ntext_scale = 1.5\nhigh_contrast = true\nreduce_motion = true\n[motion]\nlevel = \"none\"\nspeed = 2.0\n",
        ),
    ]);
    let look = read(light.path(), true);
    assert!(!look.dark, "the theme wins over the desktop");
    assert_eq!(look.text_scale, 1.5);
    assert!(look.high_contrast && look.reduce_motion && look.motion_off);
    assert_eq!(look.motion_speed, 2.0);
    assert_eq!(look.palette(), LIGHT_HIGH_CONTRAST);
    assert!(!look.animates());
    // an empty theme is the dark one, as on KoemaOS; a theme of a file says by its own line
    assert!(read(koema_dir(&[("shell.toml", "")]).path(), false).dark);
    let own = koema_dir(&[
        ("shell.toml", "theme = \"mine.css\"\n"),
        (
            "themes/mine.css",
            "/* -koema-color-scheme: dark; */ bar { -koema-color-scheme: light; }",
        ),
    ]);
    assert!(!read(own.path(), true).dark);
    // values the panel does not offer are the defaults
    let odd = koema_dir(&[(
        "appearance.toml",
        "[accessibility]\ntext_scale = 7.0\n[motion]\nspeed = 99.0\n",
    )]);
    let look = read(odd.path(), true);
    assert_eq!((look.text_scale, look.motion_speed), (1.0, 1.0));
}

#[test]
fn the_sheet_names_the_palette_and_scales_the_text_and_the_motion() {
    let mut look = Look::new(true);
    let normal = css(&look);
    assert!(normal.contains("@define-color koema_accent rgb(106, 174, 240);"));
    assert!(normal.contains("font-size: 14px"));
    assert!(normal.contains("83ms"));
    look.text_scale = 1.5;
    look.motion_speed = 2.0;
    let big = css(&look);
    assert!(big.contains("font-size: 21px") && !big.contains("font-size: 14px"));
    assert!(big.contains("42ms"));
    look.reduce_motion = true;
    assert!(!css(&look).contains("83ms"));
    assert!(!css(&Look::new(false)).contains("rgb(106, 174, 240)"));
}
