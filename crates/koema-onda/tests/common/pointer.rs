//! A pointer on the private display, which moves as a person's does: through the door of the display's browser,
//! and so through all of GTK. Without it, only what a widget would answer can be asked, and not whether anybody
//! would ask.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
};

use gtk::prelude::*;
use gtk4 as gtk;

use crate::common::Broadway;

/// A window of the display, a hint too: its number, where it is, whether it is shown.
#[derive(Clone, Copy, Debug)]
struct Shown {
    number: u32,
    left: u32,
    top: u32,
    shown: bool,
}

pub struct Pointer {
    door: Arc<Mutex<TcpStream>>,
    windows: Arc<Mutex<Vec<Shown>>>,
}

/// What the pointer does in a place.
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub enum Does {
    Enters,
    Moves,
    Presses,
    /// It is a finger.
    Touches,
    /// The wheel, by one click.
    Turns {
        down: bool,
    },
}

// each test uses what it needs of it
#[allow(dead_code)]
impl Pointer {
    pub fn new(display: &Broadway) -> Self {
        let mut door = TcpStream::connect(("127.0.0.1", display.port)).unwrap();
        door.write_all(
            b"GET /socket HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\nUpgrade: websocket\r\n\
              Connection: Upgrade\r\nSec-WebSocket-Protocol: broadway\r\nSec-WebSocket-Version: 13\r\n\
              Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\r\n",
        )
        .unwrap();
        let mut drawings = BufReader::new(door.try_clone().unwrap());
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            assert!(
                drawings.read_line(&mut line).unwrap() > 0,
                "the display takes its browser"
            );
        }
        let pointer = Self {
            door: Arc::new(Mutex::new(door)),
            windows: Arc::default(),
        };
        let (door, windows) = (pointer.door.clone(), pointer.windows.clone());
        std::thread::spawn(move || while answer(&mut drawings, &door, &windows).is_ok() {});
        pointer
    }

    /// Makes the display this large; no window is larger than it.
    pub fn resize(&self, width: u32, height: u32) {
        send(&mut self.door.lock().unwrap(), &[12, 0, 0, width, height, 1]);
    }

    /// Clicks in the middle of `widget`, in the last window opened or in the first, at `time` (milliseconds of the
    /// display's clock).
    pub fn click(&self, widget: &impl IsA<gtk::Widget>, last: bool, time: u32) {
        let native = widget.native().unwrap();
        let place = widget.compute_bounds(&native).unwrap();
        let (dx, dy) = native.surface_transform();
        let x = (f64::from(place.x() + place.width() / 2.0) + dx) as u32;
        let y = (f64::from(place.y() + place.height() / 2.0) + dy) as u32;
        let window = {
            let windows = self.windows.lock().unwrap();
            let mut shown = windows.iter().filter(|window| window.shown);
            *if last { shown.next_back() } else { shown.next() }.expect("a window is shown")
        };
        let (number, left, top) = (window.number, window.left + x, window.top + y);
        // enter, move, press and let go: each says the time, the place and the buttons held
        const HELD: u32 = 1 << 8;
        let mut door = self.door.lock().unwrap();
        for (what, time, held, more) in [
            (0, time, 0, Some(0)),
            (2, time, 0, None),
            (3, time, 0, Some(1)),
            (4, time + 10, HELD, Some(1)),
        ] {
            let mut words = vec![what, 0, time, number, number, left, top, x, y, held];
            words.extend(more);
            send(&mut door, &words);
        }
    }

    /// Goes to this place of `widget`, in the last window opened or in the first, at `time`, and does there what is asked.
    pub fn at(&self, widget: &impl IsA<gtk::Widget>, (x, y): (f32, f32), last: bool, time: u32, does: Does) {
        let native = widget.native().unwrap();
        let place = widget.compute_bounds(&native).unwrap();
        let (dx, dy) = native.surface_transform();
        let x = (f64::from(place.x() + x) + dx) as u32;
        let y = (f64::from(place.y() + y) + dy) as u32;
        let window = {
            let windows = self.windows.lock().unwrap();
            let mut shown = windows.iter().filter(|window| window.shown);
            *if last { shown.next_back() } else { shown.next() }.expect("a window is shown")
        };
        if let Does::Touches = does {
            // the finger comes and goes: each says the time, the window, the finger and the places
            let mut door = self.door.lock().unwrap();
            for (what, at) in [(0, time), (2, time + 10)] {
                let (left, top) = (window.left + x, window.top + y);
                let words = [5, 0, at, what, window.number, time, 1, left, top, x, y, 0];
                send(&mut door, &words);
            }
            return;
        }
        const HELD: u32 = 1 << 8;
        let all: &[(u32, u32, u32, Option<u32>)] = match does {
            Does::Touches => &[],
            Does::Enters => &[(0, time, 0, Some(0))],
            Does::Moves => &[(2, time, 0, None)],
            Does::Turns { down } => &[
                (0, time, 0, Some(0)),
                (2, time, 0, None),
                (6, time, 0, Some(u32::from(down))),
            ],
            Does::Presses => &[
                (2, time, 0, None),
                (3, time, 0, Some(1)),
                (4, time + 10, HELD, Some(1)),
            ],
        };
        let mut door = self.door.lock().unwrap();
        for &(what, time, held, more) in all {
            let number = window.number;
            let (left, top) = (window.left + x, window.top + y);
            let mut words = vec![what, 0, time, number, number, left, top, x, y, held];
            words.extend(more);
            send(&mut door, &words);
        }
    }

    /// Turns the wheel by one click over the middle of `widget`, in the last window opened, at `time`.
    pub fn wheel(&self, widget: &impl IsA<gtk::Widget>, down: bool, time: u32) {
        let (width, height) = (widget.width() as f32, widget.height() as f32);
        self.at(
            widget,
            (width / 2.0, height / 2.0),
            true,
            time,
            Does::Turns { down },
        );
    }

    /// Presses a key, by its number in GTK, or lets it go. It goes to the window that has the keyboard.
    pub fn key(&self, key: gtk::gdk::Key, down: bool, time: u32) {
        use gtk::glib::translate::IntoGlib;
        let what = if down { 7 } else { 8 };
        send(
            &mut self.door.lock().unwrap(),
            &[what, 0, time, key.into_glib(), 0],
        );
    }

    /// Goes to the place (`x`, `y`) of `widget`, in the first window that was opened.
    pub fn go(&self, widget: &impl IsA<gtk::Widget>, x: f32, y: f32) {
        const ENTER: u32 = 0;
        const MOVE: u32 = 2;
        let native = widget.native().unwrap();
        let place = widget.compute_bounds(&native).unwrap();
        let (dx, dy) = native.surface_transform();
        let x = (f64::from(place.x() + x) + dx) as u32;
        let y = (f64::from(place.y() + y) + dy) as u32;
        let window = *self
            .windows
            .lock()
            .unwrap()
            .iter()
            .find(|window| window.shown)
            .expect("a window is shown");
        let number = window.number;
        let at = |what: u32| {
            [
                what,
                0,
                0,
                number,
                number,
                window.left + x,
                window.top + y,
                x,
                y,
                0,
            ]
        };
        let mut door = self.door.lock().unwrap();
        send(&mut door, &[&at(ENTER)[..], &[0]].concat());
        send(&mut door, &at(MOVE));
    }
}

/// One binary message, with a mask of zeros.
fn send(door: &mut TcpStream, words: &[u32]) {
    let mut message = vec![0x82, 0x80 | (words.len() * 4) as u8, 0, 0, 0, 0];
    message.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    door.write_all(&message).expect("the private display is there");
}

/// Reads one message of the display, and says of each drawing in it that it was seen (else GTK stops drawing).
fn answer(drawings: &mut impl Read, door: &Mutex<TcpStream>, windows: &Mutex<Vec<Shown>>) -> io::Result<()> {
    let mut head = [0; 2];
    drawings.read_exact(&mut head)?;
    let size = match head[1] {
        126 => {
            let mut size = [0; 2];
            drawings.read_exact(&mut size)?;
            u16::from_be_bytes(size).into()
        }
        127 => {
            let mut size = [0; 8];
            drawings.read_exact(&mut size)?;
            u64::from_be_bytes(size) as usize
        }
        size => usize::from(size),
    };
    let mut message = vec![0; size];
    drawings.read_exact(&mut message)?;
    if head[0] & 0xf != 2 {
        return Ok(()); // not of the drawings
    }
    let half = |at: usize| u32::from(u16::from_le_bytes(message[at..at + 2].try_into().unwrap()));
    let word = |at: usize| u32::from_le_bytes(message[at..at + 4].try_into().unwrap());
    let mut at = 0;
    while at < message.len() {
        // after the number of what is to be done and that of its turn
        let what = message[at];
        at += 5;
        let mut windows = windows.lock().unwrap();
        let known = |windows: &mut Vec<Shown>| windows.iter().position(|window| window.number == half(at));
        at += match what {
            0 => 3,      // take the pointer
            1 | 10 => 0, // leave the pointer, the end
            2 => {
                let (number, left, top) = (half(at), half(at + 2), half(at + 4));
                windows.push(Shown {
                    number,
                    left,
                    top,
                    shown: false,
                });
                10
            }
            3 | 4 => {
                if let Some(known) = known(&mut windows) {
                    windows[known].shown = what == 3;
                }
                2
            }
            7 => {
                if let Some(known) = known(&mut windows) {
                    windows.remove(known);
                }
                2
            }
            5 | 6 | 12 => 2, // raise, lower, keyboard
            8 => {
                let flags = message[at + 2];
                if let Some(known) = known(&mut windows).filter(|_| flags & 1 != 0) {
                    (windows[known].left, windows[known].top) = (half(at + 3), half(at + 5));
                }
                3 + flags.count_ones() as usize * 4
            }
            9 => 4,                              // a window over another
            13 => 8 + word(at + 4) as usize,     // a picture
            14 => 4,                             // the end of a picture
            15 => 6 + word(at + 2) as usize * 4, // what is in a window
            16 => {
                send(&mut door.lock().unwrap(), &[14, 0, 0, half(at), word(at + 2)]);
                6
            }
            _ => panic!("the display asks for {what}, which this browser does not know"),
        };
    }
    Ok(())
}
