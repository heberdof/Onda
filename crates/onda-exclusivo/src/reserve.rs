//! Reserving a sound card with the sound server of the session, over the small protocol the
//! session bus offers for that (`org.freedesktop.ReserveDevice1`), so that the exclusive mode can
//! open the card and later give it back.
//!
//! The protocol, as this module speaks it. The card number `N` gives the bus name
//! `org.freedesktop.ReserveDevice1.Audio<N>` and the object `/org/freedesktop/ReserveDevice1/Audio<N>`,
//! which has the interface `org.freedesktop.ReserveDevice1`: the method `RequestRelease(priority)`
//! (answers whether the holder lets go of the card), and the read-only properties `Priority`,
//! `ApplicationName` and `ApplicationDeviceName`. Whoever holds the card owns the name; whoever
//! wants it asks the owner to release it and, on a yes, takes the name over.
//!
//! Onda gets in line for the name **before** it asks. A sound server (WirePlumber) takes a name that
//! was let go of back at once when nobody is in line: it would then hold a card it has just closed, and
//! would name it anew (`….2`), which makes the system lose its default output.
//!
//! [`reserve`] does the asking; the [`Reservation`] it returns holds the card and answers the
//! asks of others. The module never connects to a bus: it is handed a connection (or none) and
//! uses only that one.
//!
//! # Where things arrive
//!
//! Everything this module receives or says back (the answers to the asks of others, the signal
//! that the name was taken, the [`Event`] callback, the end of the awaited steps of [`reserve`])
//! runs on the **thread-default main context of the caller at the time [`reserve`] is first
//! polled**, and nothing runs unless that context is iterated. The caller of [`reserve`] must
//! therefore keep iterating it, and a test iterates a private one (never the global one). The
//! types here are not `Send`.
//!
//! No step blocks the thread for long: a holder that neither answers within [`ANSWER_TIMEOUT`] nor
//! lets go of the name within as long again counts as a refusal, reported as [`Outcome::NoAnswer`].
//! Giving the ask up (dropping the future of [`reserve`]) leaves the line. Only dropping a [`Reservation`] makes a
//! short synchronous call, to give the name back at once.

use glib::variant::ToVariant;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a holder has to answer a request to release, and then to let go of the name.
pub const ANSWER_TIMEOUT: Duration = Duration::from_millis(1500);

const BASE_NAME: &str = "org.freedesktop.ReserveDevice1";
const INTERFACE_XML: &str = r#"<node><interface name="org.freedesktop.ReserveDevice1">
  <method name="RequestRelease"><arg type="i" name="priority" direction="in"/><arg type="b" name="result" direction="out"/></method>
  <property name="Priority" type="i" access="read"/>
  <property name="ApplicationName" type="s" access="read"/>
  <property name="ApplicationDeviceName" type="s" access="read"/>
</interface></node>"#;

// Flags of `RequestName` and its replies, from the specification of the bus.
const ALLOW_REPLACEMENT: u32 = 1;
const PRIMARY_OWNER: u32 = 1;
const IN_QUEUE: u32 = 2;
const ALREADY_OWNER: u32 = 4;

/// The bus name for the ALSA card `card`.
pub fn bus_name(card: u32) -> String {
    format!("{BASE_NAME}.Audio{card}")
}

/// The object path for the ALSA card `card`.
pub fn object_path(card: u32) -> String {
    format!("/org/freedesktop/ReserveDevice1/Audio{card}")
}

/// What [`reserve`] found.
#[derive(Debug)]
pub enum Outcome {
    /// The card is Onda's until the value is dropped, released, or an [`Event`] says otherwise.
    Held(Reservation),
    /// The holder refused to let go of the card (or is not a holder this protocol can ask). The text,
    /// for a log, says who it is, what it answered, and how long that took.
    Busy(String),
    /// The holder did not answer, or did not let go of the name after saying yes, in time. It
    /// counts as a refusal. The text is as in [`Outcome::Busy`].
    NoAnswer(String),
    /// The caller has no bus: no reservation was made, which is not an error.
    NoBus,
    /// The bus failed in another way (the text says how); no reservation was made.
    Failed(String),
}

/// What happens to a held card without the caller asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Another program asked for the card while Onda was idle: Onda is about to say yes and let
    /// go. The callback runs first, before the name is let go of and before the answer, so that
    /// the caller can close the device in it. The reservation no longer holds anything.
    Released,
    /// The name was taken away by force: the card is not Onda's any more.
    Lost,
}

struct State {
    playing: Cell<bool>,
    held: Cell<bool>,
    acquired: Cell<bool>,
    since: Cell<Instant>,
}

/// The card, held through the sound server's protocol. Dropping it gives the name back, so that
/// the sound server can take the card again.
pub struct Reservation {
    bus: gio::DBusConnection,
    name: String,
    state: Rc<State>,
    registration: Option<gio::RegistrationId>,
    _signals: Vec<gio::SignalSubscription>,
}

impl std::fmt::Debug for Reservation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Reservation({}, held: {})", self.name, self.state.held.get())
    }
}

impl Reservation {
    /// Tells the module whether Onda is playing: while it is, asks of others are refused; while
    /// it is not, they are accepted and Onda lets go (an [`Event::Released`] follows).
    pub fn set_playing(&self, playing: bool) {
        self.state.playing.set(playing);
    }

    /// Whether the name is still Onda's.
    pub fn is_held(&self) -> bool {
        self.state.held.get()
    }

    /// How long ago the card became Onda's.
    pub fn held_for(&self) -> Duration {
        self.state.since.get().elapsed()
    }

    /// The bus name this reservation holds.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Gives the card back now (the same as dropping the value).
    pub fn release(self) {}
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.state.held.set(false);
        // held or not: Onda may be in line for the name, and must not get it later
        let _ = release_name_sync(&self.bus, &self.name);
        if let Some(id) = self.registration.take() {
            let _ = self.bus.unregister_object(id);
        }
    }
}

fn release_name_sync(bus: &gio::DBusConnection, name: &str) -> Result<glib::Variant, glib::Error> {
    bus.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReleaseName",
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        1000,
        None::<&gio::Cancellable>,
    )
}

async fn request_name(bus: &gio::DBusConnection, name: &str, flags: u32) -> Result<u32, glib::Error> {
    let reply = bus
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(name, flags).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            ANSWER_TIMEOUT.as_millis() as i32,
        )
        .await?;
    Ok(reply.get::<(u32,)>().map_or(0, |r| r.0))
}

/// Reserves the ALSA card `card` on `bus` for `application` (the name other programs are shown)
/// at `priority`, asking the current holder to let go if there is one.
///
/// `bus` is a connection to a message bus handed in by the caller, or `None` when there is no bus
/// ([`Outcome::NoBus`]). `on_event` is called on the context described in the module's
/// documentation. Priorities are only ever compared by others: Onda answers an ask with yes when
/// it is idle and no when it is playing, whatever the priority asked.
pub async fn reserve(
    bus: Option<&gio::DBusConnection>,
    card: u32,
    application: &str,
    priority: i32,
    on_event: impl Fn(Event) + 'static,
) -> Outcome {
    let Some(bus) = bus.cloned() else {
        return Outcome::NoBus;
    };
    let name = bus_name(card);
    let path = object_path(card);
    let state = Rc::new(State {
        playing: Cell::new(false),
        held: Cell::new(false),
        acquired: Cell::new(false),
        since: Cell::new(Instant::now()),
    });
    let on_event: Rc<dyn Fn(Event)> = Rc::new(on_event);
    let context = glib::MainContext::ref_thread_default();

    let info = gio::DBusNodeInfo::for_xml(INTERFACE_XML).expect("the interface text is valid");
    let interface = info.lookup_interface(BASE_NAME).expect("the interface is there");
    let application = application.to_owned();
    let device = format!("hw:{card}");
    let registration = {
        let (state, name, bus2, on_event, context) = (
            state.clone(),
            name.clone(),
            bus.clone(),
            on_event.clone(),
            context.clone(),
        );
        bus.register_object(&path, &interface)
            .method_call(move |_, _, _, _, method, params, invocation| {
                if method != "RequestRelease" {
                    return invocation.return_error(gio::IOErrorEnum::NotSupported, "no such method");
                }
                let _ = params; // the asker's priority does not change the answer
                if state.playing.get() || !state.held.get() {
                    return invocation.return_value(Some(&(false,).to_variant()));
                }
                // the caller is told first, synchronously, so that it can close the device; only then
                // the name is let go of, and then the answer is yes: the asker takes it over on the yes
                state.held.set(false);
                on_event(Event::Released);
                let (name, bus) = (name.clone(), bus2.clone());
                context.spawn_local(async move {
                    let released = bus
                        .call_future(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            "org.freedesktop.DBus",
                            "ReleaseName",
                            Some(&(name.as_str(),).to_variant()),
                            None,
                            gio::DBusCallFlags::NONE,
                            ANSWER_TIMEOUT.as_millis() as i32,
                        )
                        .await
                        .is_ok();
                    invocation.return_value(Some(&(released,).to_variant()));
                });
            })
            .property(move |_, _, _, _, property| match property {
                "Priority" => priority.to_variant(),
                "ApplicationName" => application.to_variant(),
                _ => device.to_variant(), // ApplicationDeviceName
            })
            .build()
    };
    let registration = match registration {
        Ok(id) => id,
        Err(e) => return Outcome::Failed(e.to_string()),
    };

    let mut signals = Vec::new();
    {
        let (lost_state, on_event) = (state.clone(), on_event.clone());
        signals.push(bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameLost"),
            Some("/org/freedesktop/DBus"),
            Some(&name),
            gio::DBusSignalFlags::NONE,
            move |_| {
                if lost_state.held.replace(false) {
                    on_event(Event::Lost);
                }
            },
        ));
        let state = state.clone();
        signals.push(bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameAcquired"),
            Some("/org/freedesktop/DBus"),
            Some(&name),
            gio::DBusSignalFlags::NONE,
            move |_| state.acquired.set(true),
        ));
    }

    // made before the card is had: whatever ends the ask, dropping this leaves nothing on the bus
    let reservation = Reservation {
        bus,
        name,
        state,
        registration: Some(registration),
        _signals: signals,
    };
    match acquire(&reservation, &path, priority).await {
        Ok(()) => {
            reservation.state.held.set(true);
            reservation.state.since.set(Instant::now());
            Outcome::Held(reservation)
        }
        Err(not_held) => not_held,
    }
}

/// The steps of getting the name: get in line for it, and if somebody has it ask them to let go.
async fn acquire(reservation: &Reservation, path: &str, priority: i32) -> Result<(), Outcome> {
    let Reservation { bus, name, state, .. } = reservation;
    let failed = |e: glib::Error| Outcome::Failed(e.to_string());
    match request_name(bus, name, ALLOW_REPLACEMENT).await.map_err(failed)? {
        PRIMARY_OWNER | ALREADY_OWNER => return Ok(()),
        IN_QUEUE => {}
        other => {
            return Err(Outcome::Failed(format!(
                "unexpected reply {other} to RequestName"
            )));
        }
    }
    let start = Instant::now();
    let Some(holder) = ask_the_bus::<(String,)>(bus, "GetNameOwner", name).await else {
        // let go of in between: the name comes to the first in line
        return if had_in_time(state).await {
            Ok(())
        } else {
            Err(Outcome::NoAnswer(format!(
                "{name}: nobody has it, and it did not come"
            )))
        };
    };
    let holder = holder.0;
    let asked = bus
        .call_future(
            Some(&holder),
            path,
            BASE_NAME,
            "RequestRelease",
            Some(&(priority,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            ANSWER_TIMEOUT.as_millis() as i32,
        )
        .await;
    let (answer, refused) = match asked {
        Ok(reply) if reply.get::<(bool,)>() == Some((true,)) => {
            ("it answered yes, and did not let go".to_owned(), false)
        }
        Ok(_) => ("it answered no".to_owned(), true),
        // a holder that is only slow may still let go
        Err(e) if e.matches(gio::IOErrorEnum::TimedOut) => ("it did not answer".to_owned(), false),
        // the holder does not speak the protocol, or went away mid-ask
        Err(e) => (format!("it could not be asked ({e})"), true),
    };
    if state.acquired.get() || (!refused && had_in_time(state).await) {
        return Ok(());
    }
    let took = start.elapsed().as_millis();
    let process = match ask_the_bus::<(u32,)>(bus, "GetConnectionUnixProcessID", &holder).await {
        Some((id,)) => {
            let program = std::fs::read_to_string(format!("/proc/{id}/comm")).unwrap_or_default();
            format!("process {id} {}", program.trim())
        }
        None => "gone".to_owned(),
    };
    let said = format!(
        "{name} is held by {holder} ({}): {answer}, {took} ms",
        process.trim()
    );
    Err(if refused {
        Outcome::Busy(said)
    } else {
        Outcome::NoAnswer(said)
    })
}

/// A question to the bus itself about a name; `None` when it has no answer.
async fn ask_the_bus<T: glib::variant::FromVariant>(
    bus: &gio::DBusConnection,
    method: &str,
    name: &str,
) -> Option<T> {
    bus.call_future(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        method,
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        ANSWER_TIMEOUT.as_millis() as i32,
    )
    .await
    .ok()?
    .get()
}

/// Whether the name Onda is in line for comes to it within [`ANSWER_TIMEOUT`].
async fn had_in_time(state: &State) -> bool {
    // shortcut: polls the signal's flag every 10 ms, bounded by ANSWER_TIMEOUT; fine for one wait per reservation
    let start = Instant::now();
    while !state.acquired.get() && start.elapsed() < ANSWER_TIMEOUT {
        glib::timeout_future(Duration::from_millis(10)).await;
    }
    state.acquired.get()
}
