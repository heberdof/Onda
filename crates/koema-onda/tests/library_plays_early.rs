//! A song of the library played before the Fila of the last session is back, and the way back to it. On a private
//! display, no window on any real screen, no sound.

mod common;
mod early;
mod widgets;

use early::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::player::State;

#[test]
fn undoing_a_song_played_before_the_kept_fila_is_back_gives_the_kept_one() {
    let mut early = Early::new(190);
    early.list.emit_by_name::<()>("activate", &[&1u32]);
    early.answers();
    early.until("the song plays", || {
        early.player.state() == State::Playing && early.player.current() == Some(1)
    });
    common::pump(&early.context, 500);
    assert_eq!(early.fila(), ["c", "d", "e"]);
    assert_eq!(early.ui.biblioteca.said().as_deref(), Some("A Fila foi trocada."));

    let undo = widgets::all_widgets(&early.ui.window)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
        .find(|button| button.is_mapped() && button.label().is_some_and(|label| label == "Desfazer"));
    undo.expect("there is a way back").emit_clicked();
    common::pump(&early.context, 500);
    assert_eq!(early.fila(), ["a", "b"]);
    assert_eq!(
        (early.player.current(), early.player.state()),
        (Some(1), State::Paused)
    );
    let titles = ["a", "b"].map(String::from).to_vec();
    assert_eq!(early.close(), (titles, Some(1), SECOND));
}
