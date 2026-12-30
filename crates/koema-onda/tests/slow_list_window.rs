//! A list that does not answer does not stop the window: a private Broadway display, no window on any real screen, no
//! sound.

mod common;

use std::time::{Duration, Instant};

use common::*;
use gtk::prelude::*;
use gtk4 as gtk;
use koema_onda::{
    look::Look,
    player::{Player, State},
    ui::Ui,
};

#[test]
fn the_window_answers_while_a_list_does_not_come() {
    setup();
    let broadway = Broadway::start(106);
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
    pump(&context, 500);

    let dir = temp();
    write_wav(&path_in(&dir, "a.wav"), 44100, &[300; 441]);
    let list = path_in(&dir, "lista.m3u");
    std::fs::write(&list, "a.wav\nfalta.wav\n").unwrap();
    let held = Held::new(&list);
    let asked = Instant::now();
    ui.open_paths(&[list], false);
    let took = asked.elapsed();
    assert!(
        took < Duration::from_secs(1),
        "the window stood still for {took:?}"
    );
    wait(&context, 5, "the list is being read", || held.is_waited_for());
    // no turn of the window waits for it either
    let mut longest = Duration::ZERO;
    let waiting = "Ainda abrindo o que você pediu…";
    let mut told = None;
    while asked.elapsed() < Duration::from_secs(3) {
        let turn = Instant::now();
        context.iteration(false);
        longest = longest.max(turn.elapsed());
        if told.is_none() && ui.fila.notice_text() == waiting {
            told = Some(asked.elapsed());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let told = told.expect("it says that it is being opened");
    assert!(
        (Duration::from_secs(1)..Duration::from_secs(2)).contains(&told),
        "after {told:?}"
    );
    assert!(longest < Duration::from_secs(1), "a turn took {longest:?}");
    assert!(player.is_empty());
    drop(held);
    wait(&context, 5, "the list comes", || player.len() == 1);
    assert!(!ui.fila.notice_text().contains(waiting), "and stops saying it");
    assert!(
        ui.fila.notice_text().contains("falta.wav"),
        "{}",
        ui.fila.notice_text()
    );

    // an opening that fails whole stops saying it too: nothing comes to the Fila to tell
    let broken = path_in(&dir, "quebrado.cue");
    std::fs::write(&broken, "isto nao e uma folha\n").unwrap();
    let held = Held::new(&broken);
    ui.open_paths(&[broken], false);
    wait(&context, 5, "it says that it is being opened", || {
        ui.fila.notice_text().contains(waiting)
    });
    drop(held);
    wait_opened(&ui);
    let said = ui.fila.notice_text();
    assert!(said.contains("quebrado.cue"), "it did fail: {said}");
    assert_eq!(player.len(), 1, "and brought nothing");
    assert!(!said.contains(waiting), "{said}");

    // one that comes after a newer one, with nothing to say, leaves what the newer one said
    let late = path_in(&dir, "atrasada.m3u");
    std::fs::write(&late, "a.wav\n").unwrap();
    let held = Held::new(&late);
    ui.open_paths(&[late], false);
    wait(&context, 5, "the list is being read", || held.is_waited_for());
    ui.open_paths(&[path_in(&dir, "outra.wav")], false);
    wait(&context, 5, "the newer one is told", || {
        ui.fila.notice_text().contains("outra.wav")
    });
    drop(held);
    wait_opened(&ui);
    assert_eq!(player.len(), 2);
    assert!(
        ui.fila.notice_text().contains("outra.wav"),
        "{}",
        ui.fila.notice_text()
    );

    // and one with something to say says it after that
    std::fs::write(path_in(&dir, "pior.m3u"), "a.wav\nsumiu.wav\n").unwrap();
    let held = Held::new(&path_in(&dir, "pior.m3u"));
    ui.open_paths(&[path_in(&dir, "pior.m3u")], false);
    wait(&context, 5, "the list is being read", || held.is_waited_for());
    ui.open_paths(&[path_in(&dir, "nova.wav")], false);
    wait(&context, 5, "the newer one is told", || {
        ui.fila.notice_text().contains("nova.wav")
    });
    drop(held);
    wait_opened(&ui);
    let said = ui.fila.notice_text();
    assert!(!said.contains("outra.wav"), "{said}");
    assert!(
        said.find("nova.wav").unwrap() < said.find("sumiu.wav").unwrap(),
        "{said}"
    );

    // the Fila emptied: what was on its way does not come any more
    let gone = path_in(&dir, "gone.m3u");
    std::fs::write(&gone, "a.wav\n").unwrap();
    let held = Held::new(&gone);
    ui.open_paths(&[gone], true);
    wait(&context, 5, "it says so again", || {
        ui.fila.notice_text().contains(waiting)
    });
    let said = ui.fila.notice_text();
    assert!(
        said.contains("sumiu.wav") && said.ends_with(&format!("\n{waiting}")),
        "under what was said: {said}"
    );
    player.clear();
    wait(&context, 5, "nothing is being opened", || {
        !ui.fila.notice_text().contains(waiting)
    });
    drop(held);
    pump(&context, 300);

    // what comes too late to play by itself says so, if anything came
    let late = "O que você pediu demorou a abrir e entrou no fim da Fila, sem tocar.";
    let (nothing, one) = (path_in(&dir, "nada.m3u"), path_in(&dir, "uma.m3u"));
    let again = path_in(&dir, "nada-mais.m3u");
    std::fs::write(&again, "sumida.wav\n").unwrap();
    let third = Held::new(&again);
    std::fs::write(&nothing, "ausente.wav\n").unwrap();
    // it goes on playing until the end of the test
    write_wav(&path_in(&dir, "longa.wav"), 44100, &vec![300; 44100 * 60]);
    std::fs::write(&one, "longa.wav\nperdida.wav\n").unwrap();
    let (while_playing, after) = (path_in(&dir, "tocando.m3u"), path_in(&dir, "parada.m3u"));
    std::fs::write(&while_playing, "a.wav\nextraviada.wav\n").unwrap();
    std::fs::write(&after, "a.wav\n").unwrap();
    let queued = path_in(&dir, "so-na-fila.m3u");
    std::fs::write(&queued, "a.wav\nfaltante.wav\n").unwrap();
    let (fourth, fifth) = (Held::new(&while_playing), Held::new(&after));
    let sixth = Held::new(&queued);
    ui.open_paths(&[queued], false);
    let (first, second) = (Held::new(&nothing), Held::new(&one));
    ui.open_paths(&[after], true);
    ui.open_paths(&[while_playing], true);
    ui.open_paths(&[again], true);
    ui.open_paths(&[nothing], true);
    ui.open_paths(&[one], true);
    pump(&context, 31_000);
    drop(first);
    wait(&context, 5, "what was left out is told", || {
        ui.fila.notice_text().contains("ausente.wav")
    });
    assert!(!ui.fila.notice_text().contains(late), "nothing went to the Fila");
    drop(second);
    wait(&context, 5, "the second comes", || player.len() == 1);
    let said = ui.fila.notice_text();
    assert!(
        said.find(late).unwrap() < said.find("perdida.wav").unwrap(),
        "{said}"
    );
    drop(third);
    wait(&context, 5, "the third is told", || {
        ui.fila.notice_text().contains("sumida.wav")
    });
    let said = ui.fila.notice_text();
    assert!(
        said.contains(late),
        "it brought nothing, and the one before did: {said}"
    );
    assert_ne!(player.state(), State::Playing);
    player.play();
    wait(&context, 5, "it plays", || player.state() == State::Playing);
    pump(&context, 100);
    let said = ui.fila.notice_text();
    assert!(!said.contains(late), "it does play now: {said}");
    assert!(said.contains("perdida.wav"), "{said}");

    // one that comes too late with a song playing does not say it: it would be read of what is heard
    drop(fourth);
    wait(&context, 5, "the fourth comes", || player.len() == 2);
    wait(&context, 5, "the fourth is told", || {
        ui.fila.notice_text().contains("extraviada.wav")
    });
    assert_eq!(player.state(), State::Playing);
    let said = ui.fila.notice_text();
    assert!(!said.contains(late), "a song is playing: {said}");

    // nor one that was only to go to the Fila
    player.stop();
    drop(sixth);
    wait(&context, 5, "the sixth is told", || {
        ui.fila.notice_text().contains("faltante.wav")
    });
    let said = ui.fila.notice_text();
    assert!(!said.contains(late), "it was not to play: {said}");

    // and what was said goes with the Fila
    drop(fifth);
    wait(&context, 5, "the fifth is told", || {
        ui.fila.notice_text().contains(late)
    });
    player.clear();
    wait(&context, 5, "the Fila is empty", || player.is_empty());
    pump(&context, 100);
    let said = ui.fila.notice_text();
    assert!(!said.contains(late), "there is nothing in the Fila: {said}");
}
