//! A ledger that stays open, with a kernel that has decided its history. The next decision
//! then costs one step of the kernel and not a replay of the whole history.

use super::file::{
    connect, create_private, file_id, initialize, insert_entry, is_ledger, last_entry,
    read_history, read_new_entries,
};
use super::history::to_json;
use super::{Entry, History, RecordedDecisions};
use crate::error::{self, Error, Result};
use crate::kernel::{Kernel, Session};
use crate::plan::{Edge, Plan};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::time::Duration;

/// How long to wait for another process to finish writing. A gateway does not wait long for
/// a decision, and every transaction is short.
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub struct OpenLedger {
    connection: Connection,
    history: History,
    session: Session,
    /// The file that was opened. Its path may lead to another file later.
    file: (u64, u64),
}

fn execute(connection: &Connection, statement: &str) -> Result<()> {
    connection.execute_batch(statement).map_err(Error::ledger)
}

impl OpenLedger {
    /// Opens the ledger at a path. The kernel decides every recorded change again, and must
    /// decide each as it was recorded.
    pub fn open(kernel: &Kernel, path: &Path) -> Result<Self> {
        if !path.exists() {
            return error::ledger("there is no ledger here");
        }
        // Read before the file is opened: if the file is replaced in between, `begin` sees a
        // difference and the ledger is opened again.
        let file = file_id(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(LOCK_WAIT).map_err(Error::ledger)?;
        // One snapshot, so that another process that is creating the ledger is seen to have
        // created all of it or nothing.
        let snapshot = connection.transaction().map_err(Error::ledger)?;
        let history = read_history(&snapshot)?;
        drop(snapshot);
        match history {
            Some(history) => Self::with_history(kernel, connection, file, history),
            None => error::ledger("there is no ledger here, only an empty file"),
        }
    }

    /// Creates a ledger without entries and holds its write lock, as after `begin`. Nothing
    /// is kept until `commit`. A file at the path must be empty.
    pub fn create(
        kernel: &Kernel,
        path: &Path,
        sources: Vec<String>,
        sinks: Vec<String>,
        catalog: String,
    ) -> Result<Self> {
        create_private(path)?;
        let file = file_id(path)?;
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(LOCK_WAIT).map_err(Error::ledger)?;
        execute(&connection, "BEGIN IMMEDIATE")?;
        if is_ledger(&connection)? || file_id(path)? != file {
            return error::ledger("there is a ledger here already");
        }
        let history = History::start(sources, sinks, Some(catalog))?;
        initialize(&connection, &history)?;
        Self::with_history(kernel, connection, file, history)
    }

    fn with_history(
        kernel: &Kernel,
        connection: Connection,
        file: (u64, u64),
        history: History,
    ) -> Result<Self> {
        if let Some(defect) = history.find_defect()? {
            return error::ledger(defect);
        }
        let session = kernel.start_session(&history.sources, &history.sinks)?;
        let mut ledger = Self {
            connection,
            history,
            session,
            file,
        };
        ledger.replay_from(0)?;
        Ok(ledger)
    }

    /// Has the kernel decide the entries after the first `count`, each as it was recorded.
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

    /// Takes the write lock until `commit` and reads what other processes recorded.
    ///
    /// False if the path leads to another file by now, or the file has lost entries. The
    /// ledger must then be opened again, as after any error.
    pub fn begin(&mut self, path: &Path) -> Result<bool> {
        execute(&self.connection, "BEGIN IMMEDIATE")?;
        // Whoever replaces the file holds its lock while doing so.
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

    /// Keeps what was recorded since `begin` and releases the lock. If the ledger is dropped
    /// instead, the file stays as it was.
    pub fn commit(&mut self) -> Result<()> {
        execute(&self.connection, "COMMIT")
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// The head at a revision, if the ledger has come that far. Revision 0 is a ledger
    /// without entries.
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

    /// The nodes that could hold a secret by now.
    pub fn exposed(&mut self) -> Result<Vec<String>> {
        Ok(self.session.state()?.1)
    }

    pub fn are_in_force(&mut self, edges: &[Edge]) -> Result<bool> {
        Ok(edges.is_empty() || self.session.are_in_force(edges)?)
    }

    /// Decides the plan's steps and records them. Only between `begin` and `commit`.
    pub fn record(&mut self, plan: &Plan) -> Result<RecordedDecisions> {
        let baseline = self.history.entries.len();
        self.history.check_plan(plan)?;
        let mut decisions = Vec::with_capacity(plan.steps.len());
        for change in &plan.steps {
            let decision = self.session.decide(change)?;
            let entry = Entry {
                change: change.clone(),
                decision: decision.clone(),
                basis: plan.basis(),
            };
            insert_entry(&self.connection, &mut self.history, entry)?;
            decisions.push(decision);
        }
        Ok(RecordedDecisions {
            baseline,
            decisions,
            head: self.history.head.clone(),
        })
    }
}
