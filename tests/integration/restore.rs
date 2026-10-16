//! `ramet restore`: rewinding data without rewinding metadata.

use ramet::commands::{Outcome, restore};
use ramet::env::Checkpoint;
use ramet::error::{Error, Result};
use ramet::ports::PortRange;
use std::assert_matches;

use crate::support::{Fixture, PROJECT, add_volume};

fn run(fx: &Fixture, label: &str, yes: bool, pre_restore: bool) -> Result<Outcome> {
    let args = restore::Args {
        label: label.to_owned(),
        yes,
        pre_restore,
    };
    restore::run(&fx.ctx(), &args)
}

/// A main env with a checkpoint `c1` recorded and on disk.
fn with_checkpoint() -> Fixture {
    let fx = Fixture::with_main_env();
    fx.checkpoint_dir("main", "c1");
    let mut main = fx.load("main");
    main.checkpoints.insert("c1".into(), Checkpoint::default());
    fx.save_env(main);
    fx
}

#[test]
fn refuses_an_unknown_checkpoint() {
    let fx = Fixture::with_main_env();
    let err = run(&fx, "never", true, false).unwrap_err();
    assert_matches!(err, Error::CheckpointNotFound { .. });
}

#[test]
fn a_label_that_leaves_the_env_is_refused_before_anything() {
    // Joined into a path, this label reaches the checkpoint of another project.
    let fx = with_checkpoint();
    fx.checkpoint_dir("main", "c1");
    let other = fx.root.join("other").join("main@c1");
    std::fs::create_dir_all(&other).unwrap();
    let err = run(&fx, "c1/../../other/main@c1", true, false).unwrap_err();
    assert_matches!(err, Error::InvalidName { kind: "label", .. });
    assert!(fx.btrfs.0.borrow().deleted.is_empty());
    assert!(fx.btrfs.0.borrow().snapshots.is_empty());
}

#[test]
fn copies_the_checkpoint_beside_the_env_then_swaps_them() {
    let fx = with_checkpoint();
    std::fs::write(fx.env_dir("main").join("written-since"), "x").unwrap();
    assert_eq!(run(&fx, "c1", true, false).unwrap(), Outcome::Done);
    let log = fx.btrfs.0.borrow();
    assert_eq!(
        log.snapshots,
        [("main@c1".into(), "main@.restoring".into(), false)]
    );
    assert_eq!(
        log.deleted,
        ["main@.replaced"],
        "the old data, once replaced"
    );
    assert!(!fx.env_dir("main").join("written-since").exists());
    assert!(!fx.env_dir("main@.restoring").exists());
}

#[test]
fn a_failed_copy_of_the_checkpoint_leaves_the_env_as_it_was() {
    let fx = with_checkpoint();
    std::fs::write(fx.env_dir("main").join("precious"), "x").unwrap();
    fx.btrfs.0.borrow_mut().fail_snapshots = true;
    assert!(run(&fx, "c1", true, false).is_err());
    assert!(fx.env_dir("main").join("precious").exists(), "data lost");
    assert!(fx.btrfs.0.borrow().deleted.is_empty());
}

#[test]
fn a_stack_that_will_not_stop_leaves_the_env_as_it_was() {
    let fx = with_checkpoint();
    std::fs::write(fx.env_dir("main").join("precious"), "x").unwrap();
    fx.runner.fail("down");
    assert!(run(&fx, "c1", true, false).is_err());
    assert!(fx.env_dir("main").join("precious").exists(), "data lost");
    assert!(
        !fx.env_dir("main@.restoring").exists(),
        "the unused copy goes"
    );
}

#[test]
fn clears_what_a_restore_cut_short_left_behind() {
    let fx = with_checkpoint();
    for leftover in ["main@.restoring", "main@.replaced"] {
        std::fs::create_dir_all(fx.env_dir(leftover)).unwrap();
    }
    assert_eq!(run(&fx, "c1", true, false).unwrap(), Outcome::Done);
    assert!(!fx.env_dir("main@.restoring").exists());
    assert!(!fx.env_dir("main@.replaced").exists());
}

#[test]
fn stops_then_restarts_the_stack() {
    let fx = with_checkpoint();
    run(&fx, "c1", true, false).unwrap();
    let verbs: Vec<String> = fx
        .runner
        .verbs_for("main")
        .into_iter()
        .filter(|verb| verb == "down" || verb == "up")
        .collect();
    assert_eq!(verbs, ["down", "up"]);
}

#[test]
fn keeps_the_checkpoints_and_ports_acquired_since() {
    // env.json lives in the subvolume: the snapshot would rewind it too.
    let fx = with_checkpoint();
    let mut main = fx.load("main");
    main.checkpoints.insert("c2".into(), Checkpoint::default());
    main.ports.range = Some(PortRange {
        first: 30_000,
        last: 30_006,
    });
    main.ports.map.insert("web:80".into(), 30_000);
    fx.save_env(main);
    run(&fx, "c1", true, false).unwrap();
    let restored = fx.load("main");
    assert_eq!(
        restored.checkpoints.keys().collect::<Vec<_>>(),
        ["c1", "c2"]
    );
    assert_eq!(
        restored.ports.range,
        Some(PortRange {
            first: 30_000,
            last: 30_006
        })
    );
}

#[test]
fn pre_restore_takes_a_safety_checkpoint() {
    let fx = with_checkpoint();
    run(&fx, "c1", true, true).unwrap();
    let labels: Vec<String> = fx.load("main").checkpoints.into_keys().collect();
    assert!(
        labels.iter().any(|label| label.starts_with("pre-restore-")),
        "{labels:?}"
    );
}

#[test]
fn without_a_terminal_it_requires_yes() {
    let fx = with_checkpoint();
    let err = run(&fx, "c1", false, false).unwrap_err();
    assert_matches!(err, Error::ConfirmationRequired { .. });
    assert!(fx.btrfs.0.borrow().deleted.is_empty());
}

#[test]
fn declining_changes_nothing() {
    let fx = with_checkpoint();
    fx.answer("n\n");
    assert_eq!(run(&fx, "c1", false, false).unwrap(), Outcome::Aborted);
    assert!(fx.btrfs.0.borrow().deleted.is_empty());
}

#[test]
fn offers_a_safety_checkpoint_in_a_terminal() {
    let fx = with_checkpoint();
    fx.answer("y\ny\n");
    run(&fx, "c1", false, false).unwrap();
    assert!(
        fx.stdout()
            .contains("take a \"pre-restore\" checkpoint first?")
    );
    assert!(
        fx.load("main")
            .checkpoints
            .keys()
            .any(|label| label.starts_with("pre-restore-"))
    );
}

#[test]
fn the_volumes_are_rewound_with_the_rest() {
    let fx = Fixture::with_main_env();
    let volume = fx.layout().volumes_dir(PROJECT, "main").join("pgdata");
    add_volume(&volume, &["before"]);
    let checkpoint = fx.layout().checkpoint_dir(PROJECT, "main", "c1");
    fx.ctx()
        .subvolumes()
        .snapshot_read_only(&fx.env_dir("main"), &checkpoint)
        .unwrap();
    let mut main = fx.load("main");
    main.checkpoints.insert("c1".into(), Checkpoint::default());
    fx.save_env(main);
    std::fs::write(volume.join("_data/after"), "x").unwrap();

    run(&fx, "c1", true, false).unwrap();
    assert!(volume.join("_data/before").exists());
    assert!(!volume.join("_data/after").exists());
    assert!(fx.ctx().subvolumes().is_subvolume(&volume));
    assert!(!fx.btrfs.is_read_only(&volume));
    assert!(checkpoint.join("volumes/pgdata/_data/before").exists());
}

#[test]
fn the_stack_stops_with_docker_s_records_of_its_volumes() {
    // The checkpoint may hold a volume in the other form: compose would keep
    // mounting the directory an old record names.
    let fx = with_checkpoint();
    run(&fx, "c1", true, false).unwrap();
    let down = fx
        .runner
        .compose_calls()
        .into_iter()
        .find(|call| call.verb == "down")
        .unwrap();
    assert_eq!(down.args, ["-v", "--remove-orphans"]);
}
