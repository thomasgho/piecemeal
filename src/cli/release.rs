use super::args::ServedArgs;
use super::state::{StateDirectory, owner};
use super::{in_file, print, read_catalog};
use piecemeal::Kernel;
use piecemeal::error::{self, Error, Result};
use piecemeal::openshell::{self, Adapter, Release};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::ExitCode;

pub(super) fn release(
    served: &ServedArgs,
    file: &Path,
    digest: Option<&str>,
    sink: &str,
    reason: &str,
) -> Result<ExitCode> {
    let bytes = in_file(file, fs::read(file).map_err(Error::invalid))?;
    let found: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest.is_some_and(|digest| digest != found) {
        let other = error::invalid(format!("this is another file: its SHA-256 is {found}"));
        return in_file(file, other);
    }
    let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
        return in_file(file, error::invalid("the file needs a plain name"));
    };
    let state = StateDirectory::open(&served.state)?;
    let directory = state.released_for(sink);
    if directory.is_symlink() {
        let link = error::invalid("this is a link, and could lead to what another sink is served");
        return in_file(&directory, link);
    }
    let release = Release {
        name: name.to_string(),
        digest: found.clone(),
        sink: sink.to_string(),
        by: owner(state.path())?,
        reason: reason.to_string(),
    };
    let catalog = read_catalog(&served.catalog)?;
    let opened = Adapter::open(Kernel::bundled()?, catalog, state.ledger());
    let adapter = in_file(state.path(), opened)?;
    let revision = in_file(state.path(), openshell::release(&adapter, &release))?;

    let place = directory.join(&found).join(name);
    in_file(&place, write_whole(&place, &bytes).map_err(Error::ledger)).map_err(|error| {
        error.context("the release is recorded but not served yet. Run this again to serve it")
    })?;
    let recorded = match revision {
        Some(revision) => format!("revision {revision}"),
        None => "it was released before".into(),
    };
    print(format!(
        "Released {} for {sink} · {recorded}\nServe {} where the catalog says releases for {sink} \
         are. Nothing was sent.",
        place.display(),
        directory.display()
    ))
}

fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(directory)?;
    let mut builder = tempfile::Builder::new();
    let read_only = fs::Permissions::from_mode(0o444);
    let mut file = builder.permissions(read_only).tempfile_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    fs::File::open(directory)?.sync_all()
}
