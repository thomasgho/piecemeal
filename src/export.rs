//! Exports: selected files of a store at one commit, copied where nothing changes them,
//! with a manifest that says exactly which bytes they are. A person reviews an export and
//! approves it by the manifest's digest, so what is released is what was looked at.

use crate::error::{self, Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const MANIFEST: &str = "manifest.json";
const FILES: &str = "files";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// What an export holds. History, symbolic links, submodules and file modes are left out:
/// none of them was reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    version: u32,
    /// The store the files were taken from, by its name in the catalog.
    pub store: String,
    /// Where the store's repository was read from.
    pub repository: String,
    /// The commit, by its full object id.
    pub commit: String,
    /// The files, in the order of their paths.
    pub files: Vec<File>,
}

fn sha256(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
}

impl Manifest {
    fn text(&self) -> String {
        serde_json::to_string(self).expect("a manifest is plain data")
    }

    /// Identifies the export's bytes: the store, the commit, and every file's path, size
    /// and content.
    pub fn digest(&self) -> String {
        format!("sha256:{}", sha256(self.text().as_bytes()))
    }

    /// The export's name, which follows from its digest.
    pub fn id(&self) -> String {
        format!("exp_{}", &sha256(self.text().as_bytes())[..12])
    }
}

/// Runs git with only the configuration of the repository, without the settings of the user,
/// and without asking the user anything.
fn git(args: &[&OsStr]) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    let inherited = std::env::vars_os().map(|(name, _)| name);
    for name in inherited.filter(|name| name.as_encoded_bytes().starts_with(b"GIT_")) {
        command.env_remove(name);
    }
    let ran = command
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Error::invalid(format!("git could not be run: {error}")))?;
    match ran.status.success() {
        true => Ok(ran.stdout),
        false => error::invalid(String::from_utf8_lossy(&ran.stderr).trim().to_string()),
    }
}

fn git_in(repository: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let git_dir = [OsStr::new("--git-dir"), repository.as_os_str()];
    let args = args.iter().map(OsStr::new);
    git(&git_dir.into_iter().chain(args).collect::<Vec<_>>())
}

/// The path, if it is relative and does not lead out of its directory.
fn relative_path(path: &str) -> Result<&Path> {
    let given = Path::new(path);
    let named = |part: Component| matches!(part, Component::Normal(_));
    match !path.is_empty() && given.components().all(named) {
        true => Ok(given),
        false => error::invalid(format!("{path} is not a path inside the repository")),
    }
}

/// Reads one file of a commit. Only a regular file is taken: a symbolic link or a
/// submodule names bytes that are somewhere else.
fn read_committed_file(repository: &Path, commit: &str, path: &str) -> Result<Vec<u8>> {
    relative_path(path)?;
    let listed = git_in(repository, &["ls-tree", "-z", commit, "--", path])?;
    let listed = String::from_utf8_lossy(&listed);
    let entry = listed.trim_end_matches('\0');
    let regular = ["100644 blob ", "100755 blob "];
    let Some(rest) = regular.iter().find_map(|kind| entry.strip_prefix(kind)) else {
        return error::invalid(format!("{path} is not a regular file of {commit}"));
    };
    let (object, name) = rest.split_once('\t').unwrap_or((rest, ""));
    if name != path {
        return error::invalid(format!("{path} is not a regular file of {commit}"));
    }
    git_in(repository, &["cat-file", "blob", object])
}

fn is_object_id(text: &str) -> bool {
    let hex = text
        .bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    hex && [40, 64].contains(&text.len())
}

/// Writes a file whole or not at all, replacing one that is there.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    let unfinished = parent.join(format!(".unfinished-{}", std::process::id()));
    let written = fs::create_dir_all(parent).and_then(|()| {
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(0o444))?;
        file.sync_all()?;
        fs::rename(&unfinished, path)?;
        fs::File::open(parent)?.sync_all()
    });
    written.map_err(|error| {
        let _ = fs::remove_file(&unfinished);
        Error::ledger(format!("{}: {error}", path.display()))
    })
}

/// Copies the files of a commit into a new export under `exports` and writes its
/// manifest. An export that is there already is checked and left as it is.
pub fn prepare(
    exports: &Path,
    store: &str,
    repository: &str,
    commit: &str,
    paths: &[String],
) -> Result<Manifest> {
    if !is_object_id(commit) {
        return error::invalid("a commit is named by its full object id");
    }
    if paths.is_empty() {
        return error::invalid("an export holds at least one file");
    }
    let failed = |error: std::io::Error| Error::ledger(format!("{}: {error}", exports.display()));
    fs::create_dir_all(exports).map_err(failed)?;
    // The repository is copied first, so that what is read is one state of it. The copy is
    // made as from another machine, which has git check every object against its name.
    let copy = exports.join(format!(".fetch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&copy);
    let cloning = [
        "clone",
        "--quiet",
        "--bare",
        "--no-tags",
        "--no-local",
        "--",
        repository,
    ];
    let mut cloning: Vec<&OsStr> = cloning.iter().map(OsStr::new).collect();
    cloning.push(copy.as_os_str());
    let read = git(&cloning).and_then(|_| read_files(&copy, store, repository, commit, paths));
    let _ = fs::remove_dir_all(&copy);
    let (manifest, contents) = read?;
    let directory = exports.join(manifest.id());
    if directory.join(MANIFEST).exists() {
        let there = inspect(exports, &manifest.id())?;
        return match there == manifest {
            true => Ok(manifest),
            false => error::ledger(format!("another export is already named {}", there.id())),
        };
    }
    // The manifest comes last. Without one there is no export yet.
    for (file, content) in manifest.files.iter().zip(&contents) {
        write_atomically(&directory.join(FILES).join(&file.path), content)?;
    }
    write_atomically(&directory.join(MANIFEST), manifest.text().as_bytes())?;
    Ok(manifest)
}

fn read_files(
    repository: &Path,
    store: &str,
    origin: &str,
    commit: &str,
    paths: &[String],
) -> Result<(Manifest, Vec<Vec<u8>>)> {
    git_in(
        repository,
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
    )
    .map_err(|_| Error::invalid(format!("{commit} is not a commit of {origin}")))?;
    let mut paths = paths.to_vec();
    paths.sort();
    paths.dedup();
    let mut files = Vec::new();
    let mut contents = Vec::new();
    for path in paths {
        let content = read_committed_file(repository, commit, &path)?;
        files.push(File {
            size: content.len() as u64,
            sha256: sha256(&content),
            path,
        });
        contents.push(content);
    }
    let manifest = Manifest {
        version: 1,
        store: store.to_string(),
        repository: origin.to_string(),
        commit: commit.to_string(),
        files,
    };
    Ok((manifest, contents))
}

/// Where an export's file is kept.
fn path_of(exports: &Path, id: &str, file: &File) -> PathBuf {
    exports.join(id).join(FILES).join(&file.path)
}

/// Reads an export's file, which must still be what the manifest says.
fn read_unchanged(exports: &Path, id: &str, listed: &File) -> Result<Vec<u8>> {
    relative_path(&listed.path)?;
    let content = fs::read(path_of(exports, id, listed)).map_err(Error::ledger)?;
    if content.len() as u64 != listed.size || sha256(&content) != listed.sha256 {
        return error::ledger(format!(
            "{} of {id} is not the file that was exported",
            listed.path
        ));
    }
    Ok(content)
}

/// Reads an export's manifest and checks that it is the export of that name and that
/// every file is still what the manifest says.
pub fn inspect(exports: &Path, id: &str) -> Result<Manifest> {
    let named = id.strip_prefix("exp_").is_some_and(is_alphanumeric);
    if !named {
        return error::invalid(format!("{id} is not the name of an export"));
    }
    let directory = exports.join(id);
    let text = fs::read(directory.join(MANIFEST))
        .map_err(|_| Error::invalid(format!("there is no export {id}")))?;
    let manifest: Manifest = serde_json::from_slice(&text).map_err(|error| {
        Error::ledger(format!("{id} has no manifest that can be read: {error}"))
    })?;
    if manifest.id() != id {
        return error::ledger(format!("{id} holds the manifest of {}", manifest.id()));
    }
    for listed in &manifest.files {
        read_unchanged(exports, id, listed)?;
    }
    Ok(manifest)
}

fn is_alphanumeric(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// The regular files under a directory, by their paths in it. None if there is anything else
/// but directories, such as a link, which would serve what is somewhere else.
fn list_regular_files(directory: &Path) -> std::io::Result<Option<BTreeSet<PathBuf>>> {
    let (mut found, mut open) = (BTreeSet::new(), vec![PathBuf::new()]);
    while let Some(inner) = open.pop() {
        // Joined with nothing, the path would end in a slash and follow a link.
        let here = match inner.as_os_str().is_empty() {
            true => directory.to_path_buf(),
            false => directory.join(&inner),
        };
        if !fs::symlink_metadata(&here)?.is_dir() {
            return Ok(None);
        }
        for entry in fs::read_dir(&here)? {
            let entry = entry?;
            let (kind, path) = (entry.file_type()?, inner.join(entry.file_name()));
            match (kind.is_dir(), kind.is_file()) {
                (true, _) => open.push(path),
                (_, true) => _ = found.insert(path),
                _ => return Ok(None),
            }
        }
    }
    Ok(Some(found))
}

/// Whether a directory holds the files of an export and nothing else.
fn holds_exactly(directory: &Path, manifest: &Manifest) -> bool {
    let listed: BTreeSet<PathBuf> = manifest
        .files
        .iter()
        .map(|file| file.path.clone().into())
        .collect();
    let same = |file: &File| {
        let there = fs::read(directory.join(&file.path));
        there.is_ok_and(|bytes| sha256(&bytes) == file.sha256)
    };
    matches!(list_regular_files(directory), Ok(Some(found)) if found == listed)
        && manifest.files.iter().all(same)
}

/// Removes whatever is at a path, and not what a link there leads to.
fn remove_any(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(there) if there.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
}

/// Fails if files could not be put in the directory that serves a sink, before a release is
/// recorded: one that is a link leads out of its sink's place, and one on another file system
/// than the directory it is in cannot be changed in one step.
pub fn check_served(directory: &Path) -> Result<()> {
    let found = match fs::symlink_metadata(directory) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        found => found.map_err(Error::ledger)?,
    };
    if !found.is_dir() {
        return error::invalid("this is not a directory. Remove it, and releases are put in one");
    }
    let beside = fs::metadata(directory.parent().unwrap_or(directory)).map_err(Error::ledger)?;
    match beside.dev() == found.dev() {
        true => Ok(()),
        false => error::invalid(
            "this is on another file system than the directory it is in. Mount that one instead",
        ),
    }
}

/// Puts the files of the export with a digest where what was released is served from,
/// under its name. What is served is the bytes that were checked and nothing else: they are
/// laid out beside that directory first, and take the place of whatever was there.
///
/// One caller at a time. If it is cut short nothing or the old files may be served until it
/// runs again.
pub fn publish(exports: &Path, id: &str, digest: &str, released: &Path) -> Result<()> {
    let manifest = inspect(exports, id)?;
    if manifest.digest() != digest {
        return error::invalid(format!("{digest} is not the digest of {id}"));
    }
    let directory = released.join(id);
    let failed = |error: std::io::Error| Error::ledger(format!("{}: {error}", directory.display()));
    let synced = || fs::File::open(released)?.sync_all();
    let beside = released.parent().unwrap_or(released);
    let (ready, replaced) = (beside.join(".ready"), beside.join(".replaced"));
    // What an earlier run left, before anything else.
    remove_any(&ready)
        .and_then(|()| remove_any(&replaced))
        .map_err(failed)?;
    if holds_exactly(&directory, &manifest) {
        return synced().map_err(failed);
    }
    fs::create_dir_all(released).map_err(failed)?;
    for listed in &manifest.files {
        let content = read_unchanged(exports, id, listed)?;
        write_atomically(&ready.join(&listed.path), &content)?;
    }
    let aside = match fs::rename(&directory, &replaced) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        moved => moved,
    };
    aside
        .and_then(|()| fs::rename(&ready, &directory))
        .and_then(|()| synced())
        .map_err(failed)?;
    remove_any(&replaced).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::{inspect, prepare, publish};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(directory: &Path, args: &[&str]) -> String {
        let ran = Command::new("git")
            .current_dir(directory)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        String::from_utf8(ran.stdout).unwrap().trim().to_string()
    }

    /// A repository with a note, a secret, a link to the secret and a second commit.
    fn repository(name: &str) -> (PathBuf, String) {
        let scratch = std::env::temp_dir().join(format!("piecemeal-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        let work = scratch.join("work");
        fs::create_dir_all(work.join("docs")).unwrap();
        git(&work, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(work.join("docs/notes.md"), "release notes\n").unwrap();
        fs::write(work.join("secret.txt"), "canary\n").unwrap();
        std::os::unix::fs::symlink("secret.txt", work.join("link")).unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "--quiet", "-m", "first"]);
        let commit = git(&work, &["rev-parse", "HEAD"]);
        fs::write(work.join("docs/notes.md"), "later notes\n").unwrap();
        git(&work, &["commit", "--quiet", "-am", "second"]);
        (scratch, commit)
    }

    #[test]
    fn an_export_holds_the_files_of_one_commit_and_says_which() {
        let (scratch, commit) = repository("export");
        let (exports, work) = (scratch.join("exports"), scratch.join("work"));
        let work = work.to_str().unwrap();
        let paths = ["docs/notes.md".to_string()];
        let manifest = prepare(&exports, "docs", work, &commit, &paths).unwrap();
        let id = manifest.id();
        assert!(id.starts_with("exp_") && id.len() == 16);
        assert_eq!(manifest.files[0].size, 14);
        let kept = exports.join(&id).join("files/docs/notes.md");
        // The file is the one of that commit, not of the branch.
        assert_eq!(fs::read_to_string(&kept).unwrap(), "release notes\n");
        assert_eq!(inspect(&exports, &id).unwrap(), manifest);
        // Preparing it again gives the same export, and another file another one.
        assert_eq!(
            prepare(&exports, "docs", work, &commit, &paths).unwrap(),
            manifest
        );
        let both = ["secret.txt".to_string(), "docs/notes.md".to_string()];
        let other = prepare(&exports, "docs", work, &commit, &both).unwrap();
        assert_ne!(other.digest(), manifest.digest());
        assert_eq!(other.files[0].path, "docs/notes.md");

        let released = scratch.join("released");
        let digest = manifest.digest();
        assert!(publish(&exports, &id, "sha256:00", &released).is_err());
        assert!(!released.exists());
        publish(&exports, &id, &digest, &released).unwrap();
        let served = released.join(&id).join("docs/notes.md");
        assert_eq!(fs::read_to_string(&served).unwrap(), "release notes\n");
        // What is there already, such as half of a file, does not stay.
        fs::remove_file(&served).unwrap();
        fs::write(&served, "rel").unwrap();
        fs::write(released.join(&id).join("more.txt"), "canary\n").unwrap();
        publish(&exports, &id, &digest, &released).unwrap();
        assert_eq!(fs::read_to_string(&served).unwrap(), "release notes\n");
        for place in [served.parent().unwrap(), &released.join(&id), &released] {
            assert_eq!(fs::read_dir(place).unwrap().count(), 1);
        }
        // A link serves what is somewhere else, whatever it leads to now.
        let outside = scratch.join("outside");
        fs::rename(served.parent().unwrap(), &outside).unwrap();
        std::os::unix::fs::symlink(&outside, served.parent().unwrap()).unwrap();
        for left in [".ready", ".replaced"] {
            fs::create_dir(scratch.join(left)).unwrap();
            fs::write(scratch.join(left).join("more.txt"), "canary\n").unwrap();
        }
        publish(&exports, &id, &digest, &released).unwrap();
        let parent = fs::symlink_metadata(served.parent().unwrap()).unwrap();
        assert!(parent.is_dir() && fs::read_dir(&released).unwrap().count() == 1);
        assert_eq!(fs::read_dir(released.join(&id)).unwrap().count(), 1);
        // So does a link in the place of the file, though the bytes are right.
        fs::copy(&served, scratch.join("same.md")).unwrap();
        fs::remove_file(&served).unwrap();
        std::os::unix::fs::symlink(scratch.join("same.md"), &served).unwrap();
        publish(&exports, &id, &digest, &released).unwrap();
        assert!(fs::symlink_metadata(&served).unwrap().is_file());
        // So does one in the place of the whole export, or a file there.
        let directory = released.join(&id);
        fs::rename(&directory, scratch.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(scratch.join("elsewhere"), &directory).unwrap();
        publish(&exports, &id, &digest, &released).unwrap();
        assert!(fs::symlink_metadata(&directory).unwrap().is_dir());
        fs::remove_dir_all(&directory).unwrap();
        fs::write(&directory, "canary\n").unwrap();
        publish(&exports, &id, &digest, &released).unwrap();
        assert_eq!(fs::read_to_string(&served).unwrap(), "release notes\n");
        assert!(!scratch.join(".ready").exists() && !scratch.join(".replaced").exists());
        // What is served rightly is left alone.
        let inode = |path: &Path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap());
        let before = inode(&served);
        publish(&exports, &id, &digest, &released).unwrap();
        assert_eq!(inode(&served), before);
        // Nothing is left beside the exports, and the manifest of one is not another's.
        assert_eq!(fs::read_dir(&exports).unwrap().count(), 2);
        let kept_manifest = exports.join(&id).join("manifest.json");
        let own = fs::read(&kept_manifest).unwrap();
        fs::remove_file(&kept_manifest).unwrap();
        fs::copy(
            exports.join(other.id()).join("manifest.json"),
            &kept_manifest,
        )
        .unwrap();
        let swapped = publish(&exports, &id, &other.digest(), &released).unwrap_err();
        assert!(
            swapped.to_string().contains("holds the manifest of"),
            "{swapped}"
        );
        fs::remove_file(&kept_manifest).unwrap();
        fs::write(&kept_manifest, own).unwrap();
        // An export that was cut short has no manifest, and is prepared again.
        fs::remove_file(exports.join(&id).join("manifest.json")).unwrap();
        fs::remove_file(&kept).unwrap();
        assert!(inspect(&exports, &id).is_err());
        assert_eq!(
            prepare(&exports, "docs", work, &commit, &paths).unwrap(),
            manifest
        );
        assert_eq!(inspect(&exports, &id).unwrap(), manifest);

        for (commit, path, reason) in [
            (&commit[..12], "docs/notes.md", "full object id"),
            (commit.as_str(), "link", "not a regular file"),
            (commit.as_str(), "docs", "not a regular file"),
            (commit.as_str(), "missing", "not a regular file"),
            (commit.as_str(), "../work/secret.txt", "not a path inside"),
            (commit.as_str(), "/etc/passwd", "not a path inside"),
            (&"0".repeat(40), "docs/notes.md", "is not a commit"),
        ] {
            let refused = prepare(&exports, "docs", work, commit, &[path.to_string()]);
            let refused = refused.unwrap_err().to_string();
            assert!(refused.contains(reason), "{path}: {refused}");
        }
        assert!(inspect(&exports, "exp_000000000000").is_err());
        assert!(inspect(&exports, "../exports").is_err());

        // A file that was changed since is not the one that was exported.
        let mut open = fs::metadata(&kept).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut open, 0o644);
        fs::set_permissions(&kept, open).unwrap();
        fs::write(&kept, "release notes!\n").unwrap();
        let changed = inspect(&exports, &id).unwrap_err().to_string();
        assert!(
            changed.contains("not the file that was exported"),
            "{changed}"
        );
        let _ = fs::remove_dir_all(&scratch);
    }
}
