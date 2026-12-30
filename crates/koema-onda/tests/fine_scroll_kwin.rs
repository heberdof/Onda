//! What two fingers do over the volume of the bar, through KWin and all of GTK: the private display of the other
//! tests has only a wheel that goes by whole clicks. By hand: it needs kwin_wayland.

mod common;
mod kwin;
mod widgets;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};
use kwin::Mouse;

fn lit(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.state_flags().contains(gtk::StateFlags::PRELIGHT)
}

/// Puts the pointer over `scale`, found by going over the screen, as nobody but KWin knows where it put the window.
fn go_over(mouse: &mut Mouse, context: &glib::MainContext, scale: &gtk::Scale) {
    for y in (0..900).rev().step_by(8) {
        for x in (0..1280).step_by(16) {
            mouse.go(x, y);
            pump(context, 6);
            if lit(scale) {
                mouse.go(x + 10, y + 4);
                pump(context, 200);
                if lit(scale) {
                    return;
                }
            }
        }
    }
    panic!("the volume is nowhere on the screen");
}

#[test]
#[ignore = "by hand: it needs kwin_wayland"]
fn two_fingers_up_or_down_move_the_volume_as_the_wheel_does_and_a_diagonal_counts_once() {
    setup();
    let bus = Bus::start("kwin");
    let (_kwin, socket) = kwin::start(&bus);
    gtk::init().expect("GTK starts on the KWin of the test");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1200, 800);
    ui.window.present();
    pump(&context, 1500);
    let mut mouse = Mouse::new(&socket);
    let volume = &ui.bar.volume;
    go_over(&mut mouse, &context, volume);

    let mut wrong = Vec::new();
    // each gesture is so many moves of (sideways, down), after a silence that ends the one before
    let mut gesture = |what: &str, moves: &[(i32, i32)], wanted: f64| {
        pump(&context, 700);
        volume.set_value(0.5);
        for &(x, y) in moves {
            mouse.scroll(x, y);
            pump(&context, 20);
        }
        pump(&context, 200);
        let (seen, heard) = (volume.value(), player.volume());
        println!("{what}: {seen:.4}, and the player {heard:.4}, wanted {wanted}");
        if (seen - wanted).abs() > 1e-6 || (heard - wanted).abs() > 1e-6 {
            wrong.push(what.to_owned());
        }
    };
    gesture("one step down", &[(0, 10)], 0.48);
    gesture("one step up", &[(0, -10)], 0.52);
    gesture("little by little down", &[(0, 1); 30], 0.44);
    gesture("little by little up", &[(0, -1); 30], 0.56);
    gesture("less than a step", &[(0, 6)], 0.5);
    gesture(
        "less than a step again: the first one is not kept",
        &[(0, 6)],
        0.5,
    );
    gesture("a diagonal that goes more down", &[(4, 10); 3], 0.44);
    gesture("up to the top and no further", &[(0, -400)], 1.0);
    // sideways it follows the distance, as before; what goes down with it is not counted
    let mut sideways = |down: i32| {
        pump(&context, 700);
        volume.set_value(0.5);
        for _ in 0..2 {
            mouse.scroll(4, down);
            pump(&context, 20);
        }
        pump(&context, 200);
        volume.value()
    };
    let (straight, askew) = (sideways(0) - 0.5, sideways(2));
    println!("sideways {straight:.4}; the next, askew, ends at {askew:.4}");
    if straight <= 0.0 {
        wrong.push("sideways".to_owned());
    }
    // the pointer of the test never says that its gesture ended: GTK counts the second from where the first began
    if (askew - 0.5 - 2.0 * straight).abs() > 1e-6 {
        wrong.push("a diagonal that goes more sideways".to_owned());
    }
    // greyed out, last: the pointer has to come in again after it
    pump(&context, 700);
    volume.set_value(0.5);
    volume.set_sensitive(false);
    mouse.scroll(0, 30);
    pump(&context, 200);
    println!("greyed out: {:.4}", volume.value());
    if volume.value() != 0.5 || volume.is_sensitive() {
        wrong.push("a volume that does not apply".to_owned());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
