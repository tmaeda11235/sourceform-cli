use std::{fs, process::Command};

#[test]
fn first_song_matches_the_generator_and_protects_edits() {
    let dir = std::env::temp_dir().join(format!("first-song-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_daw"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap()
    };
    let generate = ["score", "generate", "generator.keys", "song.toml"];
    let created = run(&generate);
    assert!(created.status.success(), "{created:?}");
    let song = dir.join("song.toml");
    let example = include_str!("../../examples/first-song/song.toml");
    let generated = fs::read_to_string(&song).unwrap();
    assert!(example.lines().eq(generated.lines()));

    let edited = example.replace("velocity = 80", "velocity = 64");
    assert_ne!(edited, example);
    fs::write(&song, &edited).unwrap();
    let collision = run(&generate);
    assert_eq!(collision.status.code(), Some(1));
    assert!(!collision.stderr.is_empty());
    assert_eq!(fs::read_to_string(&song).unwrap(), edited);
    let checked = run(&["score", "check", "song.toml"]);
    assert!(checked.status.success(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stdout).contains("frames=176400 events=10"));
    fs::remove_dir_all(dir).unwrap();
}
