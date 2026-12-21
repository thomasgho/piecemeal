//! Preparing an export, looking at it, and releasing it for one sink.

use super::args::ServedArgs;
use super::state::StateDirectory;
use super::{in_file, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::export::{self, Manifest};
use piecemeal::openshell::{self, Adapter, Release};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;

pub(super) fn prepare(
    served: &ServedArgs,
    store: &str,
    repository: &str,
    commit: &str,
    path: &str,
) -> Result<ExitCode> {
    let stores = read_catalog(&served.catalog)?.stores();
    if !stores.iter().any(|listed| listed == store) {
        let unknown = error::invalid(format!("{store} is not a store"));
        return in_file(&served.catalog, unknown);
    }
    let state = StateDirectory::create(&served.state)?;
    let exports = state.exports();
    let manifest = export::prepare(&exports, store, repository, commit, &[path.to_string()])?;
    let (id, digest) = (manifest.id(), manifest.digest());
    print(format!(
        "{}\n\nReview the files under {}. To release them:\n  \
         piecemeal export release {id} --digest {digest} --to SINK --reason TEXT --state {}",
        describe(&manifest),
        exports.join(&id).join("files").display(),
        state.path().display()
    ))
}

pub(super) fn inspect(state: &Path, id: &str) -> Result<ExitCode> {
    let state = StateDirectory::open(state)?;
    print(describe(&export::inspect(&state.exports(), id)?))
}

pub(super) fn release(
    served: &ServedArgs,
    id: &str,
    digest: &str,
    sink: &str,
    reason: &str,
) -> Result<ExitCode> {
    let state = StateDirectory::open(&served.state)?;
    let by = owner(state.path())?;
    let _lock = state.lock_for_release()?;
    let exports = state.exports();
    let manifest = export::inspect(&exports, id)?;
    // Whoever reviewed the export gives the digest, so that nothing else is released.
    if manifest.digest() != digest {
        return error::invalid(format!("{digest} is not the digest of {id}"));
    }
    let catalog = read_catalog(&served.catalog)?;
    let opened = Adapter::open(Kernel::bundled()?, catalog, state.ledger());
    let adapter = in_file(state.path(), opened)?;
    let directory = state.released_for(sink);
    in_file(&directory, export::check_served(&directory))?;
    let release = Release {
        export: id.to_string(),
        digest: digest.to_string(),
        sink: sink.to_string(),
        by,
        reason: reason.to_string(),
    };
    let revision = in_file(state.path(), openshell::release(&adapter, &release))?;
    export::publish(&exports, id, digest, &directory).map_err(|error| {
        error.context("the release is recorded but not served yet. Run this again to serve it")
    })?;
    let recorded = match revision {
        Some(revision) => format!("revision {revision}"),
        None => "it was released before".into(),
    };
    print(format!(
        "Released {id} for {sink} · {recorded}\nServe {} where the catalog says releases \
         for {sink} are. Nothing was sent.",
        directory.display()
    ))
}

fn describe(manifest: &Manifest) -> String {
    let file = |file: &export::File| {
        format!(
            "  {}  {} bytes  sha256:{}",
            file.path, file.size, file.sha256
        )
    };
    let files: Vec<String> = manifest.files.iter().map(file).collect();
    format!(
        "Export   {}\nStore    {}\nFrom     {} at {}\nFiles\n{}\nDigest   {}",
        manifest.id(),
        manifest.store,
        manifest.repository,
        manifest.commit,
        files.join("\n"),
        manifest.digest()
    )
}

/// The user's name and id, for the ledger.
pub(super) fn user() -> Result<(String, u32)> {
    let process = fs::metadata("/proc/self").map_err(Error::invalid)?;
    let name = std::env::var("USER").unwrap_or_else(|_| "unnamed".into());
    Ok((format!("{name} (uid {})", process.uid()), process.uid()))
}

/// Fails unless the user owns the state directory. They could change the catalog as well.
fn owner(state: &Path) -> Result<String> {
    let owner = in_file(state, fs::metadata(state).map_err(Error::invalid))?.uid();
    let (name, uid) = user()?;
    match uid == owner {
        true => Ok(name),
        false => in_file(
            state,
            error::invalid("only the owner of the state may release"),
        ),
    }
}
