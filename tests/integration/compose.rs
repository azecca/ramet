//! `ramet compose down -v`: compose removes docker's records of the volumes,
//! ramet empties their data.

use std::assert_matches;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use ramet::commands::{Outcome, passthrough};
use ramet::error::{Error, Result};
use serde_json::json;

use crate::support::{Fixture, PROJECT, add_volume, write_file};

fn compose(fx: &Fixture, line: &str) -> Result<Outcome> {
    let args = passthrough::Args {
        args: line.split_whitespace().map(OsString::from).collect(),
    };
    passthrough::run(&fx.ctx(), &args)
}

/// A main env whose compose file declares the volumes `pgdata` and `cache`.
fn with_volumes() -> Fixture {
    let fx = Fixture::with_main_env();
    fx.runner.set_config(json!({
        "services": {"db": {"image": "postgres"}},
        "volumes": {"pgdata": {}, "cache": {}},
    }));
    fx
}

fn volume(fx: &Fixture, name: &str) -> PathBuf {
    fx.layout().volumes_dir(PROJECT, "main").join(name)
}

fn data(fx: &Fixture, name: &str) -> Vec<String> {
    let mut files: Vec<String> = fs::read_dir(volume(fx, name).join("_data"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    files
}

#[test]
fn down_v_empties_every_volume_it_removed() {
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    add_volume(&volume(&fx, "cache"), &["blob"]);
    assert_eq!(compose(&fx, "down -v").unwrap(), Outcome::Exit(0));
    assert!(data(&fx, "pgdata").is_empty());
    assert!(data(&fx, "cache").is_empty());
    assert!(fx.ctx().subvolumes().is_subvolume(&volume(&fx, "pgdata")));
    assert_eq!(fx.btrfs.0.borrow().deleted, ["cache", "pgdata"]);
}

#[test]
fn the_long_option_and_compose_options_are_understood() {
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    compose(&fx, "--profile tools down --remove-orphans --volumes").unwrap();
    assert!(data(&fx, "pgdata").is_empty());
}

#[test]
fn a_plain_down_keeps_the_data() {
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    compose(&fx, "down").unwrap();
    assert_eq!(data(&fx, "pgdata"), ["PG_VERSION"]);
}

#[test]
fn a_dry_run_keeps_the_data() {
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    compose(&fx, "--dry-run down -v").unwrap();
    assert_eq!(data(&fx, "pgdata"), ["PG_VERSION"]);
}

#[test]
fn a_failed_down_keeps_the_data() {
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    fx.runner.fail("down");
    assert_eq!(compose(&fx, "down -v").unwrap(), Outcome::Exit(1));
    assert_eq!(data(&fx, "pgdata"), ["PG_VERSION"]);
}

#[test]
fn a_volume_compose_did_not_remove_keeps_its_data() {
    // Its record is still there: another container holds it, or compose
    // left it out.
    let fx = with_volumes();
    add_volume(&volume(&fx, "pgdata"), &["PG_VERSION"]);
    add_volume(&volume(&fx, "cache"), &["blob"]);
    fx.runner.set_volumes(&["demo-main_pgdata"]);
    compose(&fx, "down -v").unwrap();
    assert_eq!(data(&fx, "pgdata"), ["PG_VERSION"]);
    assert!(data(&fx, "cache").is_empty());
}

#[test]
fn the_emptied_volumes_are_named_on_a_terminal() {
    let fx = with_volumes();
    fx.stderr_is_terminal();
    compose(&fx, "down -v").unwrap();
    assert!(
        fx.stderr().contains("data emptied: cache, pgdata"),
        "{}",
        fx.stderr()
    );
}

#[test]
fn a_plain_directory_holding_data_is_reported_not_emptied() {
    // Left by an earlier ramet: its files belong to the containers' users.
    let fx = with_volumes();
    write_file(&volume(&fx, "pgdata"), "PG_VERSION", "16");
    add_volume(&volume(&fx, "cache"), &["blob"]);
    let err = compose(&fx, "down -v").unwrap_err();
    assert_matches!(&err, Error::VolumesNotEmptied { volumes } if volumes == &["pgdata"]);
    assert!(err.hint().unwrap().contains("ramet setup"));
    assert!(volume(&fx, "pgdata").join("PG_VERSION").exists());
    assert!(
        data(&fx, "cache").is_empty(),
        "the others are emptied all the same"
    );
}

#[test]
fn an_empty_plain_directory_becomes_a_subvolume() {
    let fx = with_volumes();
    fs::create_dir_all(volume(&fx, "pgdata")).unwrap();
    compose(&fx, "down -v").unwrap();
    assert!(fx.ctx().subvolumes().is_subvolume(&volume(&fx, "pgdata")));
    assert!(data(&fx, "pgdata").is_empty());
}
