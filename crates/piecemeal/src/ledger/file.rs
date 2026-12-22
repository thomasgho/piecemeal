use super::history::to_json;
use super::{Entry, History};
use crate::error::{self, Error, Result};
use crate::kernel::PROTOCOL;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const APPLICATION_ID: i64 = 0x504d_4c31; // "PML1"
const FORMAT: i64 = 1;
const LOCK_WAIT: Duration = Duration::from_secs(1);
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFile {
    pub path: PathBuf,
    pub expected_head: Option<String>,
}

impl LedgerFile {
    pub fn check_head(&self, head: &str) -> Result<()> {
        match &self.expected_head {
            Some(expected) if expected != head => {
                error::ledger(format!("the ledger has head {head}, not the expected one"))
            }
            _ => Ok(()),
        }
    }
}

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
    // SQLite gives "", ":memory:" and "file:" names special meanings.
    if path.as_os_str().is_empty() {
        return error::invalid("the ledger needs a file name");
    }
    let path = std::path::absolute(path).map_err(Error::ledger)?;
    let connection = Connection::open_with_flags(path, flags).map_err(Error::ledger)?;
    connection.busy_timeout(LOCK_WAIT).map_err(Error::ledger)?;
    Ok(connection)
}

pub(super) fn file_id(path: &Path) -> Result<(u64, u64)> {
    let file = fs::metadata(path).map_err(Error::ledger)?;
    Ok((file.dev(), file.ino()))
}

pub(super) fn create_private(path: &Path) -> Result<()> {
    let mut options = OpenOptions::new();
    match options.write(true).create_new(true).mode(0o600).open(path) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => error::ledger(error),
        _ => Ok(()),
    }
}

pub(super) fn is_ledger(connection: &Connection) -> Result<bool> {
    let pragma = |name: &str| {
        connection
            .query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
            .map_err(Error::ledger)
    };
    let tables: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .map_err(Error::ledger)?;
    let (application, format) = (pragma("application_id")?, pragma("user_version")?);
    if (application, format) == (0, 0) && tables == 0 {
        return Ok(false);
    }
    if application != APPLICATION_ID {
        return error::ledger("not a ledger");
    }
    if format != FORMAT {
        return error::ledger(format!(
            "a ledger of format {format}, and this version of piecemeal reads format {FORMAT} only"
        ));
    }
    Ok(true)
}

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

pub(super) fn read_history(connection: &Connection) -> Result<Option<History>> {
    if !is_ledger(connection)? {
        return Ok(None);
    }
    let (protocol, sources, sinks, catalog): (String, String, String, Option<String>) = connection
        .query_row(
            "SELECT protocol, sources, sinks, catalog FROM fleet",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(Error::ledger)?;
    if protocol != PROTOCOL {
        return error::ledger(format!("the ledger was written for {protocol}"));
    }
    let mut history = History::start(
        serde_json::from_str(&sources).map_err(Error::ledger)?,
        serde_json::from_str(&sinks).map_err(Error::ledger)?,
        catalog,
    )?;
    read_new_entries(connection, &mut history)?;
    Ok(Some(history))
}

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
        history.push(Entry {
            change: serde_json::from_str(&change).map_err(Error::ledger)?,
            decision: serde_json::from_str(&decision).map_err(Error::ledger)?,
            basis: basis
                .as_ref()
                .map(|text| serde_json::from_str(text).map_err(Error::ledger))
                .transpose()?,
        })?;
        if revision != history.entries.len() as i64 || head != history.head {
            return error::ledger(format!(
                "revision {revision} does not match its recorded head"
            ));
        }
    }
    Ok(())
}

pub(super) fn insert_last_entry(connection: &Connection, history: &History) -> Result<()> {
    let Some(entry) = history.entries.last() else {
        return Ok(());
    };
    let inserted = connection
        .execute(
            "INSERT INTO entry (revision, change, decision, basis, head)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                history.entries.len() as i64,
                to_json(&entry.change)?,
                to_json(&entry.decision)?,
                entry.basis.as_ref().map(to_json).transpose()?,
                &history.head,
            ),
        )
        .map_err(Error::ledger)?;
    match inserted {
        1 => Ok(()),
        _ => error::ledger("the entry was not stored"),
    }
}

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
