//! A soft light that follows the pointer along the row under it, like a sheen running over a card: the
//! row the pointer is on glows where the pointer is and fades toward its ends. It stays inside the row,
//! so it never shows as a round spot, goes out when the pointer leaves, and is not drawn at all when the
//! system asks for no motion.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{graphene, prelude::*};
use gtk4 as gtk;

/// How far along the row the light reaches, and how strong it is at its heart.
const REACH: usize = 320;
const STRENGTH: f64 = 0.14;
/// The corner of a row.
const CORNER: f64 = 8.0;

/// Whether the system asks for motion.
fn motion() -> bool {
    gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_animations())
}

/// Where the light is: the pointer's place across, and the row it is on.
#[derive(Clone, Copy)]
struct Lit {
    x: f64,
    row: (f64, f64, f64, f64),
}

/// The glow as a cairo picture.
fn glow_surface(colour: (f32, f32, f32)) -> Option<gtk::cairo::ImageSurface> {
    let side = REACH * 2;
    let bytes = super::dither::glow(REACH, colour, STRENGTH as f32);
    let mut surface =
        gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, side as i32, side as i32).ok()?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        for row in 0..side {
            data[row * stride..row * stride + side * 4]
                .copy_from_slice(&bytes[row * side * 4..(row + 1) * side * 4]);
        }
    }
    surface.mark_dirty();
    Some(surface)
}

/// `list` with the light over its rows.
pub fn over(list: &gtk::ListBox) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(list));
    let light = gtk::DrawingArea::new();
    light.add_css_class("luz");
    light.set_can_target(false);
    light.set_can_focus(false);
    overlay.add_overlay(&light);
    let lit: Rc<Cell<Option<Lit>>> = Rc::default();
    // the glow, worked out once for its colour (see [`super::dither`]): its noise keeps it from rings
    let made: Rc<RefCell<Option<([u32; 3], gtk::cairo::ImageSurface)>>> = Rc::default();
    {
        let lit = lit.clone();
        light.set_draw_func(move |area, cr, _, _| {
            let Some(Lit {
                x,
                row: (left, top, width, height),
            }) = lit.get()
            else {
                return;
            };
            if !motion() {
                return;
            }
            // the row's rounded shape: the light never leaves it
            let (right, bottom) = (left + width, top + height);
            let r = CORNER.min(height / 2.0);
            cr.new_sub_path();
            cr.arc(right - r, top + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
            cr.arc(right - r, bottom - r, r, 0.0, std::f64::consts::FRAC_PI_2);
            cr.arc(
                left + r,
                bottom - r,
                r,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            );
            cr.arc(
                left + r,
                top + r,
                r,
                std::f64::consts::PI,
                1.5 * std::f64::consts::PI,
            );
            cr.close_path();
            cr.clip();
            let color = area.color();
            let colour = (color.red(), color.green(), color.blue());
            let key = [colour.0.to_bits(), colour.1.to_bits(), colour.2.to_bits()];
            if made.borrow().as_ref().is_none_or(|(seen, _)| *seen != key) {
                let Some(surface) = glow_surface(colour) else {
                    return;
                };
                *made.borrow_mut() = Some((key, surface));
            }
            let made = made.borrow();
            let Some((_, surface)) = made.as_ref() else { return };
            // on whole pixels, so that the noise lands as it was made
            let reach = REACH as f64;
            let y = top + height / 2.0;
            let _ = cr.set_source_surface(surface, (x - reach).round(), (y - reach).round());
            let _ = cr.paint();
        });
    }
    let pointer = gtk::EventControllerMotion::new();
    {
        let (lit, light, list, overlay) = (lit.clone(), light.clone(), list.clone(), overlay.clone());
        pointer.connect_motion(move |_, x, y| {
            let row = list
                .row_at_y(y as i32)
                .and_then(|row| row.compute_bounds(&overlay))
                .map(|b: graphene::Rect| {
                    (
                        f64::from(b.x()),
                        f64::from(b.y()),
                        f64::from(b.width()),
                        f64::from(b.height()),
                    )
                });
            lit.set(row.map(|row| Lit { x, row }));
            light.queue_draw();
        });
    }
    {
        let (lit, light) = (lit.clone(), light.clone());
        pointer.connect_leave(move |_| {
            lit.set(None);
            light.queue_draw();
        });
    }
    overlay.add_controller(pointer);
    overlay
}
