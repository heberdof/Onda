//! How what two fingers go over the volume is gathered into steps: the arithmetic alone, with no display. And the
//! wheel, which goes by whole clicks and is GTK's own.

mod common;
#[path = "common/pointer.rs"]
mod pointer;

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::Player,
    ui::{Ui, fine_scroll::Gathered},
};
use pointer::Pointer;

/// The steps that a gesture makes, one move every 10 ms; `None` for each move that is left to GTK.
fn steps(gathered: &mut Gathered, from: u32, moves: &[(f64, f64)]) -> Vec<Option<i32>> {
    let times = (0..).map(|at| from.wrapping_add(at * 10));
    moves
        .iter()
        .zip(times)
        .map(|(&far, time)| gathered.went(far, time))
        .collect()
}

fn whole(steps: &[Option<i32>]) -> i32 {
    steps.iter().flatten().sum()
}

#[test]
fn what_goes_up_or_down_is_gathered_into_steps() {
    let one = |moves: &[(f64, f64)]| whole(&steps(&mut Gathered::default(), 1000, moves));
    assert_eq!(one(&[(0.0, 10.0)]), 1);
    assert_eq!(one(&[(0.0, -10.0)]), -1);
    assert_eq!(one(&[(0.0, 35.0)]), 3);
    assert_eq!(one(&[(0.0, 1.0); 30]), 3);
    assert_eq!(one(&[(0.0, 9.5)]), 0);
    // back over the same way: what was not yet a step is taken back first
    assert_eq!(one(&[(0.0, 9.0), (0.0, -9.0), (0.0, -9.0)]), 0);
}

#[test]
fn what_is_left_of_a_step_does_not_outlive_a_silence() {
    let mut gathered = Gathered::default();
    assert_eq!(gathered.went((0.0, 9.0), 1000), Some(0));
    assert_eq!(gathered.went((0.0, 1.0), 1399), Some(1), "the same gesture");
    assert_eq!(gathered.went((0.0, 9.0), 1500), Some(0));
    assert_eq!(gathered.went((0.0, 9.0), 1900), Some(0), "another one");
    // the display's clock goes round
    let mut gathered = Gathered::default();
    assert_eq!(gathered.went((0.0, 9.0), u32::MAX - 5), Some(0));
    assert_eq!(gathered.went((0.0, 1.0), 5), Some(1));
}

#[test]
fn a_gesture_goes_one_way_only_until_it_ends() {
    let mut gathered = Gathered::default();
    // sideways first: what goes down later in it is not counted
    assert_eq!(
        steps(&mut gathered, 1000, &[(6.0, 2.0), (6.0, 30.0)]),
        [None, None]
    );
    // after a silence it may go the other way, and what goes sideways is not GTK's
    assert_eq!(
        steps(&mut gathered, 2000, &[(2.0, 10.0), (30.0, 10.0)]),
        [Some(1), Some(1)]
    );
    // a first move that is almost nothing does not say where it goes
    assert_eq!(
        steps(&mut gathered, 3000, &[(1.0, 0.0), (0.0, 5.0), (0.0, 5.0)]),
        [Some(0), Some(0), Some(1)]
    );
}

#[test]
fn a_click_of_the_wheel_moves_the_volume_one_step() {
    setup();
    let broadway = Broadway::start(138);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let pointer = Pointer::new(&broadway);
    pointer.resize(1280, 900);
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.set_default_size(1200, 800);
    ui.window.present();
    pump(&context, 500);
    let volume = &ui.bar.volume;
    volume.set_value(0.5);
    let near =
        |wanted: f64| (volume.value() - wanted).abs() < 1e-6 && (player.volume() - wanted).abs() < 1e-6;
    let mut time = 10_000;
    for (down, wanted) in [
        (true, 0.48),
        (true, 0.46),
        (false, 0.48),
        (false, 0.5),
        (false, 0.52),
    ] {
        time += 60;
        pointer.wheel(volume, down, time);
        wait(&context, 10, &format!("the volume is {wanted}"), || near(wanted));
        pump(&context, 60);
        assert!(
            near(wanted),
            "one click is one step, not more: {}",
            volume.value()
        );
    }
}
