//! MPRIS, against a private bus: what a desktop's media widget and the media keys ask of a player.

mod common;

use std::{cell::RefCell, rc::Rc};

use common::*;
use glib::{Variant, VariantDict, variant::ToVariant};
use koema_onda::{
    mpris::{self, Hooks, Service},
    player::{Player, State},
    track::Track,
};

struct World {
    context: glib::MainContext,
    player: Player,
    client: gio::DBusConnection,
    _service: Service,
    _bus: Bus,
    _dir: tempfile::TempDir,
    opened: Rc<RefCell<Vec<std::path::PathBuf>>>,
    raised: Rc<RefCell<u32>>,
}

fn world(tracks: usize) -> World {
    setup();
    let bus = Bus::start("mpris");
    let context = glib::MainContext::new();
    let dir = temp();
    let (sink, _capture) = sink();
    let (player, service, client, opened, raised) = context
        .with_thread_default(|| {
            let player = Player::new(sink).unwrap();
            let mut list = Vec::new();
            for n in 0..tracks {
                let path = path_in(&dir, &format!("t{n}.wav"));
                make_tone(&path, FORMATS[1], 6.0, 330, "");
                let mut track = Track::from_path(&path);
                track.title = format!("Faixa {n}");
                track.artist = "Marina Calado".into();
                track.album = "Maré Mansa".into();
                track.duration = Some(6_000_000_000);
                if n == 0 {
                    let cover = path_in(&dir, "capa.png");
                    std::fs::write(&cover, b"\x89PNG....").unwrap();
                    track.cover = Some(cover);
                }
                list.push(track);
            }
            player.append(list);
            let opened = Rc::new(RefCell::new(Vec::new()));
            let raised = Rc::new(RefCell::new(0));
            let (o, r) = (opened.clone(), raised.clone());
            let hooks = Hooks {
                raise: Box::new(move || *r.borrow_mut() += 1),
                quit: Box::new(|| {}),
                open: Box::new(move |p| o.borrow_mut().push(p)),
            };
            let service = Service::start(&bus.connect(), &player, hooks).unwrap();
            (player, service, bus.connect(), opened, raised)
        })
        .unwrap();
    World {
        context,
        player,
        client,
        _service: service,
        _bus: bus,
        _dir: dir,
        opened,
        raised,
    }
}

impl World {
    fn call(&self, interface: &str, method: &str, args: Option<Variant>) -> Result<Variant, glib::Error> {
        self.context.block_on(self.client.call_future(
            Some(mpris::BUS_NAME),
            mpris::PATH,
            interface,
            method,
            args.as_ref(),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        ))
    }

    fn get_all(&self, interface: &str) -> VariantDict {
        let reply = self
            .call(mpris::PROPERTIES, "GetAll", Some((interface,).to_variant()))
            .unwrap();
        VariantDict::new(Some(&reply.child_value(0)))
    }

    fn command(&self, method: &str) {
        self.call(mpris::PLAYER, method, None)
            .unwrap_or_else(|e| panic!("{method}: {e}"));
    }
}

#[test]
fn the_player_is_found_the_way_a_media_widget_finds_one_and_says_what_it_is() {
    let w = world(2);
    w.context
        .with_thread_default(|| {
            let names = w
                .context
                .block_on(w.client.call_future(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "ListNames",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                ))
                .unwrap();
            let (names,) = names.get::<(Vec<String>,)>().unwrap();
            assert!(names.iter().any(|n| n == mpris::BUS_NAME), "{names:?}");
            let root = w.get_all(mpris::ROOT);
            assert_eq!(root.lookup::<String>("Identity").unwrap().unwrap(), "Onda");
            assert_eq!(
                root.lookup::<String>("DesktopEntry").unwrap().unwrap(),
                "org.koema.Onda"
            );
            assert_eq!(root.lookup::<bool>("CanRaise").unwrap(), Some(true));
            assert_eq!(root.lookup::<bool>("HasTrackList").unwrap(), Some(false));
            w.call(mpris::ROOT, "Raise", None).unwrap();
            assert_eq!(*w.raised.borrow(), 1);
        })
        .unwrap();
}

#[test]
fn the_metadata_carries_what_a_media_widget_shows_with_a_cover_that_is_a_file_address() {
    let w = world(2);
    w.context
        .with_thread_default(|| {
            let all = w.get_all(mpris::PLAYER);
            assert_eq!(
                all.lookup::<String>("PlaybackStatus").unwrap().unwrap(),
                "Stopped"
            );
            for flag in ["CanControl", "CanPlay", "CanGoNext", "CanGoPrevious"] {
                assert_eq!(all.lookup::<bool>(flag).unwrap(), Some(true), "{flag}");
            }
            let meta = all
                .lookup_value("Metadata", Some(glib::VariantTy::VARDICT))
                .unwrap();
            assert!(meta.n_children() > 0, "has metadata");
            let meta = VariantDict::new(Some(&meta));
            assert_eq!(meta.lookup::<String>("xesam:title").unwrap().unwrap(), "Faixa 0");
            assert_eq!(
                meta.lookup::<Vec<String>>("xesam:artist").unwrap().unwrap(),
                ["Marina Calado"]
            );
            assert_eq!(
                meta.lookup::<String>("xesam:album").unwrap().unwrap(),
                "Maré Mansa"
            );
            assert_eq!(meta.lookup::<i64>("mpris:length").unwrap().unwrap(), 6_000_000);
            let id = meta.lookup_value("mpris:trackid", None).unwrap();
            assert_eq!(id.type_().as_str(), "o");
            let art = meta.lookup::<String>("mpris:artUrl").unwrap().unwrap();
            assert!(art.starts_with("file://"));
            let (path, _) = glib::filename_from_uri(&art).unwrap();
            assert!(path.is_file(), "the address leads to a file");
        })
        .unwrap();
}

/// What a client of the bus hears: the changes of properties that the player announces.
fn listen(w: &World) -> Rc<RefCell<Vec<(String, VariantDict)>>> {
    let heard: Rc<RefCell<Vec<(String, VariantDict)>>> = Rc::default();
    let into = heard.clone();
    let subscription = w.client.subscribe_to_signal(
        Some(mpris::BUS_NAME),
        Some(mpris::PROPERTIES),
        Some("PropertiesChanged"),
        Some(mpris::PATH),
        None,
        gio::DBusSignalFlags::NONE,
        move |signal| {
            let interface = signal.parameters.child_value(0).str().unwrap().to_owned();
            into.borrow_mut().push((
                interface,
                VariantDict::new(Some(&signal.parameters.child_value(1))),
            ));
        },
    );
    std::mem::forget(subscription);
    heard
}

fn heard_status(heard: &Rc<RefCell<Vec<(String, VariantDict)>>>, status: &str) -> bool {
    heard
        .borrow()
        .iter()
        .any(|(_, dict)| dict.lookup::<String>("PlaybackStatus").ok().flatten().as_deref() == Some(status))
}

#[test]
fn the_media_keys_obey_and_the_bus_is_told_of_each_change() {
    let w = world(3);
    w.context
        .with_thread_default(|| {
            let heard = listen(&w);
            // what a media widget presses: Play, Pause, Next, Previous, Stop
            w.command("Play");
            assert_eq!(w.player.state(), State::Playing);
            wait(&w.context, 10, "Playing announced", || {
                heard_status(&heard, "Playing")
            });
            w.command("Pause");
            assert_eq!(w.player.state(), State::Paused);
            wait(&w.context, 10, "Paused announced", || {
                heard_status(&heard, "Paused")
            });
            w.command("PlayPause");
            assert_eq!(w.player.state(), State::Playing);
            w.command("Next");
            assert_eq!(w.player.current(), Some(1));
            wait(&w.context, 10, "the new track announced", || {
                heard.borrow().iter().any(|(_, d)| {
                    d.lookup_value("Metadata", None).is_some_and(|m| {
                        VariantDict::new(Some(&m))
                            .lookup::<String>("xesam:title")
                            .ok()
                            .flatten()
                            .as_deref()
                            == Some("Faixa 1")
                    })
                })
            });
            w.command("Previous");
            assert_eq!(w.player.current(), Some(0), "near the start, Previous goes back");
            w.command("Stop");
            assert_eq!(w.player.state(), State::Stopped);
            wait(&w.context, 10, "Stopped announced", || {
                heard_status(&heard, "Stopped")
            });
            // what no key may do is an error, not a crash
            assert!(w.call(mpris::PLAYER, "Nonsense", None).is_err());
            assert!(
                w.call(
                    mpris::PLAYER,
                    "OpenUri",
                    Some(("https://example.org/x.mp3",).to_variant())
                )
                .is_err()
            );
        })
        .unwrap();
}

#[test]
fn seeking_volume_position_and_opening_work_and_seeked_is_sent() {
    let w = world(1);
    w.context
        .with_thread_default(|| {
            let seeked: Rc<RefCell<Vec<i64>>> = Rc::default();
            let into = seeked.clone();
            let _sub = w.client.subscribe_to_signal(
                Some(mpris::BUS_NAME),
                Some(mpris::PLAYER),
                Some("Seeked"),
                Some(mpris::PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |s| {
                    into.borrow_mut()
                        .push(s.parameters.child_value(0).get::<i64>().unwrap())
                },
            );
            w.command("Play");
            wait(&w.context, 10, "playing", || {
                w.player.position().is_some_and(|p| p > 200_000_000)
            });
            // Seek is relative, in microseconds
            let before = w.player.position().unwrap() as i64 / 1000;
            w.call(mpris::PLAYER, "Seek", Some((2_000_000i64,).to_variant()))
                .unwrap();
            wait(&w.context, 10, "Seeked", || !seeked.borrow().is_empty());
            let at = seeked.borrow()[0];
            assert!(
                (at - (before + 2_000_000)).abs() < 600_000,
                "seeked to {at}, from {before}"
            );
            // SetPosition is absolute, and only for the track that plays
            let id = w
                .get_all(mpris::PLAYER)
                .lookup_value("Metadata", None)
                .map(|m| {
                    VariantDict::new(Some(&m))
                        .lookup_value("mpris:trackid", None)
                        .unwrap()
                })
                .unwrap();
            let id = id.str().unwrap().to_owned();
            let path = glib::variant::ObjectPath::try_from(id.clone()).unwrap();
            w.call(
                mpris::PLAYER,
                "SetPosition",
                Some((path, 4_000_000i64).to_variant()),
            )
            .unwrap();
            wait(&w.context, 10, "SetPosition", || {
                w.player.position().is_some_and(|p| p >= 4_000_000_000)
            });
            let other = glib::variant::ObjectPath::try_from("/org/koema/Onda/track/999".to_owned()).unwrap();
            w.call(
                mpris::PLAYER,
                "SetPosition",
                Some((other, 1_000_000i64).to_variant()),
            )
            .unwrap();
            assert!(
                w.player.position().unwrap() >= 3_900_000_000,
                "another track's position is ignored"
            );
            // the position is read as it is
            let position = w
                .call(
                    mpris::PROPERTIES,
                    "Get",
                    Some((mpris::PLAYER, "Position").to_variant()),
                )
                .unwrap();
            let (value,) = position.get::<(Variant,)>().unwrap();
            assert!(value.get::<i64>().unwrap() >= 3_900_000);
            // the volume is the program's own and is set through the bus
            w.call(
                mpris::PROPERTIES,
                "Set",
                Some(Variant::tuple_from_iter([
                    mpris::PLAYER.to_variant(),
                    "Volume".to_variant(),
                    Variant::from_variant(&0.3f64.to_variant()),
                ])),
            )
            .unwrap();
            assert!(
                (w.player.volume() - 0.3).abs() < 1e-6,
                "volume {}",
                w.player.volume()
            );
            // a file address opens; the player's own file
            w.call(
                mpris::PLAYER,
                "OpenUri",
                Some(("file:///music/maria.flac",).to_variant()),
            )
            .unwrap();
            assert_eq!(
                w.opened.borrow().as_slice(),
                [std::path::PathBuf::from("/music/maria.flac")]
            );
            // the player's own seeking is told too
            seeked.borrow_mut().clear();
            w.player.seek(1_000_000_000);
            wait(&w.context, 10, "Seeked by the player", || {
                !seeked.borrow().is_empty()
            });
            assert_eq!(seeked.borrow()[0], 1_000_000);
        })
        .unwrap();
}

#[test]
fn with_nothing_queued_the_player_has_no_metadata_and_cannot_play() {
    let w = world(0);
    w.context
        .with_thread_default(|| {
            let all = w.get_all(mpris::PLAYER);
            assert_eq!(all.lookup::<bool>("CanPlay").unwrap(), Some(false));
            assert_eq!(all.lookup_value("Metadata", None).unwrap().n_children(), 0);
        })
        .unwrap();
}

#[test]
fn a_video_is_on_the_bus_like_music_with_its_title_its_length_its_position_and_the_commands() {
    let w = world(1);
    w.context
        .with_thread_default(|| {
            let dir = temp();
            let path = path_in(&dir, "filme.webm");
            let format = if try_make_video(&path, VIDEO_FORMATS[1], 8.0, true).is_ok() {
                VIDEO_FORMATS[1]
            } else {
                VIDEO_FORMATS[0]
            };
            let path = path_in(&dir, &format!("filme.{}", format.extension));
            make_video(&path, format, 8.0, true);
            let mut track = Track::from_path(&path);
            koema_onda::probe::fill(&mut track, dir.path());
            assert!(track.video && track.problem.is_none(), "{track:?}");
            track.title = "Barco de Papel".into();
            w.player.append(vec![track]);
            w.player.play_index(1);
            wait(&w.context, 15, "the video plays", || {
                w.player.position().is_some_and(|p| p > 300_000_000)
            });
            let all = w.get_all(mpris::PLAYER);
            assert_eq!(
                all.lookup::<String>("PlaybackStatus").unwrap().unwrap(),
                "Playing"
            );
            let meta = VariantDict::new(Some(&all.lookup_value("Metadata", None).unwrap()));
            assert_eq!(
                meta.lookup::<String>("xesam:title").unwrap().unwrap(),
                "Barco de Papel"
            );
            let length = meta.lookup::<i64>("mpris:length").unwrap().unwrap();
            assert!((7_000_000..9_000_000).contains(&length), "its length: {length}");
            assert!(
                meta.lookup::<String>("xesam:url")
                    .unwrap()
                    .unwrap()
                    .ends_with(&format!(".{}", format.extension))
            );
            assert_eq!(all.lookup::<bool>("CanSeek").unwrap(), Some(true));
            // the position is read as it is
            let position = w
                .call(
                    mpris::PROPERTIES,
                    "Get",
                    Some((mpris::PLAYER, "Position").to_variant()),
                )
                .unwrap();
            let (value,) = position.get::<(Variant,)>().unwrap();
            assert!(value.get::<i64>().unwrap() >= 300_000, "the position runs");
            // the commands: Pause, Play, Seek, Next and Previous
            w.command("Pause");
            assert_eq!(w.player.state(), State::Paused);
            w.command("Play");
            assert_eq!(w.player.state(), State::Playing);
            let before = w.player.position().unwrap() as i64 / 1000;
            w.call(mpris::PLAYER, "Seek", Some((3_000_000i64,).to_variant()))
                .unwrap();
            wait(&w.context, 10, "the seek lands", || {
                w.player
                    .position()
                    .is_some_and(|p| p as i64 / 1000 >= before + 2_500_000)
            });
            w.command("Previous");
            assert_eq!(
                w.player.current(),
                Some(1),
                "late in the video, Previous starts it again"
            );
            w.command("Previous");
            assert_eq!(
                w.player.current(),
                Some(0),
                "near its start, Previous goes to the music before it"
            );
            w.command("Next");
            assert_eq!(w.player.current(), Some(1), "and Next to the video again");
            w.command("Stop");
            assert_eq!(w.player.state(), State::Stopped);
        })
        .unwrap();
}

#[test]
fn the_repeat_and_the_shuffle_are_read_written_and_announced_on_the_bus() {
    use koema_onda::player::Repeat;
    let w = world(3);
    w.context
        .with_thread_default(|| {
            let heard = listen(&w);
            let all = w.get_all(mpris::PLAYER);
            assert_eq!(all.lookup::<String>("LoopStatus").unwrap().unwrap(), "None");
            assert_eq!(all.lookup::<bool>("Shuffle").unwrap(), Some(false));
            let set = |name: &str, value: Variant| {
                w.call(
                    mpris::PROPERTIES,
                    "Set",
                    Some((mpris::PLAYER, name, value).to_variant()),
                )
            };
            for (word, repeat) in [
                ("Playlist", Repeat::Queue),
                ("Track", Repeat::Track),
                ("None", Repeat::Off),
            ] {
                set("LoopStatus", word.to_variant()).unwrap();
                assert_eq!(w.player.repeat(), repeat);
                assert_eq!(
                    w.get_all(mpris::PLAYER)
                        .lookup::<String>("LoopStatus")
                        .unwrap()
                        .unwrap(),
                    word
                );
            }
            assert!(
                set("LoopStatus", "Sideways".to_variant()).is_err(),
                "a word that is not one is refused"
            );
            set("Shuffle", true.to_variant()).unwrap();
            assert!(w.player.shuffle());
            assert_eq!(
                w.get_all(mpris::PLAYER).lookup::<bool>("Shuffle").unwrap(),
                Some(true)
            );
            // the person's own click is announced too
            heard.borrow_mut().clear();
            w.player.set_repeat(Repeat::Track);
            w.player.set_shuffle(false);
            wait(&w.context, 5, "the bus is told", || {
                let heard = heard.borrow();
                heard
                    .iter()
                    .any(|(_, d)| d.lookup::<String>("LoopStatus").ok().flatten().as_deref() == Some("Track"))
                    && heard
                        .iter()
                        .any(|(_, d)| d.lookup::<bool>("Shuffle").ok().flatten() == Some(false))
            });
        })
        .unwrap();
}
