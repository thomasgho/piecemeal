use super::file::{
    connect, create_private, file_id, initialize, insert_last_entry, is_ledger, last_entry,
    read_history, read_new_entries,
};
use super::history::to_json;
use super::{Entry, History};
use crate::catalog::{Catalog, PUBLIC, ReleasePoint, release_violation};
use crate::error::{self, Error, Result};
use crate::graph::{Change, Edge};
use crate::kernel::{Decision, Kernel, Session};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

pub struct OpenLedger {
    connection: Connection,
    history: History,
    session: Session,
    file: (u64, u64),
    release_points: Vec<ReleasePoint>,
    is_writing: bool,
}

fn execute(connection: &Connection, statement: &str) -> Result<()> {
    connection.execute_batch(statement).map_err(Error::ledger)
}

impl OpenLedger {
    pub fn open(kernel: &Kernel, path: &Path) -> Result<Self> {
        if !path.exists() {
            return error::ledger("there is no ledger here");
        }
        // Taken before opening, so that `begin` notices a file swapped in between.
        let file = file_id(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .or_else(|_| connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
        let snapshot = connection.transaction().map_err(Error::ledger)?;
        let history = read_history(&snapshot)?;
        drop(snapshot);
        match history {
            Some(history) => Self::with_history(kernel, connection, file, history),
            None => error::ledger("the ledger is empty"),
        }
    }

    pub fn create(
        kernel: &Kernel,
        path: &Path,
        sources: Vec<String>,
        sinks: Vec<String>,
        catalog: Option<String>,
    ) -> Result<Self> {
        create_private(path)?;
        let file = file_id(path)?;
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        execute(&connection, "BEGIN IMMEDIATE")?;
        if is_ledger(&connection)? || file_id(path)? != file {
            return error::ledger("there is a ledger here already");
        }
        let history = History::start(sources, sinks, catalog)?;
        initialize(&connection, &history)?;
        let ledger = Self::with_history(kernel, connection, file, history)?;
        Ok(Self {
            is_writing: true,
            ..ledger
        })
    }

    /// A new ledger that is never stored.
    pub fn unsaved(
        kernel: &Kernel,
        sources: Vec<String>,
        sinks: Vec<String>,
        catalog: Option<String>,
    ) -> Result<Self> {
        let connection = Connection::open_in_memory().map_err(Error::ledger)?;
        let history = History::start(sources, sinks, catalog)?;
        Self::with_history(kernel, connection, (0, 0), history)
    }

    fn with_history(
        kernel: &Kernel,
        connection: Connection,
        file: (u64, u64),
        history: History,
    ) -> Result<Self> {
        let mut release_points = Vec::new();
        if let Some(text) = history.catalog() {
            let catalog = Catalog::from_recorded(text)?;
            let sinks = history.sinks.iter().filter(|sink| *sink != PUBLIC);
            if !history.sources.iter().eq(&catalog.sources()) || !sinks.eq(&catalog.sinks()) {
                return error::ledger("the ledger's sources and sinks are not its catalog's");
            }
            release_points = catalog.release_points();
        }
        let session = kernel.start(&history.sources, &history.sinks)?;
        let mut ledger = Self {
            connection,
            history,
            session,
            file,
            release_points,
            is_writing: false,
        };
        ledger.replay_from(0)?;
        Ok(ledger)
    }

    fn replay_from(&mut self, count: usize) -> Result<()> {
        for (index, entry) in self.history.entries.iter().enumerate().skip(count) {
            let decision = self.session.decide(&entry.change)?;
            if decision != entry.decision {
                return error::ledger(format!(
                    "revision {} was recorded as {} and replays as {}",
                    index + 1,
                    to_json(&entry.decision)?,
                    to_json(&decision)?
                ));
            }
        }
        Ok(())
    }

    /// Takes the write lock and catches up. False if the file was replaced or truncated.
    pub fn begin(&mut self, path: &Path) -> Result<bool> {
        execute(&self.connection, "BEGIN IMMEDIATE")?;
        self.is_writing = true;
        if !file_id(path).is_ok_and(|found| found == self.file) {
            return Ok(false);
        }
        let known = self.history.entries.len();
        read_new_entries(&self.connection, &mut self.history)?;
        self.replay_from(known)?;
        let count = self.history.entries.len();
        let expected = (count > 0).then(|| (count, self.history.head.clone()));
        Ok(last_entry(&self.connection)? == expected)
    }

    pub fn commit(&mut self) -> Result<()> {
        self.is_writing = false;
        execute(&self.connection, "COMMIT")
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn into_history(self) -> History {
        self.history
    }

    pub fn head_at(&self, revision: usize) -> Result<Option<String>> {
        if revision == 0 {
            return self.history.first_head().map(Some);
        }
        self.connection
            .query_row(
                "SELECT head FROM entry WHERE revision = ?1",
                [revision as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(Error::ledger)
    }

    pub fn state(&mut self) -> Result<(Vec<Edge>, Vec<String>)> {
        self.session.state()
    }

    pub fn are_in_force(&mut self, edges: &[Edge]) -> Result<bool> {
        Ok(edges.is_empty() || self.session.are_in_force(edges)?)
    }

    /// Decides a change after everything decided before it. It is stored if the ledger was
    /// created or is between `begin` and `commit`.
    pub fn record(&mut self, change: Change, basis: Option<Value>) -> Result<Decision> {
        if let Change::Add(added) = &change {
            self.check_releases(added)?;
        }
        let decision = self.session.decide(&change)?;
        self.history.push(Entry {
            change,
            decision: decision.clone(),
            basis,
        })?;
        if self.is_writing {
            insert_last_entry(&self.connection, &self.history)?;
        }
        Ok(decision)
    }

    /// The kernel does not know that what was released for one sink may go to no other.
    fn check_releases(&self, added: &[Edge]) -> Result<()> {
        if self.release_points.is_empty() {
            return Ok(());
        }
        let added: BTreeSet<Edge> = added.iter().cloned().collect();
        let names: BTreeSet<&String> = added.iter().flatten().collect();
        let reads_release = |node: &str| {
            self.release_points.iter().any(|point| {
                let edge = [point.node.clone(), node.to_string()];
                added.contains(&edge) || self.history.is_in_force(&edge)
            })
        };
        for reader in names.into_iter().filter(|node| reads_release(node)) {
            let mut edges = self.history.edges_in_force(reader);
            edges.extend(added.iter().cloned());
            if let Some(reason) = release_violation(&self.release_points, reader, &edges) {
                return error::unresolved(reason);
            }
        }
        Ok(())
    }
}
