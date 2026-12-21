use super::file::{
    connect, create_private, file_id, initialize, insert_entry, is_ledger, last_entry,
    read_history, read_new_entries,
};
use super::history::to_json;
use super::{Entry, History, RecordedDecisions};
use crate::error::{self, Error, Result};
use crate::kernel::{Kernel, Session};
use crate::node::Edge;
use crate::plan::Plan;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::time::Duration;

const LOCK_WAIT: Duration = Duration::from_secs(1);

pub struct OpenLedger {
    connection: Connection,
    history: History,
    session: Session,
    file: (u64, u64),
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
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(LOCK_WAIT).map_err(Error::ledger)?;
        let snapshot = connection.transaction().map_err(Error::ledger)?;
        let history = read_history(&snapshot)?;
        drop(snapshot);
        match history {
            Some(history) => Self::with_history(kernel, connection, file, history),
            None => error::ledger("there is no ledger here, only an empty file"),
        }
    }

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
        execute(&self.connection, "COMMIT")
    }

    pub fn history(&self) -> &History {
        &self.history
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

    pub fn exposed(&mut self) -> Result<Vec<String>> {
        Ok(self.session.state()?.1)
    }

    pub fn are_in_force(&mut self, edges: &[Edge]) -> Result<bool> {
        Ok(edges.is_empty() || self.session.are_in_force(edges)?)
    }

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
