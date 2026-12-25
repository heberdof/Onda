//! The place of a track right after a seek, in the shared mode: the pipeline cannot answer for a
//! moment after a flushing seek, and until it does the place asked for is the position. A private
//! bus, no sound device.

mod common;

use common::*;
use glib::variant::ToVariant;
use koema_onda::{
    mpris::{self, Hooks, Service},
    player::Player,
    track::Track,
};

/// A player with one six-minute-ish track of silence, on a private bus, and a way to call it.
fn with_player(
    name: &str,
    check: impl FnOnce(&glib::MainContext, &Player, &dyn Fn(&str, glib::Variant) -> glib::Variant),
) {
    setup();
    let bus = Bus::start(name);
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let (sink, _) = sink();
            let player = Player::new(sink).unwrap();
            let dir = temp();
            let path = path_in(&dir, "a.wav");
            write_wav(&path, 8000, &vec![700; 8000 * 300]);
            let mut track = Track::from_path(&path);
            track.duration = Some(300_000_000_000);
            track.read = true;
            player.append(vec![track]);
            let hooks = Hooks {
                raise: Box::new(|| {}),
                quit: Box::new(|| {}),
                open: Box::new(|_| {}),
            };
            let _service = Service::start(&bus.connect(), &player, hooks).unwrap();
            let client = bus.connect();
            let call = |method: &str, args: glib::Variant| {
                let ask = |interface: &str, method: &str, args: glib::Variant| {
                    context
                        .block_on(client.call_future(
                            Some(mpris::BUS_NAME),
                            mpris::PATH,
                            interface,
                            method,
                            Some(&args),
                            None,
                            gio::DBusCallFlags::NONE,
                            3000,
                        ))
                        .expect("answered")
                };
                if method == "Position" {
                    let reply = ask(mpris::PROPERTIES, "Get", (mpris::PLAYER, "Position").to_variant());
                    reply.child_value(0).as_variant().unwrap()
                } else {
                    ask(mpris::PLAYER, method, args)
                }
            };
            player.play_index(0);
            wait(&context, 20, "it plays", || {
                pump(&context, 20);
                player.position().is_some_and(|p| p > 100_000_000)
            });
            check(&context, &player, &call);
            player.stop();
        })
        .unwrap();
}

#[test]
fn two_relative_seeks_in_a_row_land_where_their_sum_says() {
    with_player("seek-sum", |_, player, call| {
        for round in 0..24 {
            call("Seek", (10_000_000i64,).to_variant());
            let first = player.position().unwrap();
            call("Seek", (20_000_000i64,).to_variant());
            let second = player.position().unwrap();
            assert!(
                second >= first + 19_000_000_000 && second < first + 22_000_000_000,
                "round {round}: 10 s then 20 s more: {first} then {second}"
            );
            player.seek(1_000_000_000);
        }
    });
}

#[test]
fn the_position_right_after_a_seek_is_the_place_asked_for() {
    with_player("seek-position", |_, player, call| {
        for _ in 0..24 {
            player.seek(90_000_000_000);
            let at = player
                .position()
                .expect("a place, never none, right after a seek");
            assert!(at >= 90_000_000_000 && at < 92_000_000_000, "{at}");
            let property = call("Position", ().to_variant());
            let micros: i64 = property.get().unwrap();
            assert!(micros >= 90_000_000, "the property says {micros}");
            player.seek(5_000_000_000);
        }
    });
}

#[test]
fn skipping_twice_in_a_row_moves_twice() {
    with_player("seek-skip", |_, player, _| {
        for round in 0..24 {
            player.seek(100_000_000_000);
            player.skip(10);
            player.skip(10);
            let at = player.position().unwrap();
            assert!(
                at >= 120_000_000_000 && at < 122_000_000_000,
                "round {round}: 100 s and 10 s twice is 120 s: {at}"
            );
        }
    });
}

#[test]
fn what_was_asked_does_not_outlive_the_track_or_a_stop() {
    with_player("seek-stale", |context, player, _| {
        player.seek(200_000_000_000);
        player.stop();
        assert_eq!(player.position(), None, "stopped has no place");
        player.play_index(0);
        wait(context, 20, "it plays again", || {
            pump(context, 20);
            player.position().is_some_and(|p| p > 100_000_000)
        });
        let at = player.position().unwrap();
        assert!(
            at < 10_000_000_000,
            "the track starts over, not from the old ask: {at}"
        );
    });
}
