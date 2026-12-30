//! A cue sheet opened: every song of it is a track of the Fila that plays its own stretch of the big
//! file, in the shared mode and in the exclusive one. Files and sheets are made by the tests; no
//! sound, no real device, no session bus and no screen is reached (see `common`).

mod common;

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use common::*;
use koema_onda::{
    config::Settings,
    cue,
    opener::Opener,
    player::{Event, Player, Repeat, State},
    probe,
    signal::Signal,
    track::{Track, nanos_of},
};
use onda_exclusivo::{Capabilities, DeviceError, DeviceFormat, Guarantee, Output, Sink, Written};

/// `mm:ss:ff` of a time in 75ths of a second.
fn time(units: u64) -> String {
    format!("{:02}:{:02}:{:02}", units / 75 / 60, units / 75 % 60, units % 75)
}

/// The text of a sheet for one file: a song for each start (in 75ths of a second).
fn sheet(file: &str, starts: &[u64]) -> String {
    let mut text = format!(
        "REM made by a test\r\nPERFORMER \"Maria\"\r\nTITLE \"Disco de Teste\"\r\nFILE \"{file}\" WAVE\r\n"
    );
    for (at, start) in starts.iter().enumerate() {
        text += &format!(
            "  TRACK {:02} AUDIO\r\n    TITLE \"Canção {}\"\r\n    PERFORMER \"Artista {}\"\r\n    INDEX 01 {}\r\n",
            at + 1,
            at + 1,
            at + 1,
            time(*start)
        );
    }
    text
}

/// Pseudo-random 16-bit samples: every position has a value of its own.
fn noise(frames: usize, seed: u64) -> Vec<i16> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as i16
        })
        .collect()
}

/// What a device receives for stereo samples that are equal in both channels.
fn bytes_of(samples: &[i16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| {
            let b = s.to_le_bytes();
            [b[0], b[1], b[0], b[1]]
        })
        .collect()
}

/// The frame of the file a time of the sheet falls on.
fn frame(units: u64, rate: u32) -> usize {
    onda_exclusivo::Span::frame_of(units, rate) as usize
}

/// The file devices have no clock: they take a song of seconds in a few milliseconds, and a place
/// that is looked for in it has long gone by when the test is late to look. This one takes
/// `HELD_FRAMES` (a quarter of a second) from where it was opened or moved to, and then no more: the
/// position stays there until the test asks for something else.
struct Held<T>(T, usize);

// more than the 0.2 s a test waits for, less than the 0.3 s one allows after a seek
const HELD_FRAMES: usize = 11025;

impl Output for Held<onda_exclusivo::AlsaOutput> {
    fn capabilities(&mut self, file_rate: u32) -> Result<Capabilities, DeviceError> {
        self.0.capabilities(file_rate)
    }

    fn open(&mut self, format: DeviceFormat) -> Result<Box<dyn Sink>, DeviceError> {
        Ok(Box::new(Held(self.0.open(format)?, HELD_FRAMES)))
    }
}

impl Sink for Held<Box<dyn Sink>> {
    fn write(&mut self, frames: &[u8]) -> Result<Written, DeviceError> {
        // 16 bits in two channels: four bytes to a frame
        let taken = frames.len().min(self.1 * 4);
        if taken == 0 {
            return Ok(Written {
                frames: 0,
                underrun: false,
            });
        }
        let written = self.0.write(&frames[..taken])?;
        self.1 -= written.frames;
        Ok(written)
    }

    fn delay(&mut self) -> Result<Option<u64>, DeviceError> {
        self.0.delay()
    }

    fn pause(&mut self, on: bool) -> Result<(), DeviceError> {
        self.0.pause(on)
    }

    fn drain(&mut self) -> Result<(), DeviceError> {
        self.0.drain()
    }

    fn discard(&mut self) {
        self.0.discard();
        self.1 = HELD_FRAMES;
    }
}

type Events = Rc<RefCell<Vec<Event>>>;

struct Rig {
    context: glib::MainContext,
    player: Player,
    shared: Capture,
    events: Events,
    dir: tempfile::TempDir,
}

fn rig(body: impl FnOnce(&Rig)) {
    setup();
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let (sink, shared) = sink();
            let player = Player::new(sink).unwrap();
            let events: Events = Rc::default();
            let kept = events.clone();
            player.connect(move |event| kept.borrow_mut().push(event.clone()));
            body(&Rig {
                context: context.clone(),
                player,
                shared,
                events,
                dir: temp(),
            });
        })
        .unwrap();
}

impl Rig {
    fn wait(&self, what: &str, done: impl FnMut() -> bool) {
        wait(&self.context, 30, what, done);
    }

    fn saw(&self, check: impl Fn(&Event) -> bool) -> bool {
        self.events.borrow().iter().any(check)
    }

    fn cache(&self) -> PathBuf {
        self.dir.path().join("cache")
    }

    /// A disc: one WAV of `songs` lengths (75ths of a second, one after the other) filled with `samples`
    /// (made when none is given), and its sheet. Answers the sheet, the file and the samples.
    fn disc(&self, rate: u32, songs: &[u64], samples: Option<Vec<i16>>) -> (PathBuf, PathBuf, Vec<i16>) {
        let total: u64 = songs.iter().sum();
        let samples = samples.unwrap_or_else(|| noise(frame(total, rate), u64::from(rate)));
        let wav = path_in(&self.dir, "disco.wav");
        write_wav(&wav, rate, &samples);
        let mut starts = vec![0];
        for song in &songs[..songs.len() - 1] {
            starts.push(starts.last().unwrap() + song);
        }
        let cue = path_in(&self.dir, "disco.cue");
        std::fs::write(&cue, sheet("disco.wav", &starts)).unwrap();
        (cue, wav, samples)
    }

    /// The songs of the sheet in the Fila, read (as the program has them once its reader has answered).
    fn open_sheet(&self, cue: &PathBuf) {
        let opened = cue::open(cue).unwrap();
        let tracks = opened
            .tracks
            .into_iter()
            .map(|mut track| {
                probe::fill(&mut track, &self.cache());
                track
            })
            .collect();
        self.player.append(tracks);
    }

    /// The tracks that became the current one, in order, each once in a row.
    fn currents(&self) -> Vec<usize> {
        let mut order: Vec<usize> = Vec::new();
        for event in self.events.borrow().iter() {
            if let Event::Current(Some(at)) = event {
                if order.last() != Some(at) {
                    order.push(*at);
                }
            }
        }
        order
    }

    /// Asks for `place` (nanoseconds in the song, which starts at the frame `from` of `source`) and waits
    /// until the sound of that place is heard: the position alone would answer with the place asked for.
    fn seek_and_hear(&self, source: &[i16], from: usize, place: u64) {
        self.shared.clear();
        self.player.seek(place);
        let at = from + (place * 441 / 10_000_000) as usize;
        // a whole number of frames is not asked for: the sound starts within a frame of the place
        let wanted = &source[at + 2..at + 2 + 256];
        self.wait("the sound of the place asked for", || {
            self.shared.left().windows(256).any(|heard| heard == wanted)
        });
        // the sound went there at once: playing on would have passed what comes just before
        let before = &source[at - 4096..at - 4096 + 256];
        assert!(!self.shared.left().windows(256).any(|heard| heard == before));
    }

    /// Has the player open the file devices of the private ALSA configuration, one for each opening.
    fn alsa_files(&self, count: usize) -> Vec<PathBuf> {
        self.alsa_files_held(count, 0)
    }

    /// The same, with the first `held` openings on a device that stops a quarter of a second after each place it is
    /// asked for (see `Held`): for a test that looks at the position while the music plays.
    fn alsa_files_held(&self, count: usize, held: usize) -> Vec<PathBuf> {
        let devices: Vec<(String, PathBuf)> = (0..count).map(|_| file_device()).collect();
        let names: Vec<String> = devices.iter().map(|(name, _)| name.clone()).collect();
        let opened = Rc::new(std::cell::Cell::new(0));
        self.player.set_output_factory(move |_| {
            let n = opened.get();
            opened.set(n + 1);
            let file = onda_exclusivo::AlsaOutput::new(names[n].clone());
            if n < held {
                Box::new(Held(file, HELD_FRAMES))
            } else {
                Box::new(file)
            }
        });
        self.player.configure_exclusive(
            Settings {
                device: Some("test_file".into()),
                dop: false,
            },
            None,
        );
        devices.into_iter().map(|(_, file)| file).collect()
    }
}

// ---- the tracks of the Fila ----

#[test]
fn a_sheet_is_a_track_for_each_song_with_its_own_title_artist_and_length() {
    rig(|r| {
        let (cue, wav, _) = r.disc(44100, &[150, 300, 225], None);
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        let opened = open(&opener, &[cue]);
        assert_eq!(opened.said, "");
        assert_eq!(opened.first, Some(0));
        r.wait("every song is read", || r.player.tracks().iter().all(|t| t.read));
        let tracks = r.player.tracks();
        assert_eq!(tracks.len(), 3);
        assert_eq!(
            tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["Canção 1", "Canção 2", "Canção 3"]
        );
        assert_eq!(tracks[1].artist, "Artista 2");
        assert_eq!(tracks[1].album, "Disco de Teste");
        assert!(tracks.iter().all(|t| t.path == wav && t.problem.is_none()));
        // the length of each is its own, not the disc's (the last ends with the file)
        assert_eq!(tracks[0].duration, Some(nanos_of(150)));
        assert_eq!(tracks[1].duration, Some(nanos_of(300)));
        assert_eq!(tracks[2].duration, Some(nanos_of(225)));
        assert_eq!(nanos_of(150), 2_000_000_000);
    });
}

#[test]
fn opening_the_folder_the_sheet_takes_the_place_of_the_big_file_and_the_big_file_alone_plays_whole() {
    rig(|r| {
        let (cue, wav, _) = r.disc(44100, &[75, 150], None);
        let other = path_in(&r.dir, "outro.wav");
        write_wav(&other, 44100, &noise(4410, 5));
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        // the folder
        let opened = open(&opener, &[r.dir.path().to_owned()]);
        assert_eq!(
            opened.said, "",
            "the sheet is not left out, nor is the disc counted twice"
        );
        r.wait("read", || r.player.tracks().iter().all(|t| t.read));
        let names: Vec<String> = r.player.tracks().iter().map(|t| t.title.clone()).collect();
        assert_eq!(
            names,
            ["Canção 1", "Canção 2", "outro"],
            "the disc once, as its songs"
        );
        assert!(r.player.tracks()[..2].iter().all(|t| t.cue.is_some()));
        assert!(r.player.tracks()[2].cue.is_none());
        // the big file alone
        r.player.clear();
        open(&opener, &[wav.clone()]);
        r.wait("read", || r.player.tracks().iter().all(|t| t.read));
        let tracks = r.player.tracks();
        assert_eq!(tracks.len(), 1, "the whole file is one track");
        assert!(tracks[0].cue.is_none());
        assert_eq!(tracks[0].path, wav);
        assert_eq!(tracks[0].duration, Some(nanos_of(225)));
        // the sheet alone
        r.player.clear();
        open(&opener, &[cue]);
        r.wait("read", || r.player.tracks().iter().all(|t| t.read));
        assert_eq!(r.player.tracks().len(), 2);
    });
}

#[test]
fn a_broken_sheet_is_told_in_a_sentence_and_puts_nothing_in_the_fila() {
    rig(|r| {
        let dir = r.dir.path();
        std::fs::write(dir.join("sem-som.cue"), sheet("nao-existe.flac", &[0, 75])).unwrap();
        std::fs::write(
            dir.join("ilegivel.cue"),
            "FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 aa:bb:cc\n",
        )
        .unwrap();
        std::fs::write(dir.join("vazia.cue"), "REM nothing here\n").unwrap();
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        for (name, said) in [
            (
                "sem-som.cue",
                "o arquivo de som nao-existe.flac não está na pasta da folha",
            ),
            ("ilegivel.cue", "a linha 3 não se entende"),
            ("vazia.cue", "a folha não tem nenhuma faixa"),
        ] {
            let opened = open(&opener, &[dir.join(name)]);
            assert_eq!(opened.first, None, "{name}: nothing goes to the Fila");
            assert!(
                opened.said.contains(&format!("{name} ({said})")),
                "{name}: {}",
                opened.said
            );
        }
        assert!(r.player.tracks().is_empty());
    });
}

#[test]
fn the_sheet_only_reaches_files_of_its_own_folder() {
    rig(|r| {
        let outside = r.dir.path().join("fora");
        let inside = r.dir.path().join("dentro");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&inside).unwrap();
        // two files of the same name: only the one beside the sheet may be played
        write_wav(&outside.join("disco.wav"), 44100, &noise(4410, 1));
        write_wav(&inside.join("disco.wav"), 44100, &noise(4410, 2));
        write_wav(&outside.join("so-fora.wav"), 44100, &noise(4410, 3));
        let sheet_in = |name: &str, file: &str| {
            let path = inside.join(name);
            std::fs::write(&path, sheet(file, &[0, 30])).unwrap();
            path
        };
        for file in [
            "../fora/disco.wav".to_owned(),
            outside.join("disco.wav").to_string_lossy().into_owned(),
            "C:\\Música\\Disco\\disco.wav".to_owned(),
            "..\\fora\\disco.wav".to_owned(),
            "/etc/../tmp/disco.wav".to_owned(),
            "DISCO.WAV".to_owned(),
        ] {
            let path = sheet_in("folha.cue", &file);
            let opened = cue::open(&path).unwrap_or_else(|why| panic!("{file}: {}", why.sentence()));
            assert_eq!(opened.files, [inside.join("disco.wav")], "{file}");
            assert!(
                opened.tracks.iter().all(|t| t.path == inside.join("disco.wav")),
                "{file}"
            );
        }
        // a file that exists only outside the folder is no file of the sheet
        for file in ["../fora/so-fora.wav", "so-fora.wav", "..", "../", ""] {
            let path = sheet_in("folha.cue", file);
            assert!(
                matches!(
                    cue::open(&path),
                    Err(cue::Problem::MissingFile(_) | cue::Problem::Line(_))
                ),
                "{file:?} reached something"
            );
        }
    });
}

#[test]
fn a_sheet_in_utf8_or_in_latin_1_is_read_and_what_cannot_be_read_shows_as_the_replacement_character() {
    rig(|r| {
        write_wav(&path_in(&r.dir, "disco.wav"), 44100, &noise(44100, 9));
        let text = "FILE \"disco.wav\" WAVE\nTRACK 01 AUDIO\nTITLE \"Canção do Mar\"\nPERFORMER \"José\"\nINDEX 01 00:00:00\n";
        let sheet = path_in(&r.dir, "disco.cue");
        // UTF-8, with and without a byte-order mark
        for bytes in [
            text.as_bytes().to_vec(),
            [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        ] {
            std::fs::write(&sheet, bytes).unwrap();
            let track = &cue::open(&sheet).unwrap().tracks[0];
            assert_eq!(
                (track.title.as_str(), track.artist.as_str()),
                ("Canção do Mar", "José")
            );
        }
        // the old encoding: one byte for each letter
        let latin_1: Vec<u8> = text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect();
        assert!(std::str::from_utf8(&latin_1).is_err());
        std::fs::write(&sheet, &latin_1).unwrap();
        let track = &cue::open(&sheet).unwrap().tracks[0];
        assert_eq!(
            (track.title.as_str(), track.artist.as_str()),
            ("Canção do Mar", "José")
        );
        // a byte that is no letter in either: the replacement character, and nothing falls over
        let mut broken = latin_1.clone();
        let at = broken.windows(3).position(|w| w == b"Mar").unwrap();
        broken[at] = 0x81;
        std::fs::write(&sheet, &broken).unwrap();
        let track = &cue::open(&sheet).unwrap().tracks[0];
        assert_eq!(track.title, "Canção do \u{fffd}ar");
        // the sheet is only read: the same bytes are still there
        assert_eq!(std::fs::read(&sheet).unwrap(), broken);
    });
}

#[test]
fn a_sheet_bigger_than_a_mebibyte_is_not_read_and_says_so() {
    rig(|r| {
        let path = path_in(&r.dir, "enorme.cue");
        // a sheet is a few kilobytes: this is garbage with the name of one
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(300 * 1024 * 1024).unwrap();
        drop(file);
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        let opened = open(&opener, &[path]);
        assert_eq!(opened.first, None);
        assert!(
            opened
                .said
                .contains("enorme.cue (a folha não pôde ser lida (é grande demais para ser uma folha))"),
            "{}",
            opened.said
        );
        // the limit is a mebibyte: one that size still opens
        let ok = path_in(&r.dir, "justa.cue");
        let mut text = sheet("disco.wav", &[0, 75]);
        text.push_str(&format!("REM {}\n", "x".repeat(1024 * 1024 - text.len() - 8)));
        assert!(text.len() < 1024 * 1024);
        write_wav(&path_in(&r.dir, "disco.wav"), 44100, &noise(44100 * 3, 3));
        std::fs::write(&ok, text).unwrap();
        assert_eq!(cue::open(&ok).unwrap().tracks.len(), 2);
    });
}

#[test]
fn onda_never_writes_to_the_sheet_nor_to_the_sound_file_nor_to_their_folder() {
    use std::os::unix::fs::PermissionsExt;
    rig(|r| {
        let (cue, wav, _) = r.disc(44100, &[75, 75], None);
        let names = |dir: &std::path::Path| {
            let mut found: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name())
                .collect();
            found.sort();
            found
        };
        let folder = cue.parent().unwrap().to_owned();
        let before = (
            names(&folder),
            std::fs::read(&cue).unwrap(),
            std::fs::read(&wav).unwrap(),
        );
        let stamps = |path: &PathBuf| std::fs::metadata(path).unwrap().modified().unwrap();
        let times = (stamps(&cue), stamps(&wav));
        // read only, the folder too: any attempt to write would fail the open or show in the listing
        for path in [&cue, &wav] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        let opened = open(&opener, &[folder.clone()]);
        r.wait("read", || r.player.tracks().iter().all(|t| t.read));
        r.player.play();
        r.wait("it plays", || r.shared.frames() > 2000);
        r.player.stop();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(opened.said, "");
        assert_eq!(
            (
                names(&folder),
                std::fs::read(&cue).unwrap(),
                std::fs::read(&wav).unwrap()
            ),
            before
        );
        assert_eq!((stamps(&cue), stamps(&wav)), times);
    });
}

// ---- the shared mode ----

/// Three songs of 0.6 s at constant levels, so that a gap, a loss or an overlap at a change shows.
fn levels(r: &Rig, seconds: &[(u64, i16)]) -> (PathBuf, Vec<i16>) {
    let mut samples = Vec::new();
    let mut songs = Vec::new();
    for &(units, level) in seconds {
        songs.push(units);
        samples.extend(std::iter::repeat_n(level, frame(units, 44100)));
    }
    let (cue, _, _) = r.disc(44100, &songs, Some(samples.clone()));
    (cue, samples)
}

#[test]
fn the_songs_follow_each_other_with_no_gap_and_each_has_its_own_position_and_length() {
    rig(|r| {
        let (cue, samples) = levels(r, &[(45, 1000), (45, -1000), (45, 2000)]);
        r.open_sheet(&cue);
        // what the position and the length are when each song becomes the current one
        let seen: Rc<RefCell<Vec<(usize, Option<u64>, Option<u64>)>>> = Rc::default();
        let (keep, player) = (seen.clone(), r.player.clone());
        r.player.connect(move |event| {
            if let Event::Current(Some(at)) = event {
                keep.borrow_mut()
                    .push((*at, player.position(), player.duration()));
            }
        });
        r.player.play();
        r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
        let heard = r.shared.left();
        assert_eq!(heard.len(), samples.len(), "not one sample lost or added");
        assert!(
            heard[..frame(45, 44100)].iter().all(|&s| s == 1000),
            "the first song"
        );
        assert!(
            heard[frame(45, 44100)..frame(90, 44100)]
                .iter()
                .all(|&s| s == -1000),
            "the second, at once"
        );
        assert!(heard[frame(90, 44100)..].iter().all(|&s| s == 2000), "the third");
        let chunks = r.shared.chunks();
        for pair in chunks.windows(2) {
            let end = pair[0].pts.unwrap() + pair[0].duration.unwrap();
            assert!(
                pair[1].pts.unwrap().abs_diff(end) < 100_000,
                "a jump in the stream"
            );
        }
        assert_eq!(r.currents()[..3], [0, 1, 2], "{:?}", r.currents());
        assert!(
            seen.borrow().iter().filter(|(at, _, _)| *at > 0).count() >= 2,
            "{:?}",
            seen.borrow()
        );
        for (at, position, duration) in seen.borrow().iter().filter(|(at, _, _)| *at > 0) {
            assert_eq!(
                *duration,
                Some(600_000_000),
                "song {at} is 0.6 s long, not the disc's"
            );
            assert!(
                position.is_some_and(|p| p < 400_000_000),
                "song {at} counts from its own start: {position:?}"
            );
        }
    });
}

#[test]
fn a_seek_stays_inside_the_song_and_skipping_never_leaves_it() {
    rig(|r| {
        let (cue, _, source) = r.disc(44100, &[150, 300, 150], None);
        let second = frame(150, 44100);
        r.open_sheet(&cue);
        r.player.play_index(1);
        r.wait("the second song plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        assert_eq!(
            r.player.duration(),
            Some(4_000_000_000),
            "the song's length, not the disc's"
        );
        assert!(
            r.player.position().unwrap() < 1_000_000_000,
            "counted from the start of the song"
        );
        r.seek_and_hear(&source, second, 2_000_000_000);
        r.wait("the seek lands", || {
            r.player.position().is_some_and(|p| p >= 1_900_000_000)
        });
        let at = r.player.position().unwrap();
        assert!(at < 2_700_000_000, "{at}");
        assert_eq!(r.player.current(), Some(1));
        // back before its start: still the song's start, not the song before it
        r.shared.clear();
        r.player.skip(-10);
        r.wait("the first sound of the song is heard", || {
            r.shared
                .left()
                .windows(256)
                .any(|heard| *heard == source[second..second + 256])
        });
        r.wait("it is back at the start", || {
            r.player.position().is_some_and(|p| p < 600_000_000)
        });
        assert_eq!(r.player.current(), Some(1));
        // far past its end: the end of this song at most
        r.player.seek(100_000_000_000);
        let seeked: Vec<u64> = r
            .events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                Event::Seeked(ns) => Some(*ns),
                _ => None,
            })
            .collect();
        assert!(seeked.iter().all(|&ns| ns <= 4_000_000_000), "{seeked:?}");
        // and that is where the sound goes: the next song, from its first frame
        r.wait("the next song", || r.player.current() == Some(2));
        r.wait("its first sound", || {
            let third = frame(450, 44100);
            r.shared
                .left()
                .windows(256)
                .any(|heard| *heard == source[third..third + 256])
        });
        r.player.stop();
    });
}

#[test]
fn next_and_previous_move_by_song_and_each_starts_where_the_sheet_says() {
    rig(|r| {
        let (cue, _, source) = r.disc(44100, &[150, 300, 150], None);
        r.open_sheet(&cue);
        let starts = [0u64, 150, 450];
        // after a stop nothing of before is in the sink: the song is heard from its first frame, sample
        // by sample (the buffer the pipeline holds before the seek is not sound: the search skips it)
        let heard_from_its_start = |song: usize| {
            r.wait("the song plays", || r.shared.frames() > 14000);
            let want = &source[frame(starts[song], 44100)..][..5000];
            let heard = r.shared.left();
            let at = heard.windows(64).position(|w| w == &want[..64]);
            let at = at.unwrap_or_else(|| panic!("song {song}: its first frame is never heard"));
            assert_eq!(
                &heard[at..at + 5000],
                want,
                "song {song} from its first frame, sample by sample"
            );
        };
        for song in [0, 1, 2] {
            r.player.stop();
            r.shared.clear();
            r.player.play_index(song);
            heard_from_its_start(song);
        }
        r.player.stop();
        r.shared.clear();
        r.player.play_index(0);
        r.wait("the first song plays", || r.shared.frames() > 4000);
        r.player.next();
        assert_eq!(r.player.current(), Some(1), "next is the next song");
        r.wait("the second song plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        assert!(r.player.position().unwrap() < 1_000_000_000);
        // past three seconds of the song, previous starts it again; before that, it goes to the song before
        r.seek_and_hear(&source, frame(150, 44100), 3_500_000_000);
        r.shared.clear();
        r.player.previous();
        assert_eq!(r.player.current(), Some(1), "started again");
        heard_from_its_start(1);
        r.player.previous();
        assert_eq!(r.player.current(), Some(0), "the song before");
        assert_eq!(r.player.state(), State::Playing);
        r.player.stop();
    });
}

// ---- where a song ends, in WAV and in a real FLAC ----

/// A real FLAC made from a WAV (`wavparse ! audioconvert ! flacenc`), the way a ripped disc is.
fn to_flac(wav: &std::path::Path, flac: &std::path::Path) {
    use gstreamer as gst;
    use gstreamer::prelude::*;
    let pipeline = gst::parse::launch(&format!(
        "filesrc location=\"{}\" ! wavparse ! audioconvert ! flacenc ! filesink location=\"{}\"",
        wav.display(),
        flac.display()
    ))
    .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    loop {
        let message = bus
            .timed_pop(gst::ClockTime::from_seconds(30))
            .expect("the encoder ends");
        match message.view() {
            gst::MessageView::Eos(_) => break,
            gst::MessageView::Error(e) => panic!("{:?}", e.error()),
            _ => {}
        }
    }
    pipeline.set_state(gst::State::Null).unwrap();
    assert_eq!(&std::fs::read(flac).unwrap()[..4], b"fLaC", "a real FLAC");
}

/// The formats the shared mode is run on: the big file as a WAV, and as a real FLAC (the sheet still
/// names `disco.wav`, so that the file of the same name with another sound extension is the one played).
const FORMATS: [bool; 2] = [false, true];

impl Rig {
    /// The disc's big file turned into a real FLAC, in place of the WAV.
    fn as_flac(&self) {
        let wav = self.dir.path().join("disco.wav");
        to_flac(&wav, &self.dir.path().join("disco.flac"));
        std::fs::remove_file(&wav).unwrap();
    }

    /// The first `count` songs of the sheet in the Fila, read.
    fn open_songs(&self, cue: &PathBuf, count: usize) {
        let tracks = cue::open(cue)
            .unwrap()
            .tracks
            .into_iter()
            .take(count)
            .map(|mut track| {
                probe::fill(&mut track, &self.cache());
                track
            })
            .collect();
        self.player.append(tracks);
    }

    /// Waits until `before` milliseconds before the end of the first song, two seconds long.
    fn wait_close(&self, before: u64) {
        let at = (2000 - before) * 1_000_000;
        self.wait("close to the end of the song", || {
            self.player.position().is_some_and(|p| p >= at)
        });
        assert_eq!(self.player.current(), Some(0));
    }

    /// The disc of `songs` (75ths of a second, each at its own constant level), as WAV or FLAC.
    fn levels_in(&self, flac: bool, songs: &[(u64, i16)]) -> (PathBuf, Vec<i16>) {
        let made = levels(self, songs);
        if flac {
            self.as_flac();
        }
        made
    }
}

/// What the sink got after the end of the song `source[..end]` that is not what comes next on purpose
/// (`rest`), in frames: the song comes sample by sample, then these frames of the stretch after it
/// (which are the source's own), then `rest` to the end.
fn leaked(heard: &[i16], source: &[i16], end: usize, rest: &[i16]) -> usize {
    assert!(
        heard.len() >= end + rest.len(),
        "the song or what follows it is short: {}",
        heard.len()
    );
    assert!(heard[..end] == source[..end], "the song, sample by sample");
    let extra = heard.len() - end - rest.len();
    assert!(heard[end + extra..] == *rest, "what follows, sample by sample");
    extra
}

#[test]
fn songs_that_follow_each_other_in_a_file_are_its_samples_one_for_one_and_the_fila_moves_with_the_sound() {
    for flac in FORMATS {
        rig(|r| {
            let songs = [(150, 1000), (150, -1000), (150, 2000), (150, -2000)];
            let (cue, samples) = r.levels_in(flac, &songs);
            r.open_sheet(&cue);
            let moved: Rc<RefCell<Vec<(usize, usize)>>> = Rc::default();
            let (keep, heard) = (moved.clone(), r.shared.clone());
            r.player.connect(move |event| {
                if let Event::Current(Some(at)) = event {
                    keep.borrow_mut().push((*at, heard.frames()));
                }
            });
            r.player.play();
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            let heard = r.shared.left();
            assert_eq!(r.currents()[..4], [0, 1, 2, 3], "flac {flac}");
            assert!(
                heard == samples,
                "flac {flac}: one for one: {} heard, {} wanted",
                heard.len(),
                samples.len()
            );
            let one = frame(150, 44100);
            for (at, frames) in moved.borrow().iter().skip(1).take(3) {
                let off = (*frames as i64 - (at * one) as i64) * 1000 / 44100;
                assert!(
                    off.abs() <= 150,
                    "flac {flac}: Current({at}) with the sound {off} ms from the song's start"
                );
            }
        });
    }
}

#[test]
fn paused_shortly_before_the_end_of_a_song_it_is_still_that_song_and_going_on_loses_nothing() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, samples) = r.levels_in(flac, &[(150, 1000), (150, -1000), (150, 2000)]);
            r.open_sheet(&cue);
            r.player.play();
            r.wait("near the end of the first song", || {
                r.player.position().is_some_and(|p| p > 1_650_000_000) || r.player.current() != Some(0)
            });
            r.player.pause();
            let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            r.wait("a second and a half paused", || std::time::Instant::now() > until);
            let (current, position) = (r.player.current(), r.player.position());
            r.player.play();
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert_eq!(
                current,
                Some(0),
                "flac {flac}: paused in the first song, the Fila stays there"
            );
            assert!(
                position.is_some_and(|p| (1_600_000_000..2_000_000_000).contains(&p)),
                "flac {flac}: {position:?}"
            );
            assert_eq!(r.currents()[..3], [0, 1, 2], "flac {flac}");
            assert!(r.shared.left() == samples, "flac {flac}: every sample is heard");
        });
    }
}

#[test]
fn a_joint_does_not_wait_for_the_main_loop() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, samples) = r.levels_in(flac, &[(150, 1000), (150, -1000), (150, 2000)]);
            r.open_sheet(&cue);
            r.player.play();
            r.wait("in the first song", || {
                r.player.position().is_some_and(|p| p > 1_200_000_000)
            });
            let before = r.shared.frames();
            // the loop is not run for a second and a half, across the joint at two seconds
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let got = r.shared.frames() - before;
            assert!(
                got >= 44100 * 13 / 10,
                "flac {flac}: the sink got {got} frames in 1.5 s with the loop not running"
            );
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert_eq!(r.currents()[..3], [0, 1, 2], "flac {flac}");
            assert!(r.shared.left() == samples, "flac {flac}: every sample, on time");
        });
    }
}

#[test]
fn a_song_followed_by_a_file_of_its_own_lets_out_nothing_of_the_stretch_after_it() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 150, 75], None);
            if flac {
                r.as_flac();
            }
            let other = path_in(&r.dir, "outro.wav");
            let other_samples = noise(frame(75, 44100), 77);
            write_wav(&other, 44100, &other_samples);
            r.open_songs(&cue, 1);
            let mut track = Track::from_path(&other);
            probe::fill(&mut track, &r.cache());
            r.player.append(vec![track]);
            r.player.play();
            r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
            let extra = leaked(&r.shared.left(), &source, frame(75, 44100), &other_samples);
            assert_eq!(
                extra, 0,
                "flac {flac}: {extra} frames of the stretch after got out"
            );
        });
    }
}

#[test]
fn repeating_one_song_lets_out_nothing_of_the_stretch_after_it() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 150, 75], None);
            if flac {
                r.as_flac();
            }
            r.open_songs(&cue, 1);
            r.player.set_repeat(Repeat::Track);
            r.player.play();
            let end = frame(75, 44100);
            r.wait("it goes round three times", || r.shared.frames() > 3 * end + 4000);
            r.player.stop();
            let heard = r.shared.left();
            // every round starts with the song's first frames
            let first = &source[..64];
            let starts: Vec<usize> = (0..heard.len().saturating_sub(63))
                .filter(|&at| heard[at..at + 64] == *first)
                .collect();
            assert!(starts.len() >= 3, "flac {flac}: rounds {starts:?}");
            assert_eq!(starts[0], 0);
            for round in starts.windows(2) {
                let (from, to) = (round[0], round[1]);
                assert!(
                    heard[from..from + end] == source[..end],
                    "flac {flac}: the round, sample by sample"
                );
                let extra = to - from - end;
                assert_eq!(
                    extra, 0,
                    "flac {flac}: {extra} frames of the stretch after got out in a round"
                );
            }
        });
    }
}

#[test]
fn the_last_song_of_the_fila_lets_out_nothing_of_the_stretch_after_it() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 150, 75], None);
            if flac {
                r.as_flac();
            }
            r.open_songs(&cue, 1);
            r.player.play();
            r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
            let extra = leaked(&r.shared.left(), &source, frame(75, 44100), &[]);
            assert_eq!(
                extra, 0,
                "flac {flac}: {extra} frames of the stretch after got out"
            );
        });
    }
}

/// How long before the end of a song what comes next is changed: in the middle of it, and at the last
/// moment (a stop set where the file is read would come too late there).
const BEFORE_THE_END: [u64; 2] = [1500, 60];

#[test]
fn turning_repeat_one_on_while_a_song_plays_lets_out_nothing_of_the_stretch_after_it() {
    for (flac, before) in FORMATS.into_iter().flat_map(|f| BEFORE_THE_END.map(|b| (f, b))) {
        rig(|r| {
            let songs = [(150, 1000), (150, -1000), (150, 2000)];
            let (cue, _) = r.levels_in(flac, &songs);
            r.open_sheet(&cue);
            r.player.play();
            r.wait_close(before);
            r.player.set_repeat(Repeat::Track);
            let one = frame(150, 44100);
            r.wait("it goes round", || r.shared.frames() > 2 * one + 4000);
            r.player.stop();
            let heard = r.shared.left();
            // the song again, not the song after it: no frame at the second song's level
            let out = heard.iter().filter(|&&s| s != 1000).count();
            assert_eq!(
                out, 0,
                "flac {flac}, {before} ms before: frames that are not the song's got out"
            );
            assert_eq!(r.player.current(), Some(0));
        });
    }
}

#[test]
fn turning_repeat_one_off_while_a_song_plays_goes_on_to_the_next_song_losing_nothing() {
    for (flac, before) in FORMATS.into_iter().flat_map(|f| BEFORE_THE_END.map(|b| (f, b))) {
        rig(|r| {
            let songs = [(150, 1000), (150, -1000), (150, 2000)];
            let (cue, samples) = r.levels_in(flac, &songs);
            r.open_sheet(&cue);
            r.player.set_repeat(Repeat::Track);
            r.player.play();
            r.wait_close(before);
            r.player.set_repeat(Repeat::Off);
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert_eq!(r.currents()[..3], [0, 1, 2], "flac {flac}, {before} ms before");
            assert!(
                r.shared.left() == samples,
                "flac {flac}, {before} ms before: every sample, one for one"
            );
        });
    }
}

#[test]
fn on_the_sink_the_program_uses_which_chooses_its_device_later_the_end_of_a_song_is_exact_too() {
    use gstreamer::prelude::*;
    rig(|r| {
        let (cue, _, _) = r.disc(44100, &[75, 150], None);
        r.as_flac();
        // the program's sink looks for a device when it is started: here there is none to look for, no
        // sink that opens one can be chosen, and it plays to nothing at the speed of the clock
        let sinks = || {
            gstreamer::ElementFactory::factories_with_type(
                gstreamer::ElementFactoryType::SINK | gstreamer::ElementFactoryType::MEDIA_AUDIO,
                gstreamer::Rank::MARGINAL,
            )
        };
        for factory in sinks() {
            factory.set_rank(gstreamer::Rank::NONE);
        }
        assert!(sinks().is_empty(), "no sink of a device is left to choose");
        let sink = gstreamer::ElementFactory::make("autoaudiosink").build().unwrap();
        let player = Player::new(sink.clone()).unwrap();
        let heard = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let count = heard.clone();
        sink.static_pad("sink")
            .unwrap()
            .add_probe(gstreamer::PadProbeType::BUFFER, move |pad, info| {
                let format = gstreamer_audio::AudioInfo::from_caps(&pad.current_caps().unwrap()).unwrap();
                let bytes = info.buffer().unwrap().size() as u64;
                count.fetch_add(
                    bytes / u64::from(format.bpf()),
                    std::sync::atomic::Ordering::Relaxed,
                );
                gstreamer::PadProbeReturn::Ok
            });
        let ended = Rc::new(std::cell::Cell::new(false));
        let told = ended.clone();
        player.connect(move |event| {
            if matches!(event, Event::Ended) {
                told.set(true);
            }
        });
        let mut song = cue::open(&cue).unwrap().tracks.remove(0);
        probe::fill(&mut song, &r.cache());
        player.append(vec![song]);
        player.play();
        r.wait("the Fila ends", || ended.get());
        assert_eq!(heard.load(std::sync::atomic::Ordering::Relaxed), 44100);
    });
}

#[test]
fn sound_the_device_takes_still_encoded_ends_with_the_packet_the_end_of_the_song_falls_in() {
    use gstreamer::prelude::*;
    rig(|r| {
        let (_, wav, _) = r.disc(44100, &[75, 150], None);
        let mp3 = r.dir.path().join("disco.mp3");
        run_to_end(&format!(
            "filesrc location=\"{}\" ! wavparse ! audioconvert ! lamemp3enc ! id3v2mux ! filesink location=\"{}\"",
            wav.display(),
            mp3.display()
        ));
        std::fs::write(r.dir.path().join("mp3.cue"), sheet("disco.mp3", &[0, 75])).unwrap();
        // a device that decodes by itself, as a receiver on a digital output may
        let sink = gstreamer::parse::bin_from_description(
            "capsfilter caps=audio/mpeg,mpegversion=1,layer=3,parsed=true ! fakesink name=keep sync=true",
            true,
        )
        .unwrap();
        let times: std::sync::Arc<std::sync::Mutex<Vec<u64>>> = std::sync::Arc::default();
        let keep = times.clone();
        sink.by_name("keep")
            .unwrap()
            .static_pad("sink")
            .unwrap()
            .add_probe(gstreamer::PadProbeType::BUFFER, move |_, info| {
                let start = info.buffer().unwrap().pts().map(|t| t.nseconds());
                keep.lock().unwrap().extend(start);
                gstreamer::PadProbeReturn::Ok
            });
        let player = Player::new(sink.upcast()).unwrap();
        let ended = Rc::new(std::cell::Cell::new(false));
        let told = ended.clone();
        player.connect(move |event| {
            if matches!(event, Event::Ended) {
                told.set(true);
            }
        });
        let mut song = cue::open(&r.dir.path().join("mp3.cue")).unwrap().tracks.remove(0);
        probe::fill(&mut song, &r.cache());
        player.append(vec![song]);
        player.play();
        r.wait("the Fila ends", || ended.get());
        let last = *times
            .lock()
            .unwrap()
            .last()
            .expect("the packets arrive as they are");
        assert!(
            (970_000_000..1_000_000_000).contains(&last),
            "the last packet, of 26 ms, starts before the end of the song: {last}"
        );
    });
}

#[test]
fn a_file_of_its_own_after_a_sheet_is_heard_whole_even_with_the_main_loop_held() {
    // after one song of the sheet (cut at its end), and after its last (the end of the big file)
    for (flac, songs) in FORMATS.into_iter().flat_map(|f| [(f, 1), (f, 2)]) {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 75], None);
            if flac {
                r.as_flac();
            }
            let other = path_in(&r.dir, "outro.wav");
            let other_samples = noise(frame(225, 44100), 77);
            write_wav(&other, 44100, &other_samples);
            r.open_songs(&cue, songs);
            let mut track = Track::from_path(&other);
            probe::fill(&mut track, &r.cache());
            r.player.append(vec![track]);
            r.player.play_index(songs - 1);
            r.wait("the song plays", || {
                r.player.position().is_some_and(|p| p > 500_000_000)
            });
            // held across the change, and until well into the other file
            std::thread::sleep(std::time::Duration::from_millis(2500));
            r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
            let one = frame(75, 44100);
            let song = &source[(songs - 1) * one..songs * one];
            assert!(
                r.shared.left() == [song, &other_samples[..]].concat(),
                "flac {flac}, song {songs}: the song, then the file, sample by sample: {} frames",
                r.shared.frames()
            );
            assert_eq!(r.currents()[..2], [songs - 1, songs], "flac {flac}");
        });
    }
}

#[test]
fn songs_shorter_than_a_piece_of_sound_of_the_decoder_end_where_they_should_too() {
    // a song of 80 ms is cut inside the first block of a FLAC, and starts inside another; the file is
    // read to its end before the first sound goes out
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[6, 91, 7], None);
            if flac {
                r.as_flac();
            }
            let (one, two) = (frame(6, 44100), frame(97, 44100));
            r.open_sheet(&cue);
            r.player.set_repeat(Repeat::Track);
            r.player.play();
            r.wait("it goes round", || r.shared.frames() > 3 * one);
            r.player.stop();
            let heard = r.shared.left();
            for (at, round) in heard.chunks(one).take(3).enumerate() {
                assert!(
                    *round == source[..one],
                    "flac {flac}: round {at} of the first song"
                );
            }
            // the last song, and a file of its own after it
            r.player.set_repeat(Repeat::Off);
            let other = path_in(&r.dir, "outro.wav");
            let other_samples = noise(frame(30, 44100), 77);
            write_wav(&other, 44100, &other_samples);
            let mut track = Track::from_path(&other);
            probe::fill(&mut track, &r.cache());
            r.player.append(vec![track]);
            r.shared.clear();
            r.events.borrow_mut().clear();
            r.player.play_index(2);
            r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
            assert!(
                r.shared.left() == [&source[two..], &other_samples[..]].concat(),
                "flac {flac}: the last song, then the file: {} frames",
                r.shared.frames()
            );
            assert_eq!(r.currents()[..2], [2, 3], "flac {flac}");
        });
    }
}

#[test]
fn turning_the_shuffle_on_or_off_while_a_song_plays_gives_that_song_the_right_end() {
    for (flac, on) in FORMATS.into_iter().flat_map(|f| [(f, true), (f, false)]) {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 75, 75], None);
            if flac {
                r.as_flac();
            }
            // two of the three songs: with the shuffle on, the second is followed by the first; with it
            // off, by the end of the Fila; never by the third stretch of the file
            r.open_songs(&cue, 2);
            r.player.set_shuffle(!on);
            r.player.play_index(1);
            r.wait("the second song plays", || {
                r.player.position().is_some_and(|p| p > 500_000_000)
            });
            r.player.set_shuffle(on);
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            let one = frame(75, 44100);
            let after = if on { &source[..one] } else { &[] };
            assert!(
                r.shared.left() == [&source[one..2 * one], after].concat(),
                "flac {flac}, on {on}: the second song, then what the shuffle says, sample by sample: {}",
                r.shared.frames()
            );
        });
    }
}

#[test]
fn a_seek_in_a_song_leaves_the_joints_after_it_exact() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[150, 77, 75], None);
            if flac {
                r.as_flac();
            }
            r.open_sheet(&cue);
            r.player.play();
            r.wait("it plays", || {
                r.player.position().is_some_and(|p| p > 200_000_000)
            });
            // 1.6 s: a whole number of frames
            r.player.seek(1_600_000_000);
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert!(
                r.shared.left().ends_with(&source[70560..]),
                "flac {flac}: from the place of the seek to the end of the disc, sample by sample"
            );
            assert!(
                r.shared.frames() < source.len(),
                "flac {flac}: what the seek went over is not heard"
            );
            assert_eq!(r.currents()[..3], [0, 1, 2], "flac {flac}");
        });
    }
}

#[test]
fn with_a_device_that_keeps_a_fifth_of_a_second_the_fila_still_moves_with_what_is_heard() {
    use gstreamer::prelude::*;
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[150, 150, 75], None);
            if flac {
                r.as_flac();
            }
            r.open_sheet(&cue);
            // the sink takes the sound 0.2 s before its time, as a device with a buffer does
            let bin: gstreamer::Bin = r
                .player
                .playbin()
                .property::<gstreamer::Element>("audio-sink")
                .downcast()
                .unwrap();
            bin.by_name("keep")
                .unwrap()
                .set_property("ts-offset", -200_000_000i64);
            let late: Rc<RefCell<Vec<(usize, i64)>>> = Rc::default();
            let (keep, pipeline) = (late.clone(), r.player.playbin());
            r.player.connect(move |event| {
                if let (Event::Current(Some(at)), Some(now)) =
                    (event, pipeline.query_position::<gstreamer::ClockTime>())
                {
                    let start = nanos_of([0, 150, 300][*at]);
                    keep.borrow_mut()
                        .push((*at, (now.nseconds() as i64 - start as i64) / 1_000_000));
                }
            });
            r.player.play();
            r.wait("the device has the start of the second song", || {
                r.shared.frames() > frame(150, 44100) + 1000
            });
            assert_eq!(
                r.player.current(),
                Some(0),
                "flac {flac}: handed over, not heard yet"
            );
            r.player.pause();
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            r.wait("half a second paused", || std::time::Instant::now() > until);
            assert_eq!(r.player.current(), Some(0), "flac {flac}: paused before the end");
            assert!(r.player.position().is_some_and(|p| p < 2_000_000_000));
            // back in the song: what the device was handed is thrown away, the joint comes again
            r.player.seek(800_000_000);
            r.player.play();
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert_eq!(r.currents()[..3], [0, 1, 2], "flac {flac}");
            assert!(r.shared.left().ends_with(&source[35280..]), "flac {flac}");
            assert!(
                r.shared.frames() > source.len(),
                "flac {flac}: what comes after the place of the seek is heard again"
            );
            let late = late.borrow();
            let moves: Vec<_> = late.iter().filter(|(at, _)| *at > 0).collect();
            assert_eq!(moves.len(), 2, "flac {flac}: {late:?}");
            assert!(
                moves.iter().all(|(_, ms)| (0..=150).contains(ms)),
                "flac {flac}: ms after the start of each song is heard: {late:?}"
            );
        });
    }
}

#[test]
fn paused_and_played_again_at_once_a_song_later_in_the_file_still_starts_at_its_own_start() {
    use gstreamer::prelude::*;
    for flac in FORMATS {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[150, 75], None);
            if flac {
                r.as_flac();
            }
            r.open_sheet(&cue);
            r.player.play_index(1);
            r.player.pause();
            // the pipeline is ready (this waits for it), and the main loop, not run here, has not seen it
            let (ready, state, _) = r.player.playbin().state(gstreamer::ClockTime::from_seconds(20));
            assert_eq!(
                (ready, state),
                (
                    Ok(gstreamer::StateChangeSuccess::Success),
                    gstreamer::State::Paused
                )
            );
            r.player.play();
            // it is not told to play before it is moved to the song's start
            let (_, state, next) = r.player.playbin().state(gstreamer::ClockTime::ZERO);
            assert_eq!(
                (state, next),
                (gstreamer::State::Paused, gstreamer::State::VoidPending)
            );
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert!(
                r.shared.left() == source[frame(150, 44100)..],
                "flac {flac}: the second song alone, sample by sample: {} frames",
                r.shared.frames()
            );
        });
    }
}

#[test]
fn a_sheet_costs_the_main_loop_no_wake_up_that_a_plain_file_does_not() {
    // the wake-ups of the loop in a second of stopped, playing and paused, for a player given a sheet
    // and for one given the same disc as a plain file
    fn wakes(sheet: bool, flac: bool) -> [u32; 3] {
        let mut found = [0; 3];
        rig(|r| {
            let (cue, mut file, _) = r.disc(44100, &[300, 300], None);
            if flac {
                r.as_flac();
                file.set_extension("flac");
            }
            if sheet {
                r.open_sheet(&cue);
            } else {
                let mut track = Track::from_path(&file);
                probe::fill(&mut track, &r.cache());
                r.player.append(vec![track]);
            }
            let count = |ms: u64| {
                // what starting or pausing left on the bus is not counted
                let settled = std::time::Instant::now() + std::time::Duration::from_millis(500);
                while std::time::Instant::now() < settled {
                    r.context.iteration(false);
                }
                let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
                let mut count = 0;
                while std::time::Instant::now() < end {
                    if r.context.iteration(false) {
                        count += 1;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                count
            };
            found[0] = count(1000);
            r.player.play();
            r.wait("it plays", || {
                r.player.position().is_some_and(|p| p > 200_000_000)
            });
            found[1] = count(1000);
            r.player.pause();
            found[2] = count(1000);
            r.player.stop();
        });
        found
    }
    for flac in FORMATS {
        let (sheet, plain) = (wakes(true, flac), wakes(false, flac));
        println!(
            "flac {flac}: stopped, playing, paused: {sheet:?} with a sheet, {plain:?} with a plain file"
        );
        // both have the player's own timer of a second, which takes two or three turns of the loop and may
        // fall on the edge of a window; a timer of 20 ms would add 50
        assert!(
            sheet.iter().zip(plain).all(|(a, b)| a.abs_diff(b) <= 3),
            "flac {flac}: {sheet:?} with a sheet, {plain:?} with a plain file"
        );
    }
}

// ---- the exclusive mode ----

/// Plays a disc of three songs on the device of a file, and the file is the source, sample by sample.
fn exclusive_disc(rate: u32, songs: &[u64], flac: bool) {
    rig(|r| {
        let (cue, _, samples) = r.disc(rate, songs, None);
        if flac {
            r.as_flac();
        }
        let files = r.alsa_files(2);
        r.open_sheet(&cue);
        assert_eq!(r.player.tracks().len(), songs.len());
        // what the Sinal says at each change
        let signals: Rc<RefCell<Vec<Signal>>> = Rc::default();
        let (keep, player) = (signals.clone(), r.player.clone());
        r.player.connect(move |event| {
            if matches!(event, Event::Mode) {
                keep.borrow_mut().push(player.signal());
            }
        });
        r.player.set_exclusive(true);
        r.player.confirm_exclusive();
        r.player.play();
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        let got = std::fs::read(&files[0]).unwrap();
        let wanted = bytes_of(&samples);
        assert_eq!(got.len(), wanted.len(), "{rate} Hz: not a sample lost or added");
        let wrong = got.iter().zip(&wanted).position(|(a, b)| a != b);
        assert_eq!(
            wrong, None,
            "{rate} Hz: the first byte that differs from the file"
        );
        assert_eq!(r.currents()[..songs.len()], (0..songs.len()).collect::<Vec<_>>());
        assert_eq!(
            r.player.outputs_built(),
            1,
            "{rate} Hz: one stream, never opened again"
        );
        assert_eq!(r.shared.frames(), 0, "nothing went through the shared mix");
        let on: Vec<Signal> = signals
            .borrow()
            .iter()
            .filter(|s| **s != Signal::Off)
            .cloned()
            .collect();
        assert!(!on.is_empty());
        assert!(
            on.iter().all(|s| matches!(
                s,
                Signal::On {
                    guarantee: Guarantee::BitPerfect,
                    broken: false,
                    ..
                }
            )),
            "{rate} Hz: the Sinal says bit for bit all through: {on:?}"
        );
    });
}

#[test]
fn on_the_device_the_songs_of_a_sheet_are_the_file_sample_by_sample_at_44100() {
    // 588 frames to a unit
    for flac in FORMATS {
        exclusive_disc(44100, &[100, 151, 120], flac);
    }
}

#[test]
fn on_the_device_the_songs_of_a_sheet_are_the_file_sample_by_sample_where_a_unit_is_not_whole_frames() {
    // 32000 / 75 = 426.67 frames to a unit
    for flac in FORMATS {
        exclusive_disc(32000, &[101, 150, 122], flac);
    }
}

#[test]
fn on_the_device_a_song_starts_at_its_own_start_and_its_position_and_seek_are_its_own() {
    rig(|r| {
        let (cue, _, samples) = r.disc(44100, &[150, 300, 150], None);
        let files = r.alsa_files_held(3, 3);
        r.open_sheet(&cue);
        r.player.set_exclusive(true);
        r.player.confirm_exclusive();
        // the second song asked for: the device gets the file from there on
        r.player.play_index(1);
        r.wait("it plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        assert_eq!(r.player.duration(), Some(4_000_000_000), "the song's length");
        assert!(
            r.player.position().unwrap() < 1_500_000_000,
            "counted from the start of the song"
        );
        r.player.pause();
        r.wait("paused", || r.player.state() == State::Paused);
        r.player.seek(2_000_000_000);
        let at = r.player.position().unwrap();
        assert!(at.abs_diff(2_000_000_000) < 200_000_000, "{at}");
        // going on opens the device again, and its first sound is the one of the place asked for
        r.player.play();
        r.wait("it plays from there", || {
            r.player.position().is_some_and(|p| p > 2_100_000_000)
        });
        r.player.pause();
        r.player.skip(-10);
        assert!(
            r.player.position().unwrap() < 500_000_000,
            "back to the start of the song, no further"
        );
        r.player.play();
        r.wait("it plays from its start", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        // and a seek while it plays moves the sound too
        r.player.seek(3_000_000_000);
        r.wait("it plays on from there", || {
            r.player.position().is_some_and(|p| p > 3_100_000_000)
        });
        r.player.stop();
        let got = std::fs::read(&files[0]).unwrap();
        let from = frame(150, 44100);
        let wanted = bytes_of(&samples[from..]);
        let n = 4 * 1000;
        assert_eq!(
            &got[..n],
            &wanted[..n],
            "the first sound of the second song is its first frame"
        );
        let resumed = std::fs::read(&files[1]).unwrap();
        assert!(
            resumed[..n] == bytes_of(&samples[from + 2 * 44100..])[..n],
            "after the seek, two seconds into the song"
        );
        let again = std::fs::read(&files[2]).unwrap();
        assert!(again[..n] == wanted[..n], "after going back, its first frame");
        let place = bytes_of(&samples[from + 3 * 44100..][..1000]);
        assert!(
            again.windows(place.len()).any(|sound| sound == place),
            "after the seek while it played, three seconds into the song"
        );
        assert_eq!(r.currents()[0], 1);
    });
}

#[test]
fn a_song_asked_for_by_next_in_the_exclusive_mode_starts_where_the_sheet_says() {
    rig(|r| {
        let (cue, _, samples) = r.disc(44100, &[75, 150, 75], None);
        // held, the first song is still the one that plays when the next is asked for
        let files = r.alsa_files_held(3, 1);
        r.open_sheet(&cue);
        r.player.set_exclusive(true);
        r.player.confirm_exclusive();
        r.player.play_index(0);
        r.wait("it plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        r.player.next();
        r.wait("the next song plays", || r.player.current() == Some(1));
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        // the second opening is the run that began at the second song: the file from there to its end
        let got = std::fs::read(&files[1]).unwrap();
        let wanted = bytes_of(&samples[frame(75, 44100)..]);
        assert_eq!(got.len(), wanted.len());
        assert!(
            got == wanted,
            "from the start of the second song to the end of the disc"
        );
    });
}

/// Switching the exclusive mode in the middle of the second song of a sheet: it goes on from where it was,
/// counted from its own start in the file.
fn switch_in_the_middle(to_exclusive: bool) {
    rig(|r| {
        let (cue, _, _) = r.disc(44100, &[150, 300, 150], None);
        let _files = r.alsa_files_held(4, 4);
        r.open_sheet(&cue);
        if !to_exclusive {
            r.player.set_exclusive(true);
            r.player.confirm_exclusive();
        }
        r.player.play_index(1);
        r.wait("it plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        r.player.seek(2_000_000_000);
        r.wait("it is past the seek", || {
            r.player.position().is_some_and(|p| p > 2_200_000_000)
        });
        let before = r.player.position().unwrap();
        r.player.set_exclusive(to_exclusive);
        if to_exclusive {
            r.player.confirm_exclusive();
        }
        r.wait("it plays on", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        let after = r.player.position().expect("a place");
        assert!(
            (before..before + 500_000_000).contains(&after),
            "counted from the song's own start in the file: {before} then {after}"
        );
        assert_eq!(r.player.state(), State::Playing);
        assert_eq!(r.player.current(), Some(1), "still the second song");
        assert_eq!(r.player.duration(), Some(4_000_000_000), "its own length");
        r.player.seek(3_000_000_000);
        let moved = r.player.position().unwrap();
        assert!(
            moved.abs_diff(3_000_000_000) < 300_000_000,
            "a seek is counted from the song's start: {moved}"
        );
        assert_eq!(r.player.current(), Some(1));
        r.player.stop();
    });
}

#[test]
fn turning_the_exclusive_mode_on_in_the_middle_of_a_song_of_a_sheet_goes_on_from_there() {
    switch_in_the_middle(true);
}

#[test]
fn turning_the_exclusive_mode_off_in_the_middle_of_a_song_of_a_sheet_goes_on_from_there() {
    switch_in_the_middle(false);
}

// ---- the same name with another sound extension ----

/// What opening the sheet in `dir` says is wrong, or the sound files it plays.
fn files_of(dir: &std::path::Path, named: &str) -> Result<Vec<PathBuf>, String> {
    let path = dir.join("folha.cue");
    std::fs::write(&path, sheet(named, &[0, 30])).unwrap();
    cue::open(&path)
        .map(|opened| opened.files)
        .map_err(|why| why.sentence())
}

#[test]
fn a_sheet_naming_wav_plays_the_flac_of_the_same_name_when_it_is_the_only_one() {
    rig(|r| {
        let (cue, _, source) = r.disc(44100, &[75, 75], None);
        r.as_flac();
        let flac = r.dir.path().join("disco.flac");
        r.open_sheet(&cue);
        assert_eq!(r.player.tracks().len(), 2);
        assert!(r.player.tracks().iter().all(|t| t.path == flac));
        r.player.play_index(1);
        r.wait("it plays", || {
            r.player.position().is_some_and(|p| p > 100_000_000)
        });
        assert_eq!(r.player.duration(), Some(nanos_of(75)), "the song's own stretch");
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        assert!(
            r.shared.left() == source[frame(75, 44100)..],
            "the second song's sound"
        );
    });
}

#[test]
fn a_ripped_disc_with_its_picture_and_its_log_opens_as_its_songs() {
    rig(|r| {
        // what a ripper leaves: the sheet still names the WAV that was made into the FLAC
        let (_, wav, source) = r.disc(44100, &[75, 75], None);
        let dir = r.dir.path().join("Album");
        std::fs::create_dir(&dir).unwrap();
        let flac = dir.join("Album.flac");
        to_flac(&wav, &flac);
        std::fs::write(dir.join("Album.cue"), sheet("Album.wav", &[0, 75])).unwrap();
        std::fs::write(dir.join("Album.jpg"), b"a picture").unwrap();
        std::fs::write(dir.join("Album.log"), b"a log").unwrap();
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        for opened in [dir.join("Album.cue"), dir.clone()] {
            r.player.clear();
            let _ = open(&opener, &[opened.clone()]);
            r.wait("read", || r.player.tracks().iter().all(|t| t.read));
            let tracks = r.player.tracks();
            assert_eq!(tracks.len(), 2, "{}", opened.display());
            assert!(
                tracks
                    .iter()
                    .all(|t| t.path == flac && t.cue.is_some() && t.problem.is_none())
            );
        }
        r.shared.clear();
        r.player.play();
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        assert!(r.shared.left() == source, "the disc, sample by sample");
    });
}

#[test]
fn two_candidates_are_not_guessed_and_the_file_is_said_to_be_missing() {
    rig(|r| {
        let dir = r.dir.path();
        std::fs::write(dir.join("disco.flac"), b"a").unwrap();
        std::fs::write(dir.join("disco.mp3"), b"b").unwrap();
        assert_eq!(
            files_of(dir, "disco.wav").unwrap_err(),
            "o arquivo de som disco.wav não está na pasta da folha"
        );
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        let opened = open(&opener, &[dir.join("folha.cue")]);
        assert_eq!(opened.first, None);
        assert!(r.player.tracks().is_empty(), "nothing goes to the Fila");
    });
}

#[test]
fn the_candidate_may_differ_in_case_and_the_name_may_have_dots() {
    rig(|r| {
        let dir = r.dir.path();
        std::fs::write(dir.join("DISCO.FLAC"), b"a").unwrap();
        assert_eq!(files_of(dir, "disco.wav").unwrap(), [dir.join("DISCO.FLAC")]);
        std::fs::write(dir.join("disco.1.flac"), b"a").unwrap();
        assert_eq!(files_of(dir, "disco.1.wav").unwrap(), [dir.join("disco.1.flac")]);
        // the dots are the name's: `disco.1` is not `disco`
        std::fs::remove_file(dir.join("DISCO.FLAC")).unwrap();
        assert!(files_of(dir, "disco.wav").is_err());
    });
}

#[test]
fn what_is_not_a_sound_is_not_a_candidate_and_the_named_file_comes_first() {
    rig(|r| {
        let dir = r.dir.path();
        for other in ["disco.txt", "disco.wav.txt", "disco.mkv", "disco.mp4"] {
            std::fs::write(dir.join(other), b"x").unwrap();
        }
        std::fs::create_dir(dir.join("disco.ogg")).unwrap();
        assert_eq!(
            files_of(dir, "disco.wav").unwrap_err(),
            "o arquivo de som disco.wav não está na pasta da folha"
        );
        // a name with no extension has no candidate
        std::fs::write(dir.join("disco.flac"), b"a").unwrap();
        assert!(files_of(dir, "disco").is_err());
        // the named file itself, with another extension beside it: the named one
        std::fs::write(dir.join("disco.wav"), b"w").unwrap();
        assert_eq!(files_of(dir, "disco.wav").unwrap(), [dir.join("disco.wav")]);
    });
}

#[test]
fn a_sheet_with_two_file_lines_takes_one_exact_and_one_found_by_the_name() {
    rig(|r| {
        let dir = r.dir.path();
        std::fs::write(dir.join("a.wav"), b"a").unwrap();
        std::fs::write(dir.join("b.flac"), b"b").unwrap();
        let text = "FILE \"a.wav\" WAVE\n TRACK 01 AUDIO\n  TITLE \"Um\"\n  INDEX 01 00:00:00\nFILE \"b.wav\" WAVE\n TRACK 02 AUDIO\n  TITLE \"Dois\"\n  INDEX 01 00:00:00\n";
        std::fs::write(dir.join("folha.cue"), text).unwrap();
        let opened = cue::open(&dir.join("folha.cue")).unwrap();
        let paths: Vec<_> = opened.tracks.iter().map(|t| t.path.clone()).collect();
        assert_eq!(paths, [dir.join("a.wav"), dir.join("b.flac")]);
    });
}

#[test]
fn opening_the_folder_the_file_found_by_the_name_is_the_one_hidden_behind_the_sheet() {
    rig(|r| {
        let flac = path_in(&r.dir, "disco.flac");
        write_wav(&flac, 44100, &noise(frame(150, 44100), 4));
        std::fs::write(r.dir.path().join("folha.cue"), sheet("disco.wav", &[0, 75])).unwrap();
        let opener = Opener::new(&r.player, &r.cache(), |_| {});
        let opened = open(&opener, &[r.dir.path().to_owned()]);
        assert_eq!(opened.said, "");
        r.wait("read", || r.player.tracks().iter().all(|t| t.read));
        let names: Vec<String> = r.player.tracks().iter().map(|t| t.title.clone()).collect();
        assert_eq!(names, ["Canção 1", "Canção 2"], "the disc once, as its songs");
    });
}

#[test]
fn the_times_in_a_sheet_are_minutes_seconds_and_75ths_of_a_second() {
    rig(|r| {
        write_wav(&path_in(&r.dir, "disco.wav"), 44100, &noise(4410, 1));
        let path = path_in(&r.dir, "folha.cue");
        let text =
            "FILE \"disco.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:15\nTRACK 02 AUDIO\nINDEX 01 01:02:60\n";
        std::fs::write(&path, text).unwrap();
        let tracks = cue::open(&path).unwrap().tracks;
        assert_eq!(
            tracks[0].start_nanos(),
            200_000_000,
            "15 of 75: a fifth of a second"
        );
        assert_eq!(tracks[0].end_nanos(), Some(62_800_000_000));
        assert_eq!(tracks[1].start_nanos(), 62_800_000_000);
    });
}

// ---- a sound file for each song ----

/// A sound file for each song, `01`, `02`..., each with samples of its own, `lengths` in 75ths of a
/// second. Answers all the samples, one file after the other.
fn a_file_for_each_song(r: &Rig, lengths: &[u64], flac: bool) -> Vec<i16> {
    let mut all = Vec::new();
    for (at, &length) in lengths.iter().enumerate() {
        let samples = noise(frame(length, 44100), at as u64 + 11);
        let wav = r.dir.path().join(format!("{:02}.wav", at + 1));
        write_wav(&wav, 44100, &samples);
        if flac {
            to_flac(&wav, &wav.with_extension("flac"));
            std::fs::remove_file(&wav).unwrap();
        }
        all.extend(samples);
    }
    all
}

/// Opens the sheet `text` over a file for each song and plays it from the first song to the end, in
/// both modes, as WAV and as FLAC: every song is as long as its file, and what is heard is the files
/// whole, sample by sample, with no gap between them.
fn every_file_is_heard_whole(text: &str, lengths: &[u64]) {
    for (flac, exclusive) in FORMATS.into_iter().flat_map(|f| [(f, false), (f, true)]) {
        rig(|r| {
            let what = format!("flac {flac}, exclusive {exclusive}");
            let all = a_file_for_each_song(r, lengths, flac);
            let cue = path_in(&r.dir, "folha.cue");
            std::fs::write(&cue, text).unwrap();
            let opened = cue::open(&cue).map_err(|why| why.sentence());
            assert_eq!(opened.map(|o| o.tracks.len()), Ok(lengths.len()), "{what}");
            r.open_sheet(&cue);
            for (track, &length) in r.player.tracks().iter().zip(lengths) {
                // a file's length is told in whole nanoseconds, rounded either way
                assert!(
                    track.duration.is_some_and(|d| d.abs_diff(nanos_of(length)) <= 1),
                    "{what}: each song is as long as its file: {:?}",
                    track.duration
                );
            }
            let files = exclusive.then(|| r.alsa_files(1));
            if exclusive {
                r.player.set_exclusive(true);
                r.player.confirm_exclusive();
            }
            r.player.play();
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            assert_eq!(
                r.currents()[..lengths.len()],
                (0..lengths.len()).collect::<Vec<_>>(),
                "{what}"
            );
            if let Some(files) = files {
                let got = std::fs::read(&files[0]).unwrap();
                assert!(got == bytes_of(&all), "{what}: {} bytes", got.len());
                assert_eq!(r.player.outputs_built(), 1, "{what}: one stream");
                return;
            }
            let heard = r.shared.left();
            assert!(heard == all, "{what}: {} of {} frames", heard.len(), all.len());
            for pair in r.shared.chunks().windows(2) {
                let end = pair[0].pts.unwrap() + pair[0].duration.unwrap();
                assert!(
                    pair[1].pts.unwrap().abs_diff(end) < 100_000,
                    "{what}: a jump in the stream"
                );
            }
        });
    }
}

#[test]
fn a_sheet_with_the_gaps_left_in_the_file_before_opens_and_every_file_is_heard_whole() {
    // what comes before each song is at the end of the file before it: the song is named there, with its
    // index 00, and its index 01 comes after the line of its own file
    every_file_is_heard_whole(
        "TITLE \"Disco\"\r\nFILE \"01.wav\" WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"Um\"\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    TITLE \"Dois\"\r\n    INDEX 00 00:00:60\r\nFILE \"02.wav\" WAVE\r\n    INDEX 01 00:00:00\r\n  TRACK 03 AUDIO\r\n    TITLE \"Três\"\r\n    INDEX 00 00:01:00\r\nFILE \"03.wav\" WAVE\r\n    INDEX 01 00:00:00\r\n",
        &[80, 90, 70],
    );
}

// ---- sheets and files that are not what they say ----

#[test]
fn a_sheet_in_utf_16_is_told_to_have_no_song() {
    rig(|r| {
        let (cue, _, _) = r.disc(44100, &[75, 75], None);
        let text = std::fs::read_to_string(&cue).unwrap();
        let little = |unit: u16| unit.to_le_bytes();
        let big = |unit: u16| unit.to_be_bytes();
        for mark in ["\u{feff}", ""] {
            let units: Vec<u16> = format!("{mark}{text}").encode_utf16().collect();
            for bytes in [
                units.iter().copied().flat_map(little).collect::<Vec<u8>>(),
                units.iter().copied().flat_map(big).collect(),
            ] {
                std::fs::write(&cue, bytes).unwrap();
                let (said, count) = opened(r, &[cue.clone()]);
                assert_eq!(count, 0);
                assert!(said.contains("(a folha não tem nenhuma faixa)"), "{said}");
            }
        }
    });
}

/// What opening `path` says, and how many tracks it put in the Fila.
fn opened(r: &Rig, paths: &[PathBuf]) -> (String, usize) {
    r.player.clear();
    let opened = open(&Opener::new(&r.player, &r.cache(), |_| {}), paths);
    (opened.said, r.player.len())
}

#[test]
fn a_sheet_with_more_songs_files_or_words_than_a_disc_has_is_not_opened_and_says_so() {
    rig(|r| {
        write_wav(&path_in(&r.dir, "disco.wav"), 44100, &noise(4410, 3));
        let songs = |count: usize| -> String {
            (0..count)
                .map(|at| format!("TRACK {} AUDIO\nINDEX 01 {}\n", at + 1, time(at as u64)))
                .collect()
        };
        let words = |bytes: usize| "x".repeat(bytes);
        let file = "FILE \"disco.wav\" WAVE\n";
        let folder = r.dir.path().join("many");
        std::fs::create_dir(&folder).unwrap();
        let files: String = (0..400)
            .map(|at| {
                write_wav(&folder.join(format!("{at}.wav")), 44100, &[0; 8]);
                // the name is not written as in the folder, so the folder has to be looked through
                format!("FILE \"{at}.WAV\" WAVE\nTRACK 1 AUDIO\nINDEX 01 00:00:00\n")
            })
            .collect();
        let said = "(a folha não pôde ser lida (é grande demais para ser uma folha))";
        for (what, folder, text) in [
            ("songs", r.dir.path(), format!("{file}{}", songs(3000))),
            ("one song too many", r.dir.path(), format!("{file}{}", songs(100))),
            (
                "a long artist",
                r.dir.path(),
                format!("PERFORMER \"{}\"\n{file}{}", words(20_000), songs(99)),
            ),
            (
                "a long title",
                r.dir.path(),
                format!("TITLE \"{}\"\n{file}{}", words(20_000), songs(99)),
            ),
            (
                "a long file name",
                r.dir.path(),
                format!("FILE \"{}\" WAVE\n{}", words(20_000), songs(1)),
            ),
            ("files", &folder, files),
        ] {
            let path = folder.join("folha.cue");
            std::fs::write(&path, text).unwrap();
            let (text, count) = opened(r, &[path]);
            assert_eq!(count, 0, "{what}: nothing goes to the Fila");
            assert!(
                text.contains(said),
                "{what}: {}",
                text.chars().take(300).collect::<String>()
            );
        }
        // what a full disc has still opens: 99 songs, and words longer than anyone writes
        let path = path_in(&r.dir, "cheia.cue");
        let text = format!(
            "PERFORMER \"{}\"\nTITLE \"{}\"\n{file}{}",
            words(1000),
            words(1000),
            songs(99)
        );
        std::fs::write(&path, text).unwrap();
        assert_eq!(opened(r, &[path]), (String::new(), 99));
    });
}

#[test]
fn a_song_before_a_track_that_is_not_audio_ends_where_that_track_starts() {
    rig(|r| {
        let (cue, _, source) = r.disc(44100, &[40, 50, 60], None);
        let text = std::fs::read_to_string(&cue).unwrap();
        std::fs::write(&cue, text.replace("TRACK 03 AUDIO", "TRACK 03 MODE1/2352")).unwrap();
        r.open_sheet(&cue);
        assert_eq!(r.player.len(), 2, "the data is not a song");
        assert_eq!(r.player.tracks()[1].duration, Some(nanos_of(50)));
        r.player.play();
        r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
        assert!(
            r.shared.left() == source[..frame(90, 44100)],
            "the songs and nothing of the data: {} frames",
            r.shared.frames()
        );
    });
}

#[test]
fn a_sheet_plays_only_files_that_are_sound() {
    rig(|r| {
        let dir = r.dir.path();
        std::fs::write(dir.join("notas.txt"), b"not a song").unwrap();
        std::fs::write(dir.join("x.bin"), [7; 5000]).unwrap();
        write_wav(&dir.join("sem-nada"), 44100, &noise(4410, 1));
        for name in ["notas.txt", "x.bin", "X.BIN", "sem-nada"] {
            let path = dir.join("folha.cue");
            std::fs::write(&path, sheet(name, &[0, 30])).unwrap();
            let (said, count) = opened(r, &[path]);
            assert_eq!(count, 0, "{name}: nothing goes to the Fila");
            assert!(
                said.contains(&format!("folha.cue (o arquivo {name} não é um arquivo de som)")),
                "{name}: {said}"
            );
        }
        // one that is not there is still said to be missing
        assert_eq!(
            files_of(dir, "outro.txt").unwrap_err(),
            "o arquivo de som outro.txt não está na pasta da folha"
        );
        // the sound made from the file the sheet names plays in its place, as with any other name
        write_wav(&dir.join("x.flac"), 44100, &noise(4410, 1));
        assert_eq!(files_of(dir, "x.bin").unwrap(), [dir.join("x.flac")]);
        // a file no song is in does not stop the others: it is not played
        write_wav(&dir.join("02.wav"), 44100, &noise(4410, 1));
        let text = "FILE \"notas.txt\" BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nFILE \"02.wav\" WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n";
        std::fs::write(dir.join("mista.cue"), text).unwrap();
        let opened = cue::open(&dir.join("mista.cue")).unwrap();
        assert_eq!(opened.files, [dir.join("02.wav")]);
        assert_eq!(opened.tracks[0].path, dir.join("02.wav"));
    });
}

#[test]
fn a_pipe_with_the_name_of_a_sheet_is_told_and_never_opened() {
    let dir = temp();
    let pipe = dir.path().join("cano.cue");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    // on a thread of its own: opened as a file, a pipe nobody writes to waits for ever
    let (tell, told) = std::sync::mpsc::channel();
    let paths = [dir.path().to_owned(), pipe.clone()];
    let opening = std::thread::spawn(move || {
        rig(|r| {
            for path in paths {
                tell.send(opened(r, &[path])).unwrap();
            }
        })
    });
    for what in ["the folder", "the pipe itself"] {
        let answer = told.recv_timeout(std::time::Duration::from_secs(20));
        if answer.is_err() {
            // a writer lets go of whoever waits to read
            drop(std::fs::OpenOptions::new().write(true).open(&pipe));
        }
        let (said, count) = answer.unwrap_or_else(|_| panic!("{what}: opening it never ends"));
        assert_eq!(count, 0, "{what}");
        assert!(
            said.contains("cano.cue (a folha não pôde ser lida (não é um arquivo comum))"),
            "{what}: {said}"
        );
    }
    opening.join().unwrap();
}

// ---- a sound file shorter than the sheet says ----

/// What the Fila says of a song that starts after the sound has ended.
const PAST_THE_END: &str = "A folha põe esta música depois do fim do arquivo de som.";

/// The titles of the songs of the Fila that do not play, with why, as the window says it.
fn failed(r: &Rig) -> Vec<(String, String)> {
    r.player
        .tracks()
        .iter()
        .filter_map(|t| Some((t.title.clone(), koema_onda::failure::of(t)?.sentence())))
        .collect()
}

/// A disc of 3 s, and a sheet for one of 6: the second song crosses the end, two start after it.
fn short_disc(r: &Rig) -> (PathBuf, Vec<i16>) {
    let (cue, _, source) = r.disc(44100, &[225], None);
    std::fs::write(&cue, sheet("disco.wav", &[0, 150, 300, 375])).unwrap();
    (cue, source)
}

#[test]
fn songs_past_the_end_of_the_sound_are_told_and_no_length_is_longer_than_the_sound() {
    rig(|r| {
        let (cue, source) = short_disc(r);
        let said: Rc<RefCell<Vec<String>>> = Rc::default();
        let keep = said.clone();
        let opener = Opener::new(&r.player, &r.cache(), move |text| keep.borrow_mut().push(text));
        open(&opener, &[cue]);
        r.wait("every song is read", || r.player.tracks().iter().all(|t| t.read));
        let lengths: Vec<_> = r.player.tracks().iter().map(|t| t.duration).collect();
        assert_eq!(lengths, [Some(nanos_of(150)), Some(nanos_of(75)), None, None]);
        assert_eq!(
            failed(r),
            ["Canção 3", "Canção 4"].map(|song| (song.to_owned(), PAST_THE_END.to_owned()))
        );
        r.wait("both are told", || said.borrow().len() == 2);
        assert_eq!(
            *said.borrow(),
            ["Canção 3", "Canção 4"].map(|song| format!("Não toca: {song}. {PAST_THE_END}"))
        );
        r.player.play();
        r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(
            r.currents(),
            [0, 1, 0],
            "the last one is the Fila back at its start"
        );
        assert!(r.shared.left() == source);
    });
}

#[test]
fn a_song_past_the_end_of_the_sound_played_before_it_is_read_is_told_too() {
    rig(|r| {
        let (cue, source) = short_disc(r);
        r.player.append(cue::open(&cue).unwrap().tracks);
        r.player.play_index(1);
        r.wait("the second song plays", || r.shared.frames() > 4000);
        assert_eq!(r.player.duration(), Some(nanos_of(75)), "what the file holds");
        r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
        assert!(r.shared.left() == source[frame(150, 44100)..]);
        assert!(
            r.saw(|e| matches!(e, Event::Failed(2, _))),
            "{:?}",
            r.events.borrow()
        );
        assert_eq!(
            failed(r),
            ["Canção 3", "Canção 4"].map(|song| (song.to_owned(), PAST_THE_END.to_owned()))
        );
    });
}

#[test]
fn a_song_past_the_end_of_the_sound_asked_for_by_itself_is_told_each_time_and_nothing_sounds() {
    for flac in FORMATS {
        rig(|r| {
            let (cue, _) = short_disc(r);
            if flac {
                r.as_flac();
            }
            r.player.append(cue::open(&cue).unwrap().tracks);
            // not read, and then known not to play: asked for again, it answers again
            for time in ["the first time", "again"] {
                r.events.borrow_mut().clear();
                r.player.play_index(3);
                r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
                assert!(
                    r.saw(|e| matches!(e, Event::Failed(3, _))),
                    "flac {flac}, {time}: {:?}",
                    r.events.borrow()
                );
                assert_eq!(r.shared.frames(), 0, "flac {flac}, {time}");
            }
        });
    }
}

#[test]
fn songs_past_the_place_where_a_file_was_cut_short_are_told_in_both_modes() {
    // a FLAC says at its start how long it is: cut short, it says more than it holds, and only playing
    // it tells
    for exclusive in [false, true] {
        rig(|r| {
            let (cue, _, source) = r.disc(44100, &[75, 150, 150, 75], None);
            r.as_flac();
            let flac = r.dir.path().join("disco.flac");
            let bytes = std::fs::read(&flac).unwrap();
            // the noise takes the same room everywhere: a third of the file is a third of the sound
            std::fs::write(&flac, &bytes[..bytes.len() / 3]).unwrap();
            r.open_sheet(&cue);
            let files = exclusive.then(|| r.alsa_files(1));
            if exclusive {
                r.player.set_exclusive(true);
                r.player.confirm_exclusive();
            }
            r.player.play();
            r.wait("the end of the Fila", || r.saw(|e| matches!(e, Event::Ended)));
            let heard = match files {
                Some(files) => std::fs::read(&files[0]).unwrap().len() / 4,
                None => r.shared.frames(),
            };
            assert!(
                (frame(100, 44100)..frame(200, 44100)).contains(&heard),
                "exclusive {exclusive}: the sound ends in the second song: {heard} of {}",
                source.len()
            );
            assert_eq!(
                failed(r),
                ["Canção 3", "Canção 4"].map(|song| (song.to_owned(), PAST_THE_END.to_owned())),
                "exclusive {exclusive}"
            );
            let total: u64 = r.player.tracks().iter().filter_map(|t| t.duration).sum();
            let real = heard as u64 * 1_000_000_000 / 44100;
            assert!(
                total <= real + 1_000_000,
                "exclusive {exclusive}: the Fila says {total} ns, the file holds {real}"
            );
        });
    }
}

#[test]
fn a_song_only_the_exclusive_mode_could_not_play_plays_again_out_of_it() {
    rig(|r| {
        // 8-bit sound: the exclusive mode does not play it, the shared mode does
        let (cue, wav, _) = r.disc(44100, &[40, 40], None);
        let eight = r.dir.path().join("oito.wav");
        run_to_end(&format!(
            "filesrc location=\"{}\" ! wavparse ! audioconvert ! audio/x-raw,format=U8 ! wavenc ! filesink location=\"{}\"",
            wav.display(),
            eight.display()
        ));
        std::fs::rename(&eight, &wav).unwrap();
        let _files = r.alsa_files(1);
        r.open_sheet(&cue);
        assert!(
            r.player.tracks().iter().all(|t| t.problem.is_none()),
            "it is read"
        );
        r.player.set_exclusive(true);
        r.player.confirm_exclusive();
        r.player.play();
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        assert!(r.player.tracks().iter().all(|t| t.problem.is_some()));
        assert_eq!(r.shared.frames(), 0);
        r.player.set_exclusive(false);
        assert_eq!(failed(r), [], "nothing is wrong with them in the shared mode");
        r.events.borrow_mut().clear();
        r.player.play();
        r.wait("the Fila ends", || r.saw(|e| matches!(e, Event::Ended)));
        assert_eq!(r.shared.frames(), frame(80, 44100), "both are heard whole");
    });
}

#[test]
fn the_big_file_named_together_with_its_folder_still_plays_whole_beside_its_songs() {
    rig(|r| {
        let (_, wav, _) = r.disc(44100, &[75, 150], None);
        let folder = r.dir.path().to_owned();
        for (paths, wanted) in [
            ([wav.clone(), folder.clone()], ["disco", "Canção 1", "Canção 2"]),
            ([folder, wav], ["Canção 1", "Canção 2", "disco"]),
        ] {
            assert_eq!(opened(r, &paths), (String::new(), 3), "{paths:?}");
            let tracks = r.player.tracks();
            assert_eq!(
                tracks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
                wanted
            );
            assert!(tracks.iter().all(|t| t.cue.is_none() == (t.title == "disco")));
        }
    });
}

#[test]
fn a_gap_at_the_start_of_a_file_plays_at_the_start_of_the_song_of_that_file() {
    every_file_is_heard_whole(
        "TITLE \"Disco\"\r\nFILE \"01.wav\" WAVE\r\n  TRACK 01 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:20\r\nFILE \"02.wav\" WAVE\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:30\r\nFILE \"03.wav\" WAVE\r\n  TRACK 03 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:25\r\n",
        &[80, 90, 70],
    );
}
