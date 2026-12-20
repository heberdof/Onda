mod common;

/// The barrier proof itself runs inside `barrier()`: a child process, with the barrier given
/// through `Command::env`, must find `default` and then `hw:0` unknown.
#[test]
fn default_and_hw0_are_unknown_under_the_barrier() {
    common::barrier();
    // In this process too: the only names that exist are the private ones.
    use alsa::{Direction, pcm::PCM};
    for name in ["default", "hw:0"] {
        let e = PCM::new(name, Direction::Playback, true)
            .err()
            .expect("must not open");
        assert_eq!(e.errno(), 2, "{name} must be an unknown name");
    }
    let (name, _) = common::slot();
    PCM::new(&name, Direction::Playback, true).expect("a private device opens");
}
