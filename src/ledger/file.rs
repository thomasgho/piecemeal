use super::history::{FORMAT, to_json};
use super::{Entry, History, RecordedDecisions, Replay};
use crate::error::{self, Error, Result};
use crate::kernel::{Kernel, Outcome, PROTOCOL};
use crate::plan::Plan;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const APPLICATION_ID: i64 = 0x504d_4c31; // "PML1"
/// How long a command waits for the lock. The one before it may hold it for minutes, while
/// it replays a long history.
const LOCK_WAIT: Duration = Duration::from_secs(600);
const SCHEMA: [&str; 6] = [
    "CREATE TABLE fleet (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  protocol TEXT NOT NULL,
  sources TEXT NOT NULL,
  sinks TEXT NOT NULL,
  catalog TEXT
) STRICT",
    "CREATE TABLE entry (
  revision INTEGER PRIMARY KEY CHECK (revision > 0),
  change TEXT NOT NULL,
  decision TEXT NOT NULL,
  basis TEXT,
  head TEXT NOT NULL
) STRICT",
    "CREATE TRIGGER fleet_update BEFORE UPDATE ON fleet
  BEGIN SELECT RAISE(ABORT, 'the fleet is fixed'); END",
    "CREATE TRIGGER fleet_delete BEFORE DELETE ON fleet
  BEGIN SELECT RAISE(ABORT, 'the fleet is fixed'); END",
    "CREATE TRIGGER entry_update BEFORE UPDATE ON entry
  BEGIN SELECT RAISE(ABORT, 'entries are append-only'); END",
    "CREATE TRIGGER entry_delete BEFORE DELETE ON entry
  BEGIN SELECT RAISE(ABORT, 'entries are append-only'); END",
];

/// Where a command finds its ledger, and the head the ledger must have. Only a head that was
/// noted elsewhere can show that the file was replaced by an older one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFile {
    pub path: PathBuf,
    pub expected_head: Option<String>,
}

impl LedgerFile {
    fn check_head(&self, history: &History) -> Result<()> {
        match &self.expected_head {
            Some(expected) if *expected != history.head => error::ledger(format!(
                "the ledger has head {}, not the expected one",
                history.head
            )),
            _ => Ok(()),
        }
    }
}

/// Reads the recorded history without asking the kernel about it.
pub fn read_unverified(ledger: &LedgerFile) -> Result<History> {
    // Opened for writing if possible, so that SQLite can undo an interrupted write.
    let mut connection = connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .or_else(|_| connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
    let snapshot = connection.transaction().map_err(Error::ledger)?;
    let history = read_history(&snapshot)?.ok_or_else(|| Error::ledger("the ledger is empty"))?;
    ledger.check_head(&history)?;
    Ok(history)
}

/// Reads the recorded history and the state it leaves, once the kernel has decided every
/// entry as it was recorded.
pub fn read_verified(kernel: &Kernel, ledger: &LedgerFile) -> Result<(History, Outcome)> {
    let history = read_unverified(ledger)?;
    match history.replay(kernel)? {
        Replay::Consistent(outcome) => Ok((history, outcome)),
        Replay::Invalid(reason) => error::ledger(format!("the ledger does not replay: {reason}")),
    }
}

/// Decides a plan on top of a ledger without recording it.
pub fn preview(kernel: &Kernel, ledger: &LedgerFile, plan: &Plan) -> Result<RecordedDecisions> {
    let history = read_unverified(ledger)?;
    Ok(RecordedDecisions {
        baseline: history.entries.len(),
        decisions: history.decide_plan(kernel, plan)?,
        head: history.head,
    })
}

/// Decides a plan on top of a ledger and records every step, or none if one cannot be
/// decided. With `create` the ledger must be new, and without it the ledger must exist.
pub fn record(
    kernel: &Kernel,
    ledger: &LedgerFile,
    plan: &Plan,
    create: bool,
) -> Result<RecordedDecisions> {
    let path = &ledger.path;
    if path.as_os_str().is_empty() {
        return error::invalid("the ledger needs a file name");
    }
    if create {
        create_private(path)?;
    } else if !path.exists() {
        return error::invalid("there is no ledger here; pass --create to start one");
    }
    let file = file_id(path)?;
    let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // The write lock is held while the kernel runs, so that commands wait for each other.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::ledger)?;
    let mut history = match (read_history(&transaction)?, create) {
        (Some(history), false) => history,
        (None, true) => {
            let catalog = plan.context.as_ref().map(|context| context.catalog.clone());
            let history = History::start(plan.sources.clone(), plan.sinks.clone(), catalog)?;
            initialize(&transaction, &history)?;
            history
        }
        (Some(_), true) => return error::invalid("the ledger already exists"),
        (None, false) => return error::invalid("the ledger is empty; pass --create to start it"),
    };
    ledger.check_head(&history)?;
    if file_id(path)? != file {
        return error::ledger("the ledger was replaced meanwhile. Try again");
    }
    let baseline = history.entries.len();
    let decisions = history.decide_plan(kernel, plan)?;
    for (change, decision) in plan.steps.iter().zip(&decisions) {
        let entry = Entry {
            change: change.clone(),
            decision: decision.clone(),
            basis: plan.basis(),
        };
        insert_entry(&transaction, &mut history, entry)?;
    }
    transaction.commit().map_err(Error::ledger)?;
    Ok(RecordedDecisions {
        baseline,
        decisions,
        head: history.head,
    })
}

/// Runs `action` with the ledger's write lock held, if the ledger still has this head. This
/// is how another file is put in its place: a process that was waiting to write then finds
/// the file replaced.
pub fn with_lock_at_head<T>(
    path: &Path,
    head: &str,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let file = file_id(path)?;
    let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::ledger)?;
    match last_entry(&transaction)? {
        Some((_, last)) if last == head && file_id(path)? == file => action(),
        _ => error::ledger("the ledger was written to meanwhile. Try again"),
    }
}

pub(super) fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
    // SQLite gives an empty name, ":memory:" and "file:" names meanings of their own.
    if path.as_os_str().is_empty() {
        return error::invalid("the ledger needs a file name");
    }
    let path = std::path::absolute(path).map_err(Error::ledger)?;
    let connection = Connection::open_with_flags(path, flags).map_err(Error::ledger)?;
    connection.busy_timeout(LOCK_WAIT).map_err(Error::ledger)?;
    Ok(connection)
}

/// The device and inode of the file a path leads to.
pub(super) fn file_id(path: &Path) -> Result<(u64, u64)> {
    let file = fs::metadata(path).map_err(Error::ledger)?;
    Ok((file.dev(), file.ino()))
}

/// Creates an empty file for a ledger, if there is no file. It says who can reach what, so
/// only its owner may read it.
pub(super) fn create_private(path: &Path) -> Result<()> {
    let mut options = OpenOptions::new();
    match options.write(true).create_new(true).mode(0o600).open(path) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => error::ledger(error),
        _ => Ok(()),
    }
}

/// False for an empty file. A file that holds anything else is an error.
pub(super) fn is_ledger(connection: &Connection) -> Result<bool> {
    let pragma = |name: &str| {
        connection
            .query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
            .map_err(Error::ledger)
    };
    let tables: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .map_err(Error::ledger)?;
    let format = (pragma("application_id")?, pragma("user_version")?);
    if format == (0, 0) && tables == 0 {
        return Ok(false);
    }
    if format != (APPLICATION_ID, i64::from(FORMAT)) {
        return error::ledger("not a ledger this version can read");
    }
    Ok(true)
}

/// Creates the tables of a history that has no entries yet.
pub(super) fn initialize(transaction: &Connection, history: &History) -> Result<()> {
    transaction
        .execute_batch(&SCHEMA.join(";\n"))
        .map_err(Error::ledger)?;
    transaction
        .pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(Error::ledger)?;
    transaction
        .pragma_update(None, "user_version", FORMAT)
        .map_err(Error::ledger)?;
    transaction
        .execute(
            "INSERT INTO fleet (id, protocol, sources, sinks, catalog) VALUES (1, ?1, ?2, ?3, ?4)",
            (
                PROTOCOL,
                to_json(&history.sources)?,
                to_json(&history.sinks)?,
                &history.catalog,
            ),
        )
        .map_err(Error::ledger)?;
    Ok(())
}

/// Refuses a ledger whose tables or triggers are not exactly those `initialize` creates.
/// Without the triggers an entry could be rewritten.
fn check_schema(connection: &Connection) -> Result<()> {
    let objects: Vec<(String, Option<String>)> = connection
        .prepare("SELECT name, sql FROM sqlite_schema")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(Error::ledger)?;
    // SQLite keeps the "sqlite_" prefix for its own tables, such as statistics.
    let mut schema: Vec<String> = objects
        .into_iter()
        .filter(|(name, _)| !name.starts_with("sqlite_"))
        .map(|(_, sql)| sql.unwrap_or_default())
        .collect();
    schema.sort();
    let mut expected = SCHEMA.map(String::from);
    expected.sort();
    if schema != expected {
        return error::ledger("the ledger's tables or triggers were changed");
    }
    Ok(())
}

/// Reads the whole history, or none from an empty file.
pub(super) fn read_history(connection: &Connection) -> Result<Option<History>> {
    if !is_ledger(connection)? {
        return Ok(None);
    }
    check_schema(connection)?;
    let (protocol, sources, sinks, catalog): (String, String, String, Option<String>) = connection
        .query_row(
            "SELECT protocol, sources, sinks, catalog FROM fleet",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(Error::ledger)?;
    let mut history = History::start(
        serde_json::from_str(&sources).map_err(Error::ledger)?,
        serde_json::from_str(&sinks).map_err(Error::ledger)?,
        catalog,
    )?;
    history.protocol = protocol;
    history.head = history.first_head()?;
    read_new_entries(connection, &mut history)?;
    Ok(Some(history))
}

/// Adds the entries that the file holds beyond those of `history`. Each must hash to the
/// head stored with it. The earlier entries are not read again.
pub(super) fn read_new_entries(connection: &Connection, history: &mut History) -> Result<()> {
    let mut statement = connection
        .prepare(
            "SELECT revision, change, decision, basis, head FROM entry
             WHERE revision > ?1 ORDER BY revision",
        )
        .map_err(Error::ledger)?;
    let rows = statement
        .query_map([history.entries.len() as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(Error::ledger)?;
    for row in rows {
        let (revision, change, decision, basis, head) = row.map_err(Error::ledger)?;
        let read = |text: &String| serde_json::from_str(text).map_err(Error::ledger);
        history.push(Entry {
            change: serde_json::from_str(&change).map_err(Error::ledger)?,
            decision: serde_json::from_str(&decision).map_err(Error::ledger)?,
            basis: basis.as_ref().map(read).transpose()?,
        })?;
        if revision != history.entries.len() as i64 || head != history.head {
            return error::ledger(format!(
                "revision {revision} does not match its recorded head"
            ));
        }
    }
    Ok(())
}

/// Adds an entry to the history and to the file, with the head it leads to.
pub(super) fn insert_entry(
    transaction: &Connection,
    history: &mut History,
    entry: Entry,
) -> Result<()> {
    let (change, decision) = (to_json(&entry.change)?, to_json(&entry.decision)?);
    let basis = entry.basis.as_ref().map(to_json).transpose()?;
    history.push(entry)?;
    let revision = history.entries.len() as i64;
    let inserted = transaction
        .execute(
            "INSERT INTO entry (revision, change, decision, basis, head)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (revision, change, decision, basis, &history.head),
        )
        .map_err(Error::ledger)?;
    match inserted {
        1 => Ok(()),
        _ => error::ledger("the entry was not stored"),
    }
}

/// The last revision in the file and its head.
pub(super) fn last_entry(connection: &Connection) -> Result<Option<(usize, String)>> {
    connection
        .query_row(
            "SELECT revision, head FROM entry ORDER BY revision DESC LIMIT 1",
            [],
            |row| Ok((row.get::<_, i64>(0)? as usize, row.get(1)?)),
        )
        .optional()
        .map_err(Error::ledger)
}
