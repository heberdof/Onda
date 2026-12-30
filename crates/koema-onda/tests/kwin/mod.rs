//! A KWin of the test's own, with no screen (`--virtual`), on a private bus and in private folders, and a pointer and a
//! keyboard that speak KWin's protocol for tests.
#![allow(dead_code, reason = "each test uses a part")]

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::common::{die_with_parent::SpawnTied, *};

/// A client of KWin that speaks only `org_kde_kwin_fake_input`.
pub struct Mouse(UnixStream);

/// The numbers this client gives to what it asks for.
const REGISTRY: u32 = 2;
const DONE: u32 = 3;
const FAKE: u32 = 4;

fn string(text: &str) -> Vec<u8> {
    let mut bytes = (text.len() as u32 + 1).to_ne_bytes().to_vec();
    bytes.extend(text.as_bytes());
    bytes.push(0);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

impl Mouse {
    fn send(&mut self, to: u32, request: u32, body: &[u8]) {
        let size = (body.len() as u32 + 8) << 16;
        let mut message = [to.to_ne_bytes(), (size | request).to_ne_bytes()].concat();
        message.extend(body);
        self.0.write_all(&message).unwrap();
    }

    pub fn new(socket: &Path) -> Self {
        const NAME: &str = "org_kde_kwin_fake_input";
        let mut mouse = Self(UnixStream::connect(socket).unwrap());
        mouse.send(1, 1, &REGISTRY.to_ne_bytes());
        mouse.send(1, 0, &DONE.to_ne_bytes());
        let mut found = None;
        loop {
            let word = |bytes: &[u8]| u32::from_ne_bytes(bytes[..4].try_into().unwrap());
            let mut head = [0; 8];
            mouse.0.read_exact(&mut head).unwrap();
            let mut body = vec![0; (word(&head[4..]) >> 16) as usize - 8];
            mouse.0.read_exact(&mut body).unwrap();
            match word(&head) {
                DONE => break,
                REGISTRY if body[4..].starts_with(&string(NAME)) => found = Some(word(&body)),
                _ => {}
            }
        }
        let number = found.expect("KWin offers the pointer for tests").to_ne_bytes();
        let version = 4u32.to_ne_bytes();
        let bind = [&number[..], &string(NAME), &version, &FAKE.to_ne_bytes()].concat();
        mouse.send(REGISTRY, 0, &bind);
        mouse.send(FAKE, 0, &[string("test"), string("test")].concat());
        mouse
    }

    pub fn go(&mut self, x: i32, y: i32) {
        let place = [(x * 256).to_ne_bytes(), (y * 256).to_ne_bytes()].concat();
        self.send(FAKE, 9, &place);
    }

    pub fn key(&mut self, key: u32) {
        for down in [1u32, 0] {
            self.send(FAKE, 10, &[key.to_ne_bytes(), down.to_ne_bytes()].concat());
        }
    }

    /// A key with another held.
    pub fn key_with(&mut self, held: u32, key: u32) {
        self.send(FAKE, 10, &[held.to_ne_bytes(), 1u32.to_ne_bytes()].concat());
        self.key(key);
        self.send(FAKE, 10, &[held.to_ne_bytes(), 0u32.to_ne_bytes()].concat());
    }

    pub fn click(&mut self, context: &glib::MainContext, held: u64) {
        self.press(context, 272, held);
    }

    /// A click nobody waits for: a program that is busy finds it when it is done.
    pub fn click_now(&mut self) {
        for down in [1u32, 0] {
            self.send(FAKE, 2, &[272u32.to_ne_bytes(), down.to_ne_bytes()].concat());
        }
    }

    /// The wheel, turned by so many of its steps: down, or up when less than none.
    pub fn wheel(&mut self, steps: i32) {
        self.send(
            FAKE,
            3,
            &[0i32.to_ne_bytes(), (steps * 15 * 256).to_ne_bytes()].concat(),
        );
    }

    /// Two fingers that go so far, sideways and down (or up when less than none). It never says that they were lifted.
    pub fn scroll(&mut self, x: i32, y: i32) {
        for (along, far) in [(1i32, x), (0, y)] {
            if far != 0 {
                self.send(
                    FAKE,
                    3,
                    &[along.to_ne_bytes(), (far * 256).to_ne_bytes()].concat(),
                );
            }
        }
    }

    /// The button at the right, for the menus.
    pub fn second_click(&mut self, context: &glib::MainContext) {
        self.press(context, 273, 50);
    }

    fn press(&mut self, context: &glib::MainContext, button: u32, held: u64) {
        for down in [1u32, 0] {
            self.send(FAKE, 2, &[button.to_ne_bytes(), down.to_ne_bytes()].concat());
            pump(context, held * u64::from(down));
        }
    }
}

/// Ended with the test, also one that fails: KWin's own rights take away the tie to its parent.
pub struct Kwin(pub std::process::Child);

impl Drop for Kwin {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Starts KWin on `bus`, and has GTK, not started yet, use it. The socket of its Wayland comes too.
pub fn start(bus: &Bus) -> (Kwin, PathBuf) {
    start_sized(bus, 1280, 900)
}

/// The same, with a screen of this size.
pub fn start_sized(bus: &Bus, width: u32, height: u32) -> (Kwin, PathBuf) {
    let env = barrier_env();
    let folder = &env.iter().find(|(name, _)| *name == "XDG_RUNTIME_DIR").unwrap().1;
    let socket = Path::new(folder).join("w");
    let kwin = Kwin(
        std::process::Command::new("kwin_wayland")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(barrier_env())
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("KWIN_WAYLAND_NO_PERMISSION_CHECKS", "1")
            .args(["--virtual", "--width", &width.to_string()])
            .args(["--height", &height.to_string()])
            .args(["--no-lockscreen", "--no-global-shortcuts", "--socket", "w"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn_tied()
            .expect("kwin_wayland starts"),
    );
    let end = Instant::now() + Duration::from_secs(20);
    while !socket.exists() {
        assert!(Instant::now() < end, "KWin did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    // SAFETY: before GTK starts, as in `Broadway::use_in_this_process`
    unsafe {
        std::env::set_var("GDK_BACKEND", "wayland");
        std::env::set_var("WAYLAND_DISPLAY", &socket);
        std::env::set_var("GDK_DEBUG", "no-portals");
    }
    (kwin, socket)
}
