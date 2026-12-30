//! What Onda tells the system it opens: the desktop entry that lives with the program.

use std::process::Command;

use gtk4::gio;

const ENTRY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/org.koema.Onda.desktop");

fn key(name: &str) -> String {
    std::fs::read_to_string(ENTRY)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")).map(str::to_owned))
        .unwrap_or_else(|| panic!("the entry has no {name}"))
}

#[test]
fn the_desktop_entry_is_valid_and_says_what_onda_opens() {
    // the checker of the desktop-file-utils, when this machine has it
    match Command::new("desktop-file-validate").arg(ENTRY).output() {
        Ok(output) => assert!(
            output.status.success(),
            "desktop-file-validate: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(_) => println!("desktop-file-validate is not installed here: only the keys are checked"),
    }
    assert_eq!(key("Name"), "Onda");
    assert_eq!(key("Icon"), "org.koema.Onda");
    assert!(
        key("Exec").starts_with("koema-onda ") && key("Exec").contains("%U"),
        "the command takes the files"
    );
    // the comment in the three languages
    assert!(!key("Comment").is_empty() && !key("Comment[en]").is_empty() && !key("Comment[es]").is_empty());
    // music and video are what it opens, and the kinds are the ones the player's own list of them says
    let kinds = key("MimeType");
    let kinds: Vec<&str> = kinds.split(';').filter(|k| !k.is_empty()).collect();
    for kind in [
        "audio/flac",
        "audio/mpeg",
        "audio/ogg",
        "audio/x-wav",
        "audio/mp4",
        "video/mp4",
        "video/x-matroska",
        "video/webm",
        "video/quicktime",
        "video/x-msvideo",
        "application/x-cue",
    ] {
        assert!(kinds.contains(&kind), "{kind} is opened by Onda");
    }
    assert!(key("Categories").contains("AudioVideo"));
    // the name the bus uses for the entry is this file's name
    assert!(ENTRY.ends_with("org.koema.Onda.desktop"));
}

/// The bus says it opens the same kinds the desktop entry says: one list, written twice, kept equal.
#[test]
fn the_kinds_the_bus_names_are_the_kinds_of_the_desktop_entry() {
    let entry = key("MimeType");
    let entry: Vec<&str> = entry.split(';').filter(|k| !k.is_empty()).collect();
    let bus: Vec<&str> = koema_onda::mpris::SUPPORTED_MIME_TYPES.to_vec();
    assert_eq!(
        bus, entry,
        "SupportedMimeTypes and MimeType are the same list, in the same order"
    );
}

/// A file manager offers Onda for a list of songs by the kind the system gives it from its name: each name Onda reads as
/// a list has one of the entry's.
#[test]
fn the_lists_onda_reads_are_kinds_of_the_desktop_entry() {
    let entry = key("MimeType");
    for ending in koema_onda::scan::LIST {
        let (kind, _) = gio::content_type_guess(Some(format!("list.{ending}")), None::<&[u8]>);
        assert!(
            entry.split(';').any(|one| one == kind),
            "a .{ending} is {kind}, which the entry does not say"
        );
    }
}
