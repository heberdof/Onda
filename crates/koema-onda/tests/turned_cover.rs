//! A cover that its file says is turned (the mark a camera leaves in a JPEG) is the same way up in the rows of
//! the Fila as where it is large. On a private display, no window on any real screen, no sound.

mod common;
mod widgets;

use common::*;
use gtk::{gdk, gdk_pixbuf, prelude::*};
use gtk4 as gtk;
use koema_onda::{look::Look, player::Player, ui::Ui};
use widgets::*;

/// A picture twice as wide as it is high, red at its left and blue at its right, with the mark that says how
/// it is to be turned (1 for as it is).
fn jpeg(mark: u8) -> Vec<u8> {
    let picture = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 400, 200).unwrap();
    picture.fill(0xE000_00FF);
    picture.new_subpixbuf(200, 0, 200, 200).fill(0x0000_E0FF);
    let plain = picture.save_to_bufferv("jpeg", &[]).unwrap();
    let mut exif = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    exif.extend([mark, 0, 0, 0, 0, 0, 0]);
    [&plain[..2], &exif, &plain[2..]].concat()
}

/// The shape of the picture and what is at its top left corner: `r` or `b`.
fn seen(picture: &gdk::Paintable) -> (bool, char) {
    let texture = picture
        .downcast_ref::<gdk::Texture>()
        .expect("a picture of a file");
    let mut pixels = vec![0; (texture.width() * texture.height() * 4) as usize];
    texture.download(&mut pixels, texture.width() as usize * 4);
    // blue, green, red
    let corner = if pixels[2] > pixels[0] { 'r' } else { 'b' };
    (texture.width() > texture.height(), corner)
}

#[test]
fn a_turned_cover_is_the_same_way_up_in_a_row_and_where_it_is_large() {
    setup();
    let broadway = Broadway::start(100);
    broadway.use_in_this_process();
    gtk::init().expect("GTK starts on the private display");
    let app = gtk::Application::builder()
        .application_id("org.koema.OndaTest")
        .build();
    app.register(None::<&gtk::gio::Cancellable>).ok();
    let context = glib::MainContext::default();
    let player = Player::new(sink().0).unwrap();
    let ui = Ui::new(&app, &player, &Look::new(true));
    ui.window.present();
    pump(&context, 300);
    for mark in 1..=8 {
        let dir = temp();
        write_wav(&path_in(&dir, "a.wav"), 44100, &[300; 441]);
        std::fs::write(path_in(&dir, "cover.jpg"), jpeg(mark)).unwrap();
        let marked = gdk_pixbuf::Pixbuf::from_file(path_in(&dir, "cover.jpg")).unwrap();
        let turned = marked.apply_embedded_orientation().unwrap();
        assert_eq!(
            turned.width() < turned.height(),
            mark >= 5,
            "the mark {mark} is a real one"
        );
        player.clear();
        ui.open_paths(&[dir.path().to_owned()], false);
        wait_opened(&ui);
        wait(&context, 20, "the song is read", || {
            player
                .tracks()
                .iter()
                .all(|track| track.read && track.cover.is_some())
        });
        let mut found = Vec::new();
        walk(ui.fila.root.upcast_ref(), &mut found);
        let cover = |class: &str| {
            let image = found.iter().find(|widget| widget.has_css_class(class));
            let image = image
                .and_then(|widget| widget.downcast_ref::<gtk::Image>())
                .unwrap();
            seen(&image.paintable().expect("the cover is shown"))
        };
        assert_eq!(cover("faixa-capa"), cover("destaque-capa"), "mark {mark}");
    }
}
