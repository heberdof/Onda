//! Every library that Onda is built with has a licence of the list of the accepted ones: one that comes with another
//! licence is seen by the tests, and not only by who remembers to check. Uses no network.

use std::{path::Path, process::Command};

#[test]
fn every_library_has_a_licence_of_the_accepted_ones() {
    let onda = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !onda.join("../deny.toml").is_file() {
        // a copy of Onda by itself comes with no list: there is nothing to compare with
        println!("no list of licences: nothing was checked");
        return;
    }
    let kept = ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"];
    let checked = Command::new("sh")
        .arg(onda.join("scripts/conferir-licencas.sh"))
        .env_clear()
        .envs(
            kept.iter()
                .filter_map(|name| Some((name, std::env::var_os(name)?))),
        )
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
}
