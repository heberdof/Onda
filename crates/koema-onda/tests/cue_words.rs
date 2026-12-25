//! What is wrong with a cue sheet is said in one sentence, in the three languages.

mod common;

use std::path::Path;

use koema_onda::cue::Problem;

#[test]
fn each_problem_of_a_sheet_is_a_sentence_in_portuguese_english_and_spanish() {
    common::setup();
    let po = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../po");
    let locale = tempfile::tempdir().unwrap();
    for lang in ["en", "es"] {
        let dir = locale.path().join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            std::process::Command::new("msgfmt")
                .args(["--check", "-o"])
                .arg(dir.join("koema-onda.mo"))
                .arg(po.join(format!("{lang}.po")))
                .status()
                .unwrap()
                .success()
        );
    }
    let problems = [
        Problem::MissingFile("disco.flac".into()),
        Problem::Line(7),
        Problem::NoSong,
        Problem::NoStart(3),
        Problem::OutOfOrder(4),
        Problem::NotSound("notas.txt".into()),
        Problem::Dsd("disco.dsf".into()),
        Problem::Unreadable("sem permissão".into()),
    ];
    // SAFETY: this is the only test of the binary.
    unsafe { std::env::set_var("LC_ALL", "en_US.utf8") };
    let say = |lang: &str| -> Vec<String> {
        // SAFETY: as above.
        unsafe { std::env::set_var("LANGUAGE", lang) };
        koema_onda::i18n::init(locale.path());
        problems.iter().map(Problem::sentence).collect()
    };
    let pt = say("pt_BR");
    assert_eq!(pt[0], "o arquivo de som disco.flac não está na pasta da folha");
    assert_eq!(pt[1], "a linha 7 não se entende");
    assert_eq!(pt[2], "a folha não tem nenhuma faixa");
    let en = say("en");
    assert_eq!(en[0], "the sound file disco.flac is not in the sheet's folder");
    assert_eq!(en[1], "line 7 cannot be understood");
    assert_eq!(en[2], "the sheet has no song");
    let es = say("es");
    assert_eq!(
        es[0],
        "el archivo de sonido disco.flac no está en la carpeta de la hoja"
    );
    assert_eq!(es[1], "la línea 7 no se entiende");
    assert_eq!(es[2], "la hoja no tiene ninguna pista");
    for (at, problem) in problems.iter().enumerate() {
        for words in [&pt, &en, &es] {
            assert!(!words[at].contains("{}"), "{problem:?}: {}", words[at]);
        }
        assert!(pt[at] != en[at] && en[at] != es[at], "{problem:?} is translated");
    }
}
