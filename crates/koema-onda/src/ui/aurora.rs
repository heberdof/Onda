//! The sky behind the whole window: three soft layers of light taken from the colours of the cover,
//! over the page's own background, like the translucent feathers of the KoemaOS wallpaper at dawn. While
//! the music plays and the page is on the screen they drift, slowly (a turn takes most of a minute); paused,
//! hidden, or with the system asking for no motion, they stand still. Drawn by the graphics card as radial
//! gradients, a few times a second at most.

use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    path::Path,
};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use super::dither;
use gtk4 as gtk;

/// The three layers: where each one turns around (a share of the width and the height), how far it goes,
/// and how long a turn takes, in seconds. Different times, so the sky never repeats in a way one sees.
/// Their hearts lie on the edges of the window, two at the top corners and one under the bottom, like
/// dawn coming over the horizon: what one sees is light washing in, never a round spot in the middle.
const LAYERS: [(f32, f32, f32, f64); 3] = [
    (0.0, 0.0, 0.06, 47.0),
    (1.0, 0.2, 0.06, 61.0),
    (0.5, 1.12, 0.08, 73.0),
];
/// How much of each layer's colour lies over the background, at its heart: soft behind the lists, full
/// behind "Reproduzindo agora".
pub const SOFT: f32 = 0.32;
pub const FULL: f32 = 0.55;
/// The least time between two drawings while it moves: the sky is worked out pixel by pixel (see
/// [`super::dither`]), and it moves so slowly (a few pixels a second, in a light with no edge) that
/// twice a second looks still smooth.
const FRAME_US: i64 = 500_000;

/// What a frame of the sky was drawn from: drawn again only when one of these changes.
type Key = (i32, i32, u64, [u32; 9], u32, [u32; 3]);

/// The colours of the light when there is no cover: the blues of KoemaOS and the copper of the Biá.
const PLAIN: [(u8, u8, u8); 3] = [(0x1F, 0x5F, 0xA8), (0x4C, 0x95, 0xE0), (0xC0, 0x7A, 0x45)];

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Aurora {
        pub colours: RefCell<[(f32, f32, f32); 3]>,
        pub strength: Cell<f32>,
        pub playing: Cell<bool>,
        /// The time the sky shows, in seconds; it moves only while the music plays.
        pub time: Cell<f64>,
        pub last: Cell<Option<i64>>,
        pub drawn: Cell<i64>,
        pub ticking: RefCell<Option<gtk::TickCallbackId>>,
        /// The last frame, and what it was drawn from.
        pub frame: RefCell<Option<(Key, gdk::MemoryTexture)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Aurora {
        const NAME: &'static str = "OndaAurora";
        type Type = super::Aurora;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("aurora");
        }
    }

    impl ObjectImpl for Aurora {}

    impl WidgetImpl for Aurora {
        fn map(&self) {
            self.parent_map();
            self.obj().follow();
        }

        fn unmap(&self) {
            self.obj().stop();
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let bounds = graphene::Rect::new(0.0, 0.0, w, h);
            // at half the screen's pixels: a quarter of the work, and the noise in squares of two pixels
            // still dissolves the steps
            let scale = widget.scale_factor();
            let (pw, ph) = (
                (widget.width() * scale + 1) / 2,
                (widget.height() * scale + 1) / 2,
            );
            let time = self.time.get();
            let strength = self.strength.get();
            let colours = *self.colours.borrow();
            let background = widget.color();
            let background = (background.red(), background.green(), background.blue());
            let bits = |c: (f32, f32, f32)| [c.0.to_bits(), c.1.to_bits(), c.2.to_bits()];
            let [a, b, c] = colours.map(bits);
            let key: Key = (
                pw,
                ph,
                time.to_bits(),
                [a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]],
                strength.to_bits(),
                bits(background),
            );
            let fresh = self.frame.borrow().as_ref().is_some_and(|(seen, _)| *seen == key);
            if !fresh {
                let (fw, fh) = (pw as f32, ph as f32);
                let reach = fw.max(fh);
                let lights: Vec<dither::Light> = LAYERS
                    .iter()
                    .zip(colours)
                    .map(|((x, y, roam, period), colour)| {
                        let turn = (time / period * TAU) as f32;
                        dither::Light {
                            x: (x + roam * turn.cos()) * fw,
                            y: (y + roam * (turn * 2.0).sin() * 0.6) * fh,
                            across: reach * 0.8,
                            down: reach * 0.62,
                            colour,
                        }
                    })
                    .collect();
                let bytes = dither::sky(pw as usize, ph as usize, background, &lights, strength);
                let texture = gdk::MemoryTexture::new(
                    pw,
                    ph,
                    gdk::MemoryFormat::R8g8b8,
                    &glib::Bytes::from_owned(bytes),
                    pw as usize * 3,
                );
                *self.frame.borrow_mut() = Some((key, texture));
            }
            if let Some((_, texture)) = self.frame.borrow().as_ref() {
                // pixel for pixel: a smoothing filter would average the noise away and bring the rings back
                snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Nearest, &bounds);
            }
        }
    }
}

glib::wrapper! {
    pub struct Aurora(ObjectSubclass<imp::Aurora>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Aurora {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// Whether the system asks for motion.
fn motion() -> bool {
    gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

fn rgb((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    (f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

/// Three colours of a picture: the average of its left, middle and right thirds, each pushed a little
/// toward its own strongest hue so that a grey average does not wash the sky out.
pub fn colours_of(path: &Path) -> Option<[(u8, u8, u8); 3]> {
    let pixbuf = gdk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 24, 24, false).ok()?;
    let (w, h) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let (stride, channels) = (pixbuf.rowstride() as usize, pixbuf.n_channels() as usize);
    let bytes = pixbuf.read_pixel_bytes();
    let mut out = [(0u8, 0u8, 0u8); 3];
    for (third, slot) in out.iter_mut().enumerate() {
        let (mut sum, mut weight) = ([0.0f64; 3], 0.0f64);
        for y in 0..h {
            for x in (third * w / 3)..((third + 1) * w / 3) {
                let p = &bytes[y * stride + x * channels..];
                let (r, g, b) = (f64::from(p[0]), f64::from(p[1]), f64::from(p[2]));
                // the more colourful a pixel, the more it counts
                let saturation = r.max(g).max(b) - r.min(g).min(b);
                let k = 1.0 + saturation / 32.0;
                sum[0] += r * k;
                sum[1] += g * k;
                sum[2] += b * k;
                weight += k;
            }
        }
        if weight == 0.0 {
            return None;
        }
        *slot = (
            (sum[0] / weight) as u8,
            (sum[1] / weight) as u8,
            (sum[2] / weight) as u8,
        );
    }
    Some(out)
}

impl Aurora {
    pub fn new() -> Self {
        let aurora = Self::default();
        aurora.set_can_target(false);
        aurora.set_hexpand(true);
        aurora.set_vexpand(true);
        aurora.set_colours(None);
        aurora.imp().strength.set(SOFT);
        aurora
    }

    /// How bright the light is: [`SOFT`] or [`FULL`].
    pub fn set_strength(&self, strength: f32) {
        if self.imp().strength.replace(strength) != strength {
            self.queue_draw();
        }
    }

    /// The light of this cover, or the plain light of KoemaOS.
    pub fn set_colours(&self, colours: Option<[(u8, u8, u8); 3]>) {
        let colours = colours.unwrap_or(PLAIN);
        *self.imp().colours.borrow_mut() = colours.map(rgb);
        self.queue_draw();
    }

    pub fn set_playing(&self, playing: bool) {
        if self.imp().playing.replace(playing) != playing {
            self.follow();
        }
    }

    fn follow(&self) {
        let imp = self.imp();
        if !(imp.playing.get() && self.is_mapped() && motion()) {
            self.stop();
            return;
        }
        if imp.ticking.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|aurora, clock| {
            let imp = aurora.imp();
            let now = clock.frame_time();
            if let Some(last) = imp.last.replace(Some(now)) {
                imp.time
                    .set(imp.time.get() + (now - last).clamp(0, 100_000) as f64 / 1e6);
            }
            if now - imp.drawn.get() >= FRAME_US {
                imp.drawn.set(now);
                aurora.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        *imp.ticking.borrow_mut() = Some(id);
    }

    fn stop(&self) {
        if let Some(id) = self.imp().ticking.borrow_mut().take() {
            id.remove();
        }
        self.imp().last.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_takes_the_colours_of_the_left_middle_and_right_of_the_cover() {
        let picture =
            gdk::gdk_pixbuf::Pixbuf::new(gdk::gdk_pixbuf::Colorspace::Rgb, false, 8, 30, 30).unwrap();
        for x in 0..30 {
            for y in 0..30 {
                let (r, g, b) = [(200, 30, 30), (30, 200, 30), (30, 30, 200)][x as usize / 10];
                picture.put_pixel(x, y, r, g, b, 255);
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("capa.png");
        picture.savev(&path, "png", &[]).unwrap();
        let colours = colours_of(&path).expect("a picture has colours");
        let strongest = |(r, g, b): (u8, u8, u8)| {
            if r > g && r > b {
                0
            } else if g > b {
                1
            } else {
                2
            }
        };
        assert_eq!(colours.map(strongest), [0, 1, 2], "{colours:?}");
        assert!(colours_of(&std::env::temp_dir().join("onda-sem-capa-nenhuma.png")).is_none());
    }
}
