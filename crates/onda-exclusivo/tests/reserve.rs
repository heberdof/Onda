//! The reservation of a sound card with the sound server of the session, proved on a private bus
//! with a make-believe sound server. Every test runs on a private main context it iterates itself,
//! on a card number far above any real one, under the environment barrier; the module is only ever
//! handed a connection to the private bus.

mod common;
mod reserve_support;

use glib::variant::ToVariant;
use onda_exclusivo::reserve::{self, Event, Outcome};
use reserve_support::{Answer, Bus, Fake, owner, request_name, until};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;

/// The barrier first; then the session bus address of the test binary points at a path that does
/// not exist, so that anything that asked for the session bus would find nothing.
fn ready() {
    common::barrier();
    static ADDRESS: Once = Once::new();
    ADDRESS.call_once(|| {
        let run = std::env::var("XDG_RUNTIME_DIR").unwrap();
        // Safety: every test of this binary passes through here first, and waits for this to end
        // before it starts a thread or reads the environment.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={run}/no-bus")) };
    });
}

/// Runs `body` with a private main context as the thread-default one, and a private bus.
fn scene(tag: &str, body: impl FnOnce(&glib::MainContext, &Bus)) {
    ready();
    let bus = Bus::start(tag);
    let context = glib::MainContext::new();
    context.with_thread_default(|| body(&context, &bus)).unwrap();
}

type Events = Rc<RefCell<Vec<Event>>>;

fn collector() -> (Events, impl Fn(Event) + 'static) {
    let events: Events = Rc::default();
    let sink = events.clone();
    (events, move |e| sink.borrow_mut().push(e))
}

fn ask(context: &glib::MainContext, from: &gio::DBusConnection, card: u32, priority: i32) -> bool {
    context
        .block_on(from.call_future(
            Some(&reserve::bus_name(card)),
            &reserve::object_path(card),
            "org.freedesktop.ReserveDevice1",
            "RequestRelease",
            Some(&(priority,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        ))
        .unwrap()
        .get::<(bool,)>()
        .unwrap()
        .0
}

#[test]
fn a_free_card_is_held() {
    scene("free", |context, bus| {
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let outcome = context.block_on(reserve::reserve(Some(&me), 4001, "Onda", 10, on_event));
        let Outcome::Held(held) = outcome else {
            panic!("not held: {outcome:?}")
        };
        assert!(held.is_held());
        assert_eq!(
            owner(&probe, held.name()),
            me.unique_name().map(|n| n.to_string())
        );
        assert_eq!(held.name(), "org.freedesktop.ReserveDevice1.Audio4001");
    });
}

#[test]
fn the_object_says_who_holds_the_card() {
    scene("props", |context, bus| {
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4002, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        let get = |property: &str| {
            context
                .block_on(probe.call_future(
                    Some(held.name()),
                    &reserve::object_path(4002),
                    "org.freedesktop.DBus.Properties",
                    "Get",
                    Some(&("org.freedesktop.ReserveDevice1", property).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                ))
                .unwrap()
                .get::<(glib::Variant,)>()
                .unwrap()
                .0
        };
        assert_eq!(get("Priority").get::<i32>(), Some(10));
        assert_eq!(get("ApplicationName").get::<String>().as_deref(), Some("Onda"));
        assert_eq!(
            get("ApplicationDeviceName").get::<String>().as_deref(),
            Some("hw:4002")
        );
    });
}

#[test]
fn the_sound_server_yields_and_onda_holds() {
    scene("yield", |context, bus| {
        let fake = Fake::start(bus, 4003, Answer::Yes);
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let outcome = context.block_on(reserve::reserve(Some(&me), 4003, "Onda", 10, on_event));
        let Outcome::Held(held) = outcome else {
            panic!("not held: {outcome:?}")
        };
        assert_eq!(*fake.asked.borrow(), vec![10], "asked once, with Onda's priority");
        assert_eq!(
            owner(&probe, held.name()),
            me.unique_name().map(|n| n.to_string())
        );
        assert_eq!(fake.retaken.get(), 0, "it does not fight for the card back");
    });
}

#[test]
fn a_holder_that_refuses_is_not_asked_again() {
    scene("refuse", |context, bus| {
        let fake = Fake::start(bus, 4004, Answer::No);
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let outcome = context.block_on(reserve::reserve(Some(&me), 4004, "Onda", 10, on_event));
        assert!(matches!(outcome, Outcome::Busy(_)), "{outcome:?}");
        assert_eq!(fake.asked.borrow().len(), 1, "it does not insist");
        let name = reserve::bus_name(4004);
        assert_eq!(
            owner(&probe, &name),
            fake.conn.unique_name().map(|n| n.to_string())
        );
        // nothing of ours is left on the bus: the object is gone, a new try starts clean
        fake.answer.set(Answer::Yes);
        let (_, on_event) = collector();
        let again = context.block_on(reserve::reserve(Some(&me), 4004, "Onda", 10, on_event));
        assert!(matches!(again, Outcome::Held(_)), "{again:?}");
    });
}

#[test]
fn a_holder_that_does_not_answer_counts_as_a_refusal() {
    scene("silence", |context, bus| {
        let fake = Fake::start(bus, 4005, Answer::Silence);
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let start = std::time::Instant::now();
        let outcome = context.block_on(reserve::reserve(Some(&me), 4005, "Onda", 10, on_event));
        assert!(matches!(outcome, Outcome::NoAnswer(_)), "{outcome:?}");
        assert!(
            start.elapsed() < reserve::ANSWER_TIMEOUT * 3,
            "it gave up in time"
        );
        assert_eq!(
            owner(&probe, &reserve::bus_name(4005)),
            fake.conn.unique_name().map(|n| n.to_string())
        );
    });
}

#[test]
fn while_playing_others_are_refused_and_when_idle_onda_lets_go() {
    scene("playing", |context, bus| {
        let (me, other, probe) = (bus.connect(), bus.connect(), bus.connect());
        let (events, on_event) = collector();
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4006, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        held.set_playing(true);
        assert!(
            !ask(context, &other, 4006, 100),
            "playing: no, even for a high priority"
        );
        assert!(held.is_held());
        assert_eq!(
            owner(&probe, held.name()),
            me.unique_name().map(|n| n.to_string())
        );
        assert!(events.borrow().is_empty());

        held.set_playing(false);
        assert!(ask(context, &other, 4006, 5), "idle: yes");
        assert!(until(context, || !events.borrow().is_empty()));
        assert_eq!(*events.borrow(), vec![Event::Released]);
        assert!(!held.is_held());
        assert_eq!(
            owner(&probe, held.name()),
            None,
            "the name is free for the asker to take"
        );
        assert_eq!(request_name(&other, held.name(), 4), 1);
    });
}

#[test]
fn the_caller_is_told_before_the_name_is_let_go_and_before_the_answer() {
    scene("order", |context, bus| {
        let (me, other, probe) = (bus.connect(), bus.connect(), bus.connect());
        let mine = me.unique_name().map(|n| n.to_string());
        // what the callback finds when it runs: who owns the name, and whether it is still held
        let seen: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        let on_event = {
            let (seen, probe) = (seen.clone(), probe.clone());
            move |event: Event| {
                assert_eq!(event, Event::Released);
                seen.borrow_mut().push(owner(&probe, &reserve::bus_name(4007)));
            }
        };
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4007, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        assert!(ask(context, &other, 4007, 5), "idle: yes");
        // the callback ran once, while the name was still Onda's: the card could still be closed in it
        assert_eq!(
            *seen.borrow(),
            vec![mine],
            "the name was Onda's inside the callback"
        );
        assert!(!held.is_held());
        assert_eq!(owner(&probe, held.name()), None, "and was let go of after it");
    });
}

#[test]
fn the_sound_server_takes_the_card_only_after_the_callback_returned() {
    scene("order2", |context, bus| {
        let (me, probe) = (bus.connect(), bus.connect());
        let server = Fake::start(bus, 4008, Answer::Yes);
        let taken_in_callback = Rc::new(std::cell::Cell::new(None));
        let done = Rc::new(std::cell::Cell::new(false));
        let on_event = {
            let (taken, done, probe, server) = (
                taken_in_callback.clone(),
                done.clone(),
                probe.clone(),
                server.conn.clone(),
            );
            move |_| {
                // inside the callback the fake server has not got the card: it still is Onda's
                taken.set(Some(
                    owner(&probe, &reserve::bus_name(4008)) != server.unique_name().map(|n| n.to_string()),
                ));
                done.set(true);
            }
        };
        // Onda asks the sound server for the card; it says yes and Onda holds it
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4008, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        assert_eq!(server.retaken.get(), 0);
        // the sound server asks for it back while Onda is idle
        let asked = context.block_on(server.conn.call_future(
            Some(&reserve::bus_name(4008)),
            &reserve::object_path(4008),
            "org.freedesktop.ReserveDevice1",
            "RequestRelease",
            Some(&(-20i32,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        ));
        assert_eq!(asked.unwrap().get::<(bool,)>(), Some((true,)));
        assert!(until(context, || done.get()));
        assert_eq!(
            taken_in_callback.get(),
            Some(true),
            "Onda still held the card in the callback"
        );
        assert!(!held.is_held());
        assert!(
            until(context, || server.retaken.get() == 1),
            "and took it right after"
        );
    });
}

#[test]
fn giving_the_card_back_lets_the_sound_server_take_it_again() {
    scene("giveback", |context, bus| {
        let fake = Fake::start(bus, 4007, Answer::Yes);
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4007, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        let name = held.name().to_owned();
        drop(held);
        assert!(
            until(context, || fake.retaken.get() == 1),
            "the server took it back"
        );
        assert_eq!(
            owner(&probe, &name),
            fake.conn.unique_name().map(|n| n.to_string())
        );

        // the same with an explicit release
        let (_, on_event) = collector();
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4007, "Onda", 10, on_event))
        else {
            panic!("not held the second time")
        };
        held.release();
        assert!(until(context, || fake.retaken.get() == 2));
    });
}

#[test]
fn losing_the_name_by_force_is_told() {
    scene("lost", |context, bus| {
        let (me, thief, probe) = (bus.connect(), bus.connect(), bus.connect());
        let (events, on_event) = collector();
        let Outcome::Held(held) = context.block_on(reserve::reserve(Some(&me), 4008, "Onda", 10, on_event))
        else {
            panic!("not held")
        };
        held.set_playing(true); // even while playing, a forced takeover cannot be refused
        assert_eq!(request_name(&thief, held.name(), 2 | 4), 1, "replaced");
        assert!(until(context, || !events.borrow().is_empty()));
        assert_eq!(*events.borrow(), vec![Event::Lost]);
        assert!(!held.is_held());
        assert_eq!(
            owner(&probe, held.name()),
            thief.unique_name().map(|n| n.to_string())
        );
        drop(held); // gives nothing back that is not ours
        assert_eq!(
            owner(&probe, &reserve::bus_name(4008)),
            thief.unique_name().map(|n| n.to_string())
        );
    });
}

#[test]
fn without_a_bus_there_is_no_reservation_and_no_error() {
    ready();
    let context = glib::MainContext::new();
    let outcome = context
        .with_thread_default(|| context.block_on(reserve::reserve(None, 4009, "Onda", 10, |_| {})))
        .unwrap();
    assert!(matches!(outcome, Outcome::NoBus), "{outcome:?}");
}

/// The barrier holds for the bus too: in a child process given the environment of the barrier
/// (and a session bus address that leads nowhere), asking for the session bus fails with "could
/// not connect". This is the only place any code of this crate asks for the session bus.
#[test]
fn the_barrier_leaves_no_session_bus() {
    const MARK: &str = "ONDA_RESERVE_NO_SESSION_BUS";
    if let Ok(address) = std::env::var(MARK) {
        // in the child: its environment was given whole by the parent
        assert!(address.starts_with("unix:path="));
        let result = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>);
        match result {
            Err(e) => println!("\nNO-SESSION-BUS {e}"),
            Ok(_) => println!("\nCONNECTED-TO-A-SESSION-BUS"),
        }
        return;
    }
    ready();
    assert!(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            .is_some_and(|a| a.to_string_lossy().ends_with("/no-bus"))
    );
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.env_clear();
    for key in [
        "PULSE_SERVER",
        "PIPEWIRE_REMOTE",
        "ALSA_CONFIG_PATH",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "GST_REGISTRY",
        "LANG",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        child.env(key, std::env::var(key).unwrap());
    }
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap();
    let out = child
        .env(MARK, address)
        .args([
            "--exact",
            "the_barrier_leaves_no_session_bus",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        !text.contains("CONNECTED-TO-A-SESSION-BUS"),
        "THE BARRIER DOES NOT HOLD FOR THE BUS: stop and report. {text}"
    );
    let line = text
        .lines()
        .find(|l| l.starts_with("NO-SESSION-BUS"))
        .unwrap_or_else(|| {
            panic!(
                "the child said nothing: {text} {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
    assert!(line.to_lowercase().contains("could not connect"), "{line}");
}

/// A server that is slow lets go after the time it had to answer: the card is had all the same.
#[test]
fn a_holder_that_lets_go_late_still_gives_the_card() {
    scene("late", |context, bus| {
        let fake = std::rc::Rc::new(Fake::start(bus, 4010, Answer::Silence));
        let me = bus.connect();
        let late = fake.clone();
        context.spawn_local(async move {
            glib::timeout_future(reserve::ANSWER_TIMEOUT + std::time::Duration::from_millis(300)).await;
            late.let_go_late(4010);
        });
        let (_, on_event) = collector();
        let outcome = context.block_on(reserve::reserve(Some(&me), 4010, "Onda", 10, on_event));
        assert!(matches!(outcome, Outcome::Held(_)), "{outcome:?}");
    });
}

/// What is told of an ask that failed: who had the card, what it answered, and how long that took.
#[test]
fn an_ask_that_fails_says_who_had_the_card_and_what_it_answered() {
    scene("told", |context, bus| {
        let fake = Fake::start(bus, 4011, Answer::No);
        let me = bus.connect();
        let holder = fake.conn.unique_name().unwrap().to_string();
        let ask = || {
            let (_, on_event) = collector();
            context.block_on(reserve::reserve(Some(&me), 4011, "Onda", 10, on_event))
        };
        let Outcome::Busy(said) = ask() else { panic!() };
        fake.answer.set(Answer::Silence);
        let Outcome::NoAnswer(silent) = ask() else {
            panic!()
        };
        let process = format!("process {}", std::process::id());
        for (said, answer) in [(&said, "it answered no"), (&silent, "it did not answer")] {
            for part in [&reserve::bus_name(4011), &holder, &process, answer, " ms"] {
                assert!(said.contains(part), "{part:?} in {said:?}");
            }
        }
    });
}

/// An ask nobody waits for any more leaves nothing behind: not the line for the name, not the object.
#[test]
fn an_ask_given_up_leaves_the_line() {
    scene("given-up", |context, bus| {
        let fake = Fake::start(bus, 4012, Answer::Silence);
        let (me, probe) = (bus.connect(), bus.connect());
        let (_, on_event) = collector();
        let mine = me.clone();
        let first = context.spawn_local(async move {
            reserve::reserve(Some(&mine), 4012, "Onda", 10, on_event).await;
        });
        let start = std::time::Instant::now();
        while fake.asked.borrow().is_empty() {
            assert!(start.elapsed().as_secs() < 5, "the server was never asked");
            context.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        first.abort();
        drop(first); // the ask itself goes with the last handle to it
        while context.iteration(false) {}
        fake.let_go_late(4012);
        assert_eq!(
            owner(&probe, &reserve::bus_name(4012)),
            fake.conn.unique_name().map(|n| n.to_string()),
            "the server takes the card back: nobody is in line"
        );
        fake.answer.set(Answer::Yes);
        let (_, on_event) = collector();
        let again = context.block_on(reserve::reserve(Some(&me), 4012, "Onda", 10, on_event));
        assert!(matches!(again, Outcome::Held(_)), "{again:?}");
    });
}
