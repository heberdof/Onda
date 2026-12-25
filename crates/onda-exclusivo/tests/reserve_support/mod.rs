//! Helpers of the reservation tests: a private bus, and a make-believe sound server that owns the
//! reservation name the way the real one does.

#[path = "../die_with_parent/mod.rs"]
mod die_with_parent;

use crate::common::private_root;
use die_with_parent::SpawnTied as _;
use glib::variant::ToVariant;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A private bus: a `dbus-daemon` of the test's own, with no service activation. Every party
/// connects to its address explicitly; the environment of the daemon is given through `env`.
pub struct Bus {
    daemon: Child,
    pub address: String,
    dir: PathBuf,
}

impl Bus {
    pub fn start(tag: &str) -> Self {
        let dir = private_root::socket_folder();
        private_root::assert_socket_fits(&dir.join("bus"));
        let config = dir.join(format!("{tag}.conf"));
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>"#,
                dir.display()
            ),
        )
        .unwrap();
        let mut daemon = Command::new("dbus-daemon")
            .arg("--nofork")
            .arg("--print-address=1")
            .arg(format!("--config-file={}", config.display()))
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &dir)
            .stdout(Stdio::piped())
            .spawn_tied()
            .expect("dbus-daemon is installed");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self {
            daemon,
            address: address.trim().to_owned(),
            dir,
        }
    }

    pub fn connect(&self) -> gio::DBusConnection {
        gio::DBusConnection::for_address_sync(
            &self.address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            None::<&gio::Cancellable>,
        )
        .unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The unique name of whoever owns `name` now, if anyone.
pub fn owner(probe: &gio::DBusConnection, name: &str) -> Option<String> {
    probe
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetNameOwner",
            Some(&(name,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            None::<&gio::Cancellable>,
        )
        .ok()
        .and_then(|reply| reply.get::<(String,)>())
        .map(|(owner,)| owner)
}

/// `RequestName` with `flags`, returning the bus's reply code.
pub fn request_name(conn: &gio::DBusConnection, name: &str, flags: u32) -> u32 {
    conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        Some(&(name, flags).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        1000,
        None::<&gio::Cancellable>,
    )
    .unwrap()
    .get::<(u32,)>()
    .unwrap()
    .0
}

/// Iterates `context` until `done` holds or three seconds pass.
pub fn until(context: &glib::MainContext, done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() && start.elapsed() < Duration::from_secs(3) {
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    done()
}

/// What the make-believe server does with an ask to release.
#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Yes,
    No,
    /// Never replies.
    Silence,
}

/// Lets go of the name and, as the real one does (WirePlumber), takes it back at once if nobody is in line
/// for it. How many times it took it back.
fn let_go(conn: &gio::DBusConnection, name: &str) -> u32 {
    conn.call_sync(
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
    .unwrap();
    u32::from(request_name(conn, name, 1 | 4) == 1)
}

/// A make-believe sound server: owns the name of one card, answers `RequestRelease` as told,
/// and takes the name back when somebody else gives it up.
pub struct Fake {
    pub conn: gio::DBusConnection,
    pub answer: Rc<Cell<Answer>>,
    /// The priorities it was asked to release with.
    pub asked: Rc<RefCell<Vec<i32>>>,
    /// How many times it took the name back after somebody gave it up.
    pub retaken: Rc<Cell<u32>>,
    _registration: gio::RegistrationId,
    _signal: gio::SignalSubscription,
    _silent: Rc<RefCell<Vec<gio::DBusMethodInvocation>>>,
}

impl Fake {
    /// Lets go of the card by itself, without a word: an answer that comes too late. Whether somebody
    /// was in line for it; if not, the server has it again without having seen it go.
    pub fn let_go_late(&self, card: u32) -> bool {
        let_go(&self.conn, &format!("org.freedesktop.ReserveDevice1.Audio{card}")) == 0
    }

    /// Connects and owns the reservation name of `card` (the flags the real one uses: it allows
    /// replacement, and does not queue).
    pub fn start(bus: &Bus, card: u32, answer: Answer) -> Self {
        let name = format!("org.freedesktop.ReserveDevice1.Audio{card}");
        let path = format!("/org/freedesktop/ReserveDevice1/Audio{card}");
        let conn = bus.connect();
        let answer = Rc::new(Cell::new(answer));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let retaken = Rc::new(Cell::new(0));
        let silent = Rc::new(RefCell::new(Vec::new()));
        let info = gio::DBusNodeInfo::for_xml(
            r#"<node><interface name="org.freedesktop.ReserveDevice1">
  <method name="RequestRelease"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
  <property name="Priority" type="i" access="read"/>
  <property name="ApplicationName" type="s" access="read"/>
  <property name="ApplicationDeviceName" type="s" access="read"/>
</interface></node>"#,
        )
        .unwrap();
        let interface = info.lookup_interface("org.freedesktop.ReserveDevice1").unwrap();
        let registration = {
            let (answer, asked, silent, name) = (answer.clone(), asked.clone(), silent.clone(), name.clone());
            let retaken = retaken.clone();
            conn.register_object(&path, &interface)
                .method_call(move |c, _, _, _, _, params, invocation| {
                    let priority = params.get::<(i32,)>().unwrap().0;
                    asked.borrow_mut().push(priority);
                    match answer.get() {
                        Answer::No => invocation.return_value(Some(&(false,).to_variant())),
                        Answer::Silence => silent.borrow_mut().push(invocation),
                        Answer::Yes => {
                            // lets go of the name, then says yes
                            retaken.set(retaken.get() + let_go(&c, &name));
                            invocation.return_value(Some(&(true,).to_variant()));
                        }
                    }
                })
                .property(|_, _, _, _, property| match property {
                    "Priority" => (-20i32).to_variant(),
                    _ => "the sound server".to_variant(),
                })
                .build()
                .unwrap()
        };
        assert_eq!(request_name(&conn, &name, 1 | 4), 1, "the fake takes a free name");
        let mine = conn.unique_name().unwrap().to_string();
        let signal = {
            let (conn, retaken, name) = (conn.clone(), retaken.clone(), name.clone());
            conn.clone().subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                Some("/org/freedesktop/DBus"),
                Some(&name.clone()),
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let (_, old, new) = signal.parameters.get::<(String, String, String)>().unwrap();
                    // somebody else gave the card up: the sound server takes it again
                    if new.is_empty() && old != mine && request_name(&conn, &name, 1 | 4) == 1 {
                        retaken.set(retaken.get() + 1);
                    }
                },
            )
        };
        Self {
            conn,
            answer,
            asked,
            retaken,
            _registration: registration,
            _signal: signal,
            _silent: silent,
        }
    }
}
