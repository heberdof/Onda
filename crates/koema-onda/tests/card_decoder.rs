//! By hand, not part of the suite: which video decoder GStreamer plugs when the card's decoders are
//! left in the choice, and what kind of memory reaches the window's sink.
//!
//! Run: `ONDA_TEST_CARD_DECODERS=1 cargo test --offline --locked -p koema-onda --test card_decoder -- --ignored --nocapture`
//! On a machine with no card that decodes, the processor's decoder is what is reported.

mod common;

use common::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};

#[test]
#[ignore = "run by hand: what a card does depends on the machine"]
fn which_decoder_is_plugged_and_which_memory_reaches_the_sink() {
    setup();
    let broadway = Broadway::start(39);
    broadway.use_in_this_process();
    unsafe { std::env::set_var("GSETTINGS_BACKEND", "memory") };
    gtk::init().expect("GTK starts on the private display");
    let context = glib::MainContext::default();
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let (audio, _sound) = sink();
    let player = Player::new(audio).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    let dir = temp();
    let path = path_in(&dir, "clip.mp4");
    make_video(&path, VIDEO_FORMATS[0], 4.0, true);
    ui.open_paths(&[path], true);
    wait_opened(&ui);
    wait(&context, 30, "a frame reaches the sink of the window", || {
        pump(&context, 50);
        ui.video.picture_size().is_some()
    });
    pump(&context, 500);
    let mut elements = Vec::new();
    let iterator = player.playbin().downcast::<gst::Bin>().unwrap().iterate_recurse();
    for element in iterator.into_iter().flatten() {
        elements.push(element);
    }
    for element in &elements {
        let factory = element
            .factory()
            .map(|f| f.name().to_string())
            .unwrap_or_default();
        let klass = element
            .factory()
            .map(|f| f.klass().to_string())
            .unwrap_or_default();
        if klass.contains("Decoder") && klass.contains("Video") {
            println!("DECODER: {factory}");
        }
        if factory == "gtk4paintablesink"
            || factory == "videoconvert" && element.name().starts_with("videoconvert")
        {
            if let Some(caps) = element.static_pad("sink").and_then(|pad| pad.current_caps()) {
                println!("INTO {factory}: {caps}");
            }
        }
    }
}
