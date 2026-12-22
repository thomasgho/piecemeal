use super::args::Served;
use super::state::{StateDirectory, owner};
use super::{InFile, print, read_catalog};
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
    served: &Served,
    file: &Path,
    digest: Option<&str>,
    sink: &str,
    reason: &str,
) -> Result<ExitCode> {
    let bytes = fs::read(file).map_err(Error::invalid).in_file(file)?;
    let found: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if digest.is_some_and(|digest| digest != found) {
        return error::invalid(format!("this is another file: its SHA-256 is {found}"))
            .in_file(file);
    }
    let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
        return error::invalid("the file needs a plain name").in_file(file);
    };
    let state = StateDirectory::open(&served.state)?;
    let directory = state.released_for(sink);
    if directory.is_symlink() {
        let link = "this is a link, and could lead to what another sink is served";
        return error::invalid(link).in_file(&directory);
    }
    let release = Release {
        name: name.to_string(),
        digest: found.clone(),
        sink: sink.to_string(),
        by: owner(state.path())?,
        reason: reason.to_string(),
    };
    let catalog = read_catalog(&served.catalog)?;
    let adapter =
        Adapter::open(Kernel::bundled()?, catalog, state.ledger()).in_file(state.path())?;
    let revision = openshell::release(&adapter, &release).in_file(state.path())?;

    let place = directory.join(&found).join(name);
    write_whole(&place, &bytes)
        .map_err(Error::ledger)
        .in_file(&place)
        .map_err(|error| {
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
