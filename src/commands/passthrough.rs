//! `ramet compose`: a docker compose command, run on the current env's stack
//! with its project name and generated configuration.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;

use crate::commands::Outcome;
use crate::commands::support::context_line;
use crate::compose::stack::{extract_profiles, removes_volumes};
use crate::context::Context;
use crate::env::{Env, store};
use crate::error::{Error, Result};
use crate::process::RunnerExt;

/// Exit code reported when compose's own exit code does not fit in a byte.
const FALLBACK_EXIT_CODE: u8 = 1;

/// Arguments of `ramet compose`.
#[derive(Clone, Debug, clap::Args)]
pub struct Args {
    /// The docker compose command and its arguments, passed as is
    /// (`ramet compose help` for docker compose's own help)
    #[arg(
        value_name = "COMMAND",
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub args: Vec<OsString>,
}

/// Runs `docker compose <args>` for the current env and forwards its exit code.
pub fn run(ctx: &Context, args: &Args) -> Result<Outcome> {
    let mut env = store::current_env(ctx)?;
    let ui = ctx.ui();
    // The env is deduced from the working directory, and this is the only
    // command that never names its target: name it. On standard error, to
    // keep standard output intact in a pipe, and only in a terminal: a script
    // already knows where it is.
    if ui.stderr_is_terminal() {
        ui.err(ui.style().dim(context_line(ctx, &env)));
    }
    let lossy: Vec<String> = args
        .args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let config = env.regenerate(ctx, &extract_profiles(&lossy))?;
    let cmd = env.stack(ctx.layout()).command(&args.args).inherit_output();
    let code = ctx.runner().run_unchecked(&cmd).code;
    if code == 0 && removes_volumes(&lossy) {
        empty_removed_volumes(ctx, &env, &config.declared_volumes().managed)?;
    }
    Ok(Outcome::Exit(
        u8::try_from(code).unwrap_or(FALLBACK_EXIT_CODE),
    ))
}

/// Empties the volumes among `volumes` that `down -v` just removed.
///
/// Compose only removes docker's records of them: the local driver never
/// deletes the directory a bind volume names. A volume whose record is still
/// there was not removed, and keeps its data.
fn empty_removed_volumes(ctx: &Context, env: &Env, volumes: &BTreeSet<String>) -> Result<()> {
    let subvolumes = ctx.subvolumes();
    let volumes_dir = ctx.layout().volumes_dir(&env.project, &env.name);
    let mut emptied = Vec::new();
    let mut kept = Vec::new();
    for volume in volumes {
        let record = format!("{}_{volume}", env.compose_project());
        if ctx.docker().volume_exists(&record) {
            continue;
        }
        let dir = volumes_dir.join(volume);
        if subvolumes.is_subvolume(&dir) {
            subvolumes.recreate_volume(&env.project, &dir)?;
            emptied.push(volume.as_str());
        } else if fs::read_dir(&dir).is_ok_and(|mut entries| entries.next().is_none()) {
            // A plain directory from an earlier ramet, with nothing to lose:
            // converted now that no record of docker's names it any more.
            fs::remove_dir(&dir).map_err(|source| Error::io(&dir, source))?;
            subvolumes.prepare_volume(&dir)?;
        } else if dir.is_dir() {
            kept.push(volume.clone());
        }
    }
    let ui = ctx.ui();
    if !emptied.is_empty() && ui.stderr_is_terminal() {
        ui.err(
            ui.style()
                .dim(format!("data emptied: {}", emptied.join(", "))),
        );
    }
    if kept.is_empty() {
        Ok(())
    } else {
        Err(Error::VolumesNotEmptied { volumes: kept })
    }
}
