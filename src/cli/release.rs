//! Preparing an export, looking at it, and releasing it for one sink.

use super::{LEDGER, exclusive, named, print, private_directory};
use piecemeal::Kernel;
use piecemeal::catalog::Catalog;
use piecemeal::error::{self, Error, Result};
use piecemeal::export::{self, Manifest};
use piecemeal::openshell::{self, Adapter, Release};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// Where a state directory keeps its exports, and the ones that were released, by sink.
const EXPORTS: &str = "exports";
const RELEASED: &str = "released";

pub(super) fn catalog(config: &Path) -> Result<Catalog> {
    let opened = File::open(config).map_err(Error::invalid);
    named(config, opened.and_then(Catalog::read))
}

fn described(manifest: &Manifest) -> String {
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

pub(super) fn prepare(
    state: &Path,
    config: &Path,
    store: &str,
    from: &str,
    commit: &str,
    path: &str,
) -> Result<ExitCode> {
    // An export is of a store the catalog lists, so that its name means something later.
    if !catalog(config)?
        .stores()
        .iter()
        .any(|listed| listed == store)
    {
        return named(config, error::invalid(format!("{store} is not a store")));
    }
    let state = &private_directory(state)?;
    let exports = state.join(EXPORTS);
    let manifest = export::prepare(&exports, store, from, commit, &[path.to_string()])?;
    print(format!(
        "{}\n\nLook at the files under {}. To release them:\n  \
         piecemeal declassify {} --digest {} --to SINK --reason TEXT --state {}",
        described(&manifest),
        exports.join(manifest.id()).join("files").display(),
        manifest.id(),
        manifest.digest(),
        state.display()
    ))
}

pub(super) fn inspect(state: &Path, id: &str) -> Result<ExitCode> {
    print(described(&export::inspect(&state.join(EXPORTS), id)?))
}

/// The name whoever runs this is known by, for the record, and their id.
pub(super) fn caller() -> Result<(String, u32)> {
    let caller = std::fs::metadata("/proc/self").map_err(Error::invalid)?;
    let name = std::env::var("USER").unwrap_or_else(|_| "unnamed".into());
    Ok((format!("{name} (uid {})", caller.uid()), caller.uid()))
}

/// Whoever owns the state directory may release, as they may change the catalog. The
/// name they are known by.
fn operator(state: &Path) -> Result<String> {
    let owner = std::fs::metadata(state).map_err(Error::invalid);
    let owner = named(state, owner)?.uid();
    let (name, caller) = caller()?;
    if owner != caller {
        return named(
            state,
            error::invalid("only the owner of the state may release"),
        );
    }
    Ok(name)
}

pub(super) fn declassify(
    state: &Path,
    config: &Path,
    id: &str,
    digest: &str,
    sink: &str,
    reason: &str,
) -> Result<ExitCode> {
    let state = &private_directory(state)?;
    let by = operator(state)?;
    let busy = "another release is being made. Try again";
    let _releasing = named(
        state,
        exclusive(&state.join("release.lock"), Duration::from_secs(10), busy),
    )?;
    let exports = state.join(EXPORTS);
    let manifest = export::inspect(&exports, id)?;
    // The digest is given again by whoever looked at the bytes.
    if manifest.digest() != digest {
        return error::invalid(format!("{digest} is not the digest of {id}"));
    }
    let opened = Adapter::open(Kernel::bundled()?, catalog(config)?, state.join(LEDGER));
    let adapter = named(state, opened)?;
    let served = state.join(RELEASED).join(sink);
    named(&served, export::check_served(&served))?;
    let release = Release {
        export: id.to_string(),
        digest: digest.to_string(),
        sink: sink.to_string(),
        by,
        reason: reason.to_string(),
    };
    let recorded = named(state, openshell::release(&adapter, &release))?;
    export::publish(&exports, id, digest, &served).map_err(|error| {
        error.within("the release is recorded but not served yet. Run this again to serve it")
    })?;
    let recorded = match recorded {
        Some(revision) => format!("revision {revision}"),
        None => "it was released before".into(),
    };
    print(format!(
        "Released {id} for {sink} · {recorded}\nServe {} where the catalog says releases \
         for {sink} are. Nothing was sent.",
        served.display()
    ))
}
