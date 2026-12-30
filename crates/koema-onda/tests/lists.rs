//! Opening a list of songs (`.m3u`, `.m3u8`): what it names goes to the Fila in its order, and what is left out
//! is told. No sound, no real device, no session bus, no screen (see `common`).

mod common;

use std::path::{Path, PathBuf};

use common::*;
use koema_onda::{
    m3u::{MAX_BYTES, MAX_LINES, MAX_NAMED},
    opener::{Opened, Opener},
    player::{Event, Player},
};

struct Rig {
    dir: tempfile::TempDir,
    player: Player,
    opener: Opener,
}

fn rig(body: impl FnOnce(&Rig)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let player = Player::new(sink().0).unwrap();
            let dir = temp();
            let opener = Opener::new(&player, &dir.path().join("cache"), |_| {});
            body(&Rig { dir, player, opener });
        })
        .unwrap();
}

impl Rig {
    fn song(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_wav(&path, 44100, &[300; 441]);
        path
    }

    fn list(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Opens `path` over an empty Fila: what was said, and the files in the Fila.
    fn open(&self, path: &Path) -> (Opened, Vec<PathBuf>) {
        self.open_all(&[path.to_owned()])
    }

    fn open_all(&self, paths: &[PathBuf]) -> (Opened, Vec<PathBuf>) {
        self.player.clear();
        let opened = open(&self.opener, paths);
        let files = self.player.tracks().into_iter().map(|track| track.path);
        (opened, files.collect())
    }
}

#[test]
fn a_list_puts_its_songs_in_the_fila_in_its_order_however_it_names_them() {
    rig(|r| {
        let (whole, beside) = (r.song("Z inteiro.wav"), r.song("a.wav"));
        let (inside, address) = (r.song("Disco 1/b.wav"), r.song("Água & sal.wav"));
        let uri = glib::filename_to_uri(&address, None).unwrap();
        assert!(uri.contains('%'));
        // by the name of this computer, unless it is one that an address cannot have
        let here = format!("file://{}", glib::host_name().to_uppercase());
        let here = match glib::filename_from_uri(&format!("{here}/a.wav")) {
            Ok(_) => here,
            Err(_) => "file://LOCALHOST".into(),
        };
        let text = format!(
            "#EXTM3U\r\n#EXTINF:123,Maria - Um\r\n{}\r\n\r\n# a comment\r\na.wav\r\nDisco 1/b.wav\r\n{uri}\r\n{}\r\n{}",
            whole.display(),
            uri.replacen("file://", "FILE://localhost", 1),
            uri.replacen("file://", &here, 1),
        );
        let songs = [whole, beside, inside, address.clone(), address.clone(), address];
        for (name, text) in [
            ("windows.m3u", text.clone()),
            ("unix.M3U8", text.replace("\r\n", "\n")),
        ] {
            let (opened, files) = r.open(&r.list(name, text));
            assert_eq!((opened.first, opened.said.as_str()), (Some(0), ""), "{name}");
            assert_eq!(files, songs, "{name}");
        }
    });
}

#[test]
fn a_list_is_read_in_utf_8_with_or_without_its_mark_and_in_latin_1() {
    rig(|r| {
        let song = r.song("Canção do pão.wav");
        let name = "Canção do pão.wav\n";
        let latin: Vec<u8> = name.chars().map(|c| u8::try_from(c).unwrap()).collect();
        for (list, text) in [
            ("plain.m3u8", name.as_bytes().to_vec()),
            ("marked.m3u8", format!("\u{feff}{name}").into_bytes()),
            ("latin.m3u", latin),
        ] {
            let (opened, files) = r.open(&r.list(list, text));
            assert_eq!(opened.said, "", "{list}");
            assert_eq!(files, std::slice::from_ref(&song), "{list}");
        }
    });
}

#[test]
fn what_is_no_text_or_names_no_song_puts_nothing_in_the_fila_and_is_told() {
    rig(|r| {
        let picture: Vec<u8> = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".repeat(50);
        for (name, text) in [
            ("figura.m3u", picture),
            ("vazia.m3u", Vec::new()),
            ("nada.m3u", b"#EXTM3U\n\n# a comment\n".to_vec()),
        ] {
            let (opened, files) = r.open(&r.list(name, text));
            assert!(opened.first.is_none() && files.is_empty(), "{name}");
            assert_eq!(
                opened.said,
                format!("1 arquivo ficou de fora:\n{name} (não tem nenhuma música)")
            );
        }
        // bytes that no name has, without a zero: nothing falls, and what is told stays short
        let noise: Vec<u8> = (0..60_000u32).map(|n| 0x80 | ((n * 37) >> 3) as u8).collect();
        let (opened, files) = r.open(&r.list("ruido.m3u", noise));
        assert!(files.is_empty() && opened.said.contains("1 arquivo ficou de fora"));
        assert!(opened.said.chars().count() < 500);
    });
}

#[test]
fn a_file_that_is_missing_and_an_address_elsewhere_are_left_out_and_counted() {
    rig(|r| {
        let song = r.song("a.wav");
        r.song("pasta/b.wav");
        let text = "sumiu.mp3\nhttp://radio.exemplo/ao-vivo\na.wav\nfile://outra-maquina/c.mp3\npasta\n";
        let (opened, files) = r.open(&r.list("lista.m3u", text));
        assert_eq!(files, [song], "nor is a folder that a list names opened");
        assert!(
            opened.said.starts_with("4 arquivos ficaram de fora:"),
            "{}",
            opened.said
        );
        for told in [
            "ao-vivo (não está neste computador)",
            "c.mp3 (não está neste computador)",
            "pasta (não é som)",
        ] {
            assert!(opened.said.contains(told), "{told}: {}", opened.said);
        }
        let (opened, _) = r.open(&r.list("curta.m3u", "sumiu.mp3\n"));
        assert_eq!(opened.said, "1 arquivo ficou de fora:\nsumiu.mp3 (não existe)");
    });
}

#[test]
fn a_list_that_names_another_or_itself_is_read_once() {
    rig(|r| {
        let (a, b, c) = (r.song("a.wav"), r.song("b.wav"), r.song("c.wav"));
        let first = r.list("um.m3u", "a.wav\num.m3u\ndois.m3u\nc.wav\n");
        r.list("dois.m3u", "um.m3u\nb.wav\n./dois.m3u\n");
        let (opened, files) = r.open(&first);
        assert_eq!(opened.said, "");
        assert_eq!(files, [a, b, c], "the other list in its place");
    });
}

#[test]
fn a_huge_list_stops_at_the_limit_and_says_so() {
    rig(|r| {
        r.song("a.wav");
        // too many lines
        let (opened, files) = r.open(&r.list("linhas.m3u", "a.wav\n".repeat(MAX_NAMED)));
        assert_eq!((opened.said.as_str(), files.len()), ("", MAX_NAMED));
        let (opened, files) = r.open(&r.list("linhas.m3u", "a.wav\n".repeat(MAX_NAMED + 1)));
        assert_eq!(files.len(), MAX_NAMED);
        assert!(opened.said == cut("linhas.m3u"), "{}", opened.said);
        // too many bytes: what comes before the limit goes in, and no line is cut
        let comment = format!("#{}\n", "x".repeat(MAX_BYTES - 24));
        let (opened, files) = r.open(&r.list("bytes.m3u", format!("a.wav\n{comment}a.wav\na.wav\na.wav\n")));
        assert_eq!(files.len(), 3);
        assert!(opened.said == stopped("bytes.m3u"), "{}", opened.said);
        // lists that name each other in a row count together
        for n in 0..MAX_NAMED / 100 {
            r.list(
                &format!("{n}.m3u"),
                format!("{}{}.m3u\n", "a.wav\n".repeat(200), n + 1),
            );
        }
        let (opened, files) = r.open(&r.dir.path().join("0.m3u"));
        assert_eq!((files.len(), opened.said), (MAX_NAMED, cut("0.m3u")));
    });
}

#[test]
fn a_list_inside_a_folder_that_is_opened_does_not_repeat_its_songs() {
    rig(|r| {
        let songs = [r.song("Disco/01.wav"), r.song("Disco/02.wav")];
        r.list("Disco/disco.m3u", "02.wav\n01.wav\n");
        r.list("Disco/disco.m3u8", "02.wav\n01.wav\n");
        let (_, files) = r.open(&r.dir.path().join("Disco"));
        assert_eq!(files, songs);
    });
}

#[test]
fn a_list_is_never_written() {
    rig(|r| {
        r.song("a.wav");
        let text = "\u{feff}a.wav\r\nsumiu.wav\r\nhttp://radio.exemplo/\r\nlista.m3u";
        let list = r.list("lista.m3u", text);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let file = std::fs::File::options().write(true).open(&list).unwrap();
        file.set_modified(old).unwrap();
        let entries = || {
            let mut names: Vec<_> = std::fs::read_dir(r.dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name != "cache")
                .collect();
            names.sort();
            names
        };
        let before = entries();
        let (_, files) = r.open(&list);
        assert_eq!(files, [r.dir.path().join("a.wav")]);
        assert_eq!(std::fs::read(&list).unwrap(), text.as_bytes());
        assert_eq!(std::fs::metadata(&list).unwrap().modified().unwrap(), old);
        assert_eq!(entries(), before);
    });
}

/// What is said of a list that was not read to its end, when it is not the songs that reached the limit.
fn stopped(name: &str) -> String {
    format!("A lista {name} não foi lida até o fim.")
}

/// What is said of a list that was not read to its end because of its songs.
fn cut(name: &str) -> String {
    format!("A lista {name} não foi lida até o fim: o Onda lê até {MAX_NAMED} músicas de listas por vez.")
}

#[test]
fn a_song_named_many_times_is_told_to_the_window_once_a_turn() {
    rig(|r| {
        r.song("a.wav");
        r.open(&r.list("lista.m3u", "a.wav\n".repeat(400)));
        let told = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = told.clone();
        r.player.connect(move |event| {
            if matches!(event, Event::Queue) {
                count.set(count.get() + 1);
            }
        });
        let (start, mut most) = (std::time::Instant::now(), 0);
        while !r.player.tracks().iter().all(|track| track.read) {
            assert!(start.elapsed().as_secs() < 60, "the files are read");
            told.set(0);
            glib::MainContext::ref_thread_default().iteration(true);
            most = most.max(told.get());
        }
        assert_eq!(most, 1, "in one pass of the main loop");
    });
}

#[test]
fn a_sheet_named_many_times_goes_in_once_and_each_of_its_songs_counts() {
    rig(|r| {
        r.song("a.wav");
        r.song("disco.wav");
        let sheet = |songs: usize| {
            let songs = (1..=songs).map(|n| format!("TRACK {n:02} AUDIO\nINDEX 01 00:00:{:02}\n", n - 1));
            format!("FILE \"disco.wav\" WAVE\n{}", songs.collect::<String>())
        };
        r.list("disco.cue", sheet(2));
        r.list("ruim.cue", "nada\n");
        std::os::unix::fs::symlink("disco.cue", r.dir.path().join("atalho.cue")).unwrap();
        let text = "disco.cue\natalho.cue\nruim.cue\na.wav\n".repeat(30);
        let (opened, files) = r.open(&r.list("lista.m3u", text));
        assert_eq!(files.len(), 2 + 30);
        assert!(
            opened.said.starts_with("1 arquivo ficou de fora:"),
            "{}",
            opened.said
        );

        r.list("cheio.cue", sheet(70));
        let songs = "a.wav\n".repeat(MAX_NAMED - 50);
        let (opened, files) = r.open(&r.list("lista.m3u", format!("{songs}cheio.cue\na.wav\n")));
        assert_eq!(
            (files.len(), opened.said),
            (MAX_NAMED, cut("lista.m3u")),
            "as many as fit"
        );
        assert_eq!(
            files[MAX_NAMED - 51..=MAX_NAMED - 50],
            [r.dir.path().join("a.wav"), r.dir.path().join("disco.wav")]
        );
        // the person asked for the whole sheet too, by itself or with its folder
        let list = r.dir.path().join("lista.m3u");
        let disc = r.dir.path().join("disco");
        std::fs::create_dir(&disc).unwrap();
        for name in ["cheio.cue", "disco.wav"] {
            std::fs::rename(r.dir.path().join(name), disc.join(name)).unwrap();
        }
        r.list("lista.m3u", format!("{songs}disco/cheio.cue\n"));
        for whole in [disc.join("cheio.cue"), disc] {
            let (_, files) = r.open_all(&[list.clone(), whole]);
            assert_eq!(
                files.iter().filter(|file| file.ends_with("disco.wav")).count(),
                2 * 70
            );
        }
    });
}

#[test]
fn what_is_read_of_the_sheets_of_a_list_counts_too() {
    rig(|r| {
        r.song("a.wav");
        // each is as big as a sheet may be, and is none
        for n in 0..9 {
            r.list(&format!("{n}.cue"), "x".repeat(1024 * 1024));
        }
        let sheets: String = (0..9).map(|n| format!("{n}.cue\n")).collect();
        let (opened, files) = r.open(&r.list("lista.m3u", format!("a.wav\n{sheets}a.wav\n")));
        assert_eq!(files.len(), 1);
        assert!(opened.said.starts_with(&stopped("lista.m3u")), "{}", opened.said);
    });
}

#[test]
fn a_list_named_by_another_has_only_the_room_the_other_left() {
    rig(|r| {
        let b = r.song("b.wav");
        let addresses = "http://radio.exemplo/ao-vivo\n".repeat(MAX_LINES - 3);
        let first = r.list("0.m3u", format!("1.m3u\n{addresses}"));
        r.list("1.m3u", "b.wav\n".repeat(5));
        let (opened, files) = r.open(&first);
        assert_eq!(files, [b.clone(), b]);
        assert!(opened.said.starts_with(&stopped("0.m3u")), "{}", opened.said);
    });
}

#[test]
fn a_list_that_was_cut_is_told_before_what_was_left_out() {
    rig(|r| {
        r.song("a.wav");
        let addresses = "http://radio.exemplo/ao-vivo\n".repeat(4);
        let list = r.list(
            "lista.m3u",
            format!("{addresses}{}", "a.wav\n".repeat(MAX_NAMED + 1)),
        );
        let (opened, _) = r.open(&list);
        let told = format!("{}\n4 arquivos ficaram de fora:\n", cut("lista.m3u"));
        assert!(opened.said.starts_with(&told), "{}", opened.said);
    });
}

/// What names no song does not take the place of one, and the reason is told as with a list of songs alone.
#[test]
fn a_long_list_with_a_few_lines_that_are_no_song_still_gives_all_the_songs_there_is_room_for() {
    rig(|r| {
        r.song("a.wav");
        r.list("outra.m3u", "a.wav\n");
        let songs = "a.wav\n".repeat(MAX_NAMED + 500);
        let text = format!("sumiu.wav\nhttp://radio.exemplo/ao-vivo\noutra.m3u\n{songs}");
        let (opened, files) = r.open(&r.list("lista.m3u", text));
        assert_eq!(files.len(), MAX_NAMED);
        let told = format!("{}\n2 arquivos ficaram de fora:\n", cut("lista.m3u"));
        assert!(opened.said.starts_with(&told), "{}", opened.said);
    });
}

#[test]
fn a_list_of_which_nothing_was_read_is_told_with_what_is_true() {
    rig(|r| {
        r.song("a.wav");
        let whole = r.list("inteira.m3u", "a.wav\n".repeat(MAX_NAMED));
        let (second, third) = (r.list("dois.m3u", "a.wav\n"), r.list("tres.m3u", "a.wav\n"));
        let (opened, files) = r.open_all(&[whole.clone(), second.clone()]);
        assert_eq!((files.len(), opened.said), (MAX_NAMED, cut("dois.m3u")));
        let (opened, _) = r.open_all(&[whole, second, third]);
        assert_eq!(
            opened.said,
            format!(
                "2 listas não foram lidas até o fim: o Onda lê até {MAX_NAMED} músicas de listas por vez."
            )
        );
        // one line longer than all that is read
        let (opened, files) = r.open(&r.list("linha.m3u", "x".repeat(MAX_BYTES + 1)));
        assert_eq!((files.len(), opened.said), (0, stopped("linha.m3u")));
    });
}

#[test]
fn a_list_of_addresses_past_the_limit_is_not_said_to_have_too_many_songs() {
    rig(|r| {
        for line in ["http://radio.exemplo/ao-vivo\n", "sumiu.wav\n"] {
            let (opened, files) = r.open(&r.list("lista.m3u", line.repeat(MAX_LINES + 1)));
            let told = format!("{}\n{MAX_LINES} arquivos ficaram de fora:", stopped("lista.m3u"));
            assert!(
                files.is_empty() && opened.said.starts_with(&told),
                "{}",
                opened.said
            );
        }
        let list = r.list("a.m3u", "http://radio.exemplo/ao-vivo\n".repeat(MAX_LINES + 1));
        let (opened, _) = r.open_all(&[list, r.list("b.m3u", "a.wav\n")]);
        assert!(
            opened.said.starts_with("2 listas não foram lidas até o fim.\n"),
            "{}",
            opened.said
        );
    });
}

#[test]
fn a_song_named_many_times_has_its_words_once_in_the_memory() {
    rig(|r| {
        for song in ["a", "b"] {
            r.song(&format!("{song}.wav"));
            r.list(&format!("{song}.lrc"), format!("[00:00.00]{song}"));
        }
        // the second is written in many ways
        let folder = r.dir.path().file_name().unwrap().to_str().unwrap().to_owned();
        let lines = (0..30).map(|n| format!("a.wav\n{}b.wav\n", format!("../{folder}/").repeat(n)));
        r.open(&r.list("lista.m3u", lines.collect::<String>()));
        let context = glib::MainContext::ref_thread_default();
        wait(&context, 60, "the files are read", || {
            r.player.tracks().iter().all(|track| track.read)
        });
        let tracks = r.player.tracks();
        for (at, track) in tracks.iter().enumerate() {
            let words = track.lyrics.as_ref().expect("the words beside the song");
            assert_eq!(&**words, ["[00:00.00]a", "[00:00.00]b"][at % 2]);
            assert!(std::sync::Arc::ptr_eq(
                words,
                tracks[at % 2].lyrics.as_ref().unwrap()
            ));
        }
    });
}

#[test]
fn a_list_in_utf_16_and_one_with_the_letters_of_windows_are_read() {
    rig(|r| {
        let (song, other) = (r.song("Don’t stop – Canção.wav"), r.song("Água.wav"));
        let name = "Don’t stop – Canção.wav\r\n";
        let units: Vec<u16> = format!("\u{feff}{name}").encode_utf16().collect();
        let windows = b"Don\x92t stop \x96 Can\xE7\xE3o.wav\r\n".to_vec();
        for (list, text) in [
            (
                "le.m3u",
                units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
            ),
            (
                "be.m3u",
                units.iter().flat_map(|unit| unit.to_be_bytes()).collect(),
            ),
            ("windows.m3u", windows.clone()),
        ] {
            let (opened, files) = r.open(&r.list(list, text));
            assert_eq!((opened.said.as_str(), files), ("", vec![song.clone()]), "{list}");
        }
        // a name in one way of writing does not spoil the one after it, in another
        let both = [&windows[..], "Água.wav\n".as_bytes()].concat();
        assert_eq!(r.open(&r.list("dois.m3u", both)).1, [song, other]);
    });
}

#[test]
fn a_list_made_on_windows_names_its_files_with_the_other_bar() {
    rig(|r| {
        let (b, c) = (r.song("Disco 1/b.wav"), r.song("Disco 2/c.wav"));
        let odd = r.song("Disco 1\\b.wav");
        r.list("Disco 2/dois.m3u", "c.wav\r\n");
        let text = "Disco 1\\b.wav\r\n.\\Disco 2\\dois.m3u\r\nC:\\Músicas\\01.mp3\r\n";
        let list = r.list("lista.m3u", text);
        let (opened, files) = r.open(&list);
        assert_eq!(
            files,
            [odd.clone(), c.clone()],
            "a file with that very name comes first"
        );
        assert_eq!(
            opened.said,
            "1 arquivo ficou de fora:\nC:\\Músicas\\01.mp3 (não existe)"
        );
        std::fs::remove_file(odd).unwrap();
        assert_eq!(r.open(&list).1, [b, c]);
    });
}

#[test]
fn a_list_that_names_a_pipe_does_not_wait_for_it() {
    rig(|r| {
        let song = r.song("a.wav");
        let pipe = r.dir.path().join("cano.wav");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        std::os::unix::fs::symlink(&pipe, r.dir.path().join("atalho.m3u")).unwrap();
        let (opened, files) = r.open(&r.list("lista.m3u", "cano.wav\natalho.m3u\na.wav\n"));
        assert_eq!(files, [song]);
        assert_eq!(
            opened.said,
            "2 arquivos ficaram de fora:\ncano.wav (não é som)\natalho.m3u (não é som)"
        );
    });
}

#[test]
fn what_is_read_of_a_list_and_is_no_line_counts_too() {
    rig(|r| {
        r.song("a.wav");
        // longer than all that is read, and with no end of line: nothing of it stays
        r.list("linha.m3u", "x".repeat(MAX_BYTES + 1));
        r.list("depois.m3u", "a.wav\n");
        let (opened, files) = r.open(&r.list("lista.m3u", "linha.m3u\ndepois.m3u\n"));
        assert_eq!((files.len(), opened.said), (0, stopped("lista.m3u")));
    });
}
