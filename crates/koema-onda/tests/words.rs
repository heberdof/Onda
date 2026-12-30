//! The words: every one in the code is in both catalogues, and the catalogues really translate.

mod common;

use std::path::{Path, PathBuf};

/// The string literal that starts at `text` (which begins with the opening quote), unescaped only
/// as far as the catalogue spells it, and what follows it.
fn literal(text: &str) -> Option<(String, &str)> {
    let rest = text.strip_prefix('"')?;
    let mut end = 0;
    let bytes = rest.as_bytes();
    while end < bytes.len() {
        match bytes[end] {
            b'\\' => end += 2,
            b'"' => return Some((rest[..end].to_owned(), &rest[end + 1..])),
            _ => end += 1,
        }
    }
    None
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// Each `gettext("..")` (one msgid) and `ngettext("..", "..", n)` (msgid and plural) of the code.
fn words_in_code() -> Vec<(String, Option<String>)> {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut words = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(file).unwrap();
        for (name, plural) in [("gettext(", false), ("ngettext(", true)] {
            for (at, _) in text.match_indices(name) {
                // not the end of a longer name (`ngettext` for `gettext`), not a declaration
                if text[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                    continue;
                }
                let Some((id, rest)) = literal(text[at + name.len()..].trim_start()) else {
                    continue;
                };
                let second = plural
                    .then(|| literal(rest.trim_start().strip_prefix(',')?.trim_start()).map(|(p, _)| p))
                    .flatten();
                words.push((id, second));
            }
        }
    }
    words
}

/// The entries of a catalogue: msgid, and the msgstr (the first, for a plural).
fn catalogue(path: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(
        !text.contains("#, fuzzy"),
        "{}: nothing is left fuzzy",
        path.display()
    );
    let mut entries = Vec::new();
    let (mut id, mut string): (Option<String>, Option<String>) = (None, None);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("msgid ") {
            if let (Some(i), Some(s)) = (id.take(), string.take()) {
                entries.push((i, s));
            }
            id = literal(rest).map(|l| l.0);
        } else if let Some(rest) = line
            .strip_prefix("msgstr ")
            .or_else(|| line.strip_prefix("msgstr[0] "))
        {
            string = literal(rest).map(|l| l.0);
        }
    }
    if let (Some(i), Some(s)) = (id, string) {
        entries.push((i, s));
    }
    entries.into_iter().filter(|(i, _)| !i.is_empty()).collect()
}

#[test]
fn every_word_of_the_code_is_in_english_and_spanish_and_they_translate() {
    common::setup();
    let words = words_in_code();
    assert!(words.len() > 25, "the words were found: {}", words.len());
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = tempfile::tempdir().unwrap();
    for lang in ["en", "es"] {
        let entries = catalogue(&po.join(format!("{lang}.po")));
        for (id, _) in &words {
            let entry = entries
                .iter()
                .find(|(i, _)| i == id)
                .unwrap_or_else(|| panic!("{lang}.po has no \"{id}\""));
            assert!(!entry.1.is_empty(), "{lang}.po: \"{id}\" is not translated");
        }
        for (id, _) in &entries {
            assert!(
                words.iter().any(|(w, _)| w == id),
                "{lang}.po keeps a word the code no longer has: \"{id}\""
            );
        }
        // compiled the way the package will: msgfmt checks the formats and the plurals
        let dir = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        let status = std::process::Command::new("msgfmt")
            .args(["--check", "-o"])
            .arg(dir.join("koema-onda.mo"))
            .arg(po.join(format!("{lang}.po")))
            .status()
            .expect("msgfmt is installed");
        assert!(status.success(), "{lang}.po compiles");
    }
    // the same number of `{}` in the word and in each translation, so a fill never loses a value
    for lang in ["en", "es"] {
        for (id, string) in catalogue(&po.join(format!("{lang}.po"))) {
            assert_eq!(
                id.matches("{}").count(),
                string.matches("{}").count(),
                "{lang}: {id}"
            );
        }
    }
    // at run time: the language of the session picks the catalogue
    // SAFETY: this is the only test of the binary and nothing else is running.
    unsafe { std::env::set_var("LC_ALL", "en_US.utf8") };
    koema_onda::i18n::init(locale.path());
    let ask = |lang: &str, word: &str| {
        // SAFETY: as above.
        unsafe { std::env::set_var("LANGUAGE", lang) };
        // binding the domain again makes gettext forget what it kept of the last language
        koema_onda::i18n::init(locale.path());
        koema_onda::i18n::gettext(word)
    };
    assert_eq!(ask("en", "Voltar"), "Back");
    assert_eq!(ask("es", "Voltar"), "Volver");
    assert_eq!(
        ask("pt_BR", "Voltar"),
        "Voltar",
        "Portuguese is the words themselves"
    );
    assert_eq!(ask("en", "Fila"), "Queue");
    let plural = |lang: &str, n: u32| {
        // SAFETY: as above.
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        koema_onda::i18n::ngettext("{} faixa", "{} faixas", n)
    };
    assert_eq!(plural("es", 1), "{} pista");
    assert_eq!(plural("es", 2), "{} pistas");
}

/// Every sentence the person can read in a language: each translation, whole, and the ones of the menu entry.
fn said_in(language: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let po = std::fs::read_to_string(root.join(format!("../../po/{language}.po"))).unwrap();
    let desktop = std::fs::read_to_string(root.join("data/org.koema.Onda.desktop")).unwrap();
    let mut said: Vec<String> = Vec::new();
    let mut translated = false;
    for line in po.lines() {
        let begins = line.starts_with("msgstr");
        translated = begins || (translated && line.starts_with('"'));
        if begins {
            said.push(String::new());
        }
        if let (true, Some((_, words))) = (translated, line.split_once('"')) {
            said.last_mut().unwrap().push_str(words.trim_end_matches('"'));
        }
    }
    said.extend(
        desktop
            .lines()
            .filter(|line| line.contains(&format!("[{language}]=")))
            .map(str::to_owned),
    );
    said
}

#[test]
fn the_spanish_writes_video_with_no_accent_and_equipo_for_the_computer() {
    let mut wrong = said_in("es");
    wrong.retain(|said| {
        let said = said.to_lowercase();
        ["vídeo", "ordenador", "computador"]
            .iter()
            .any(|word| said.contains(word))
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The Spanish speaks to the person as «tú»: no sentence has «usted», nor an order in its form.
#[test]
fn the_spanish_speaks_to_the_person_as_tu() {
    #[rustfmt::skip]
    const FORMAL: [&str; 62] = [
        "usted", "ustedes", "abra", "active", "actívelo", "añada", "arrastre", "borre", "busque",
        "cambie", "cierre", "compruebe", "conecte", "confirme", "continúe", "copie", "corrija",
        "desactive", "desconecte", "deje", "diga", "elija", "elimine", "escriba", "escuche", "espere",
        "guarde", "haga", "indique", "instale", "intente", "inténtelo", "introduzca", "lea", "marque",
        "mire", "mueva", "pause", "pida", "ponga", "pruebe", "puede", "pulse", "quiere", "quite",
        "reinicie", "reproduzca", "revise", "salga", "seleccione", "siga", "sabe", "suba", "suelte",
        "suéltelo", "suéltelos", "tenga", "toque", "use", "vacíe", "vaya", "vuelva",
    ];
    // who acts in these is not the person
    const OF_ANOTHER: [&str; 9] = [
        "este equipo no sabe reproducir",
        "Onda no sabe dónde guardar",
        "el sonido puede salir muy fuerte",
        "el volumen que tenga el propio dispositivo",
        "cuando se vuelva a activar",
        "Puede que otro programa",
        "Puede que el disco esté lleno",
        "Hasta que se corrija el archivo",
        "Puede estar en un disco desconectado",
    ];
    let said = said_in("es");
    for phrase in OF_ANOTHER {
        assert!(
            said.iter().any(|said| said.contains(phrase)),
            "no sentence says {phrase:?} any more"
        );
    }
    let mut wrong = said;
    wrong.retain(|said| {
        let rest = OF_ANOTHER
            .iter()
            .fold(said.clone(), |rest, phrase| rest.replace(phrase, ""))
            .to_lowercase();
        rest.split(|c: char| !c.is_alphabetic())
            .any(|word| FORMAL.contains(&word))
    });
    assert!(wrong.is_empty(), "{} sentences: {wrong:#?}", wrong.len());
}

/// The page of the Fila has one name in each language, and a capital letter wherever it is spoken of.
#[test]
fn the_page_of_the_queue_has_one_name_in_each_language() {
    for (language, wrong_names) in [
        ("en", ["Fila", "Filas", "fila", "filas", "queue", "queues"]),
        ("es", ["Fila", "Filas", "fila", "filas", "cola", "colas"]),
    ] {
        let mut wrong = said_in(language);
        wrong.retain(|said| {
            said.split(|c: char| !c.is_alphabetic())
                .any(|word| wrong_names.contains(&word))
        });
        assert!(wrong.is_empty(), "{language}: {wrong:#?}");
    }
}
