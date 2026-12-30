//! A song of the library put at the end of the Fila before the Fila of the last session is back. On a private display,
//! no window on any real screen, no sound.

mod common;
mod early;
mod widgets;

use early::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::player::State;

#[test]
fn a_song_added_before_the_kept_fila_is_back_goes_after_it() {
    let mut early = Early::new(189);
    let row = early.list.first_child().expect("the first song is on the screen");
    row.grab_focus();
    let keys = early.list.observe_controllers();
    (0..keys.n_items())
        .filter_map(|at| keys.item(at).and_downcast::<gtk::EventControllerKey>())
        .find(|keys| {
            let menu = gtk::gdk::Key::Menu;
            keys.emit_by_name::<bool>("key-pressed", &[&menu, &0u32, &gtk::gdk::ModifierType::empty()])
        })
        .expect("the key opens the menu");
    early.list.activate_action("biblioteca.adicionar", None).unwrap();
    early.answers();
    early.until("the song is in the Fila", || early.fila().contains(&"c".into()));
    common::pump(&early.context, 500);
    assert_eq!(early.fila(), ["a", "b", "c"]);
    assert_eq!(
        (early.player.current(), early.player.state()),
        (Some(1), State::Paused)
    );
    assert_eq!(
        early.ui.biblioteca.said().as_deref(),
        Some("c entrou no fim da Fila.")
    );
    let titles = ["a", "b", "c"].map(String::from).to_vec();
    assert_eq!(early.close(), (titles, Some(1), SECOND));
}
