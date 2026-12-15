//! Links made in a command must not hide its other writes. The decisions are
//! vectors in `conformance/vectors/path-rules/tool-before.jsonl`
//! (`tool-before.links-*`); this file checks how the shell reader places links.

use adlc_paths::shell::read;
use adlc_paths::tools::Target;

#[test]
fn new_links_have_every_possible_place_and_target() {
    let target = |raw: &str, cwd: Option<&str>| Target {
        raw: raw.into(),
        cwd: cwd.map(str::to_string),
    };
    let line = read("ln -s a b", None).unwrap();
    let link = &line.commands[0].links[0];
    assert!(link.symbolic);
    assert_eq!(link.places.len(), 2);
    assert_eq!(link.places[0].path, target("b", None));
    assert_eq!(link.places[0].target, target("a", None));
    assert_eq!(link.places[1].path, target("b/a", None));
    assert_eq!(link.places[1].target, target("a", Some("b")));

    // Destination forms that name one place.
    for (command, place) in [
        ("ln -sT a b", "b"),
        ("ln -s a b/", "b/a"),
        ("ln -s -t d a", "d/a"),
        ("ln -s ../tests/unit src/x.", "src/x."),
    ] {
        let line = read(command, None).unwrap();
        let places = &line.commands[0].links[0].places;
        assert_eq!(places[0].path.raw, place, "{command}");
        if command != "ln -s ../tests/unit src/x." {
            assert_eq!(places.len(), 1, "{command}");
        }
    }

    // Hard links make no new symlink places.
    for command in ["ln a b", "cp -l a b", "link a b", "mklink /H b a"] {
        let line = read(command, None).unwrap();
        assert!(
            line.commands
                .iter()
                .flat_map(|cmd| &cmd.links)
                .all(|link| !link.symbolic),
            "{command}"
        );
    }
}
