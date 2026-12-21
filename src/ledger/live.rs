//! A ledger held open by the process that writes to it, with a kernel that has followed its
//! history. A decision then costs one step and not a replay of everything before it.

use super::{
    Admission, Entry, History, connect, create_private, extend, identity, initialize, is_ledger,
    json, load, store,
};
use crate::error::{self, Error, Result};
use crate::kernel::{Kernel, Session};
use crate::plan::{Edge, Plan};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::time::Duration;

/// How long a turn waits for another process to finish its own. A gateway does not wait long
/// for a decision, and each turn is short.
const TURN_WAIT: Duration = Duration::from_secs(1);

fn run(connection: &Connection, statement: &str) -> Result<()> {
    connection.execute_batch(statement).map_err(Error::ledger)
}

pub struct Live {
    connection: Connection,
    history: History,
    session: Session,
    /// The device and inode of the file, which a path stops naming when it is replaced.
    file: (u64, u64),
}

impl Live {
    /// Opens the ledger at a path. The kernel decides every recorded change again, and must
    /// decide each as it was recorded.
    pub fn open(kernel: &Kernel, path: &Path) -> Result<Self> {
        if !path.exists() {
            return error::ledger("there is no ledger here");
        }
        // Taken first: if another file takes the place of this one from here on, what is
        // opened is not taken for what the path names.
        let file = identity(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(TURN_WAIT).map_err(Error::ledger)?;
        // One snapshot for the whole read. Another process may be starting the ledger, and
        // a read that straddled its commit would see half of what makes a file a ledger.
        let snapshot = connection.transaction().map_err(Error::ledger)?;
        let history = load(&snapshot)?;
        drop(snapshot);
        match history {
            Some(history) => Self::follow(kernel, connection, file, history),
            None => error::ledger("there is no ledger here, only an empty file"),
        }
    }

    /// Makes the ledger of a fleet, as `begin` would leave it: it is there for others once
    /// `commit` was called. The file may be there, if it is empty.
    pub fn create(
        kernel: &Kernel,
        path: &Path,
        sources: Vec<String>,
        sinks: Vec<String>,
        catalog: String,
    ) -> Result<Self> {
        create_private(path)?;
        let file = identity(path)?;
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        connection.busy_timeout(TURN_WAIT).map_err(Error::ledger)?;
        run(&connection, "BEGIN IMMEDIATE")?;
        if is_ledger(&connection)? || identity(path)? != file {
            return error::ledger("there is a ledger here already");
        }
        let history = History::start(sources, sinks, Some(catalog))?;
        initialize(&connection, &history)?;
        Self::follow(kernel, connection, file, history)
    }

    fn follow(
        kernel: &Kernel,
        connection: Connection,
        file: (u64, u64),
        history: History,
    ) -> Result<Self> {
        if let Some(reason) = history.unreadable()? {
            return error::ledger(reason);
        }
        let session = kernel.follow(&history.sources, &history.sinks)?;
        let mut live = Self {
            connection,
            history,
            session,
            file,
        };
        live.decide_again(0)?;
        Ok(live)
    }

    /// Has the kernel decide the entries after the first `from`, each as it was recorded.
    fn decide_again(&mut self, from: usize) -> Result<()> {
        for (index, entry) in self.history.entries.iter().enumerate().skip(from) {
            let decision = self.session.decide(&entry.change)?;
            if decision != entry.decision {
                return error::ledger(format!(
                    "revision {} was recorded as {} and replays as {}",
                    index + 1,
                    json(&entry.decision)?,
                    json(&decision)?
                ));
            }
        }
        Ok(())
    }

    /// Keeps everyone else from writing to the ledger until `commit`, and takes in what they
    /// recorded before. Whether the path still names the file this ledger was opened from
    /// and the file still holds what was read from it. If not, or after an error, the ledger
    /// must be opened again.
    pub fn begin(&mut self, path: &Path) -> Result<bool> {
        run(&self.connection, "BEGIN IMMEDIATE")?;
        // Whoever puts another file in this one's place holds the lock while doing so.
        if !identity(path).is_ok_and(|found| found == self.file) {
            return Ok(false);
        }
        let held = self.history.entries.len();
        extend(&self.connection, &mut self.history)?;
        self.decide_again(held)?;
        let entries = self.history.entries.len() as i64;
        let held = (entries > 0).then(|| (entries, self.history.head.clone()));
        Ok(Self::stored(&self.connection)? == held)
    }

    /// Makes what was recorded since `begin` last, all of it. Dropping the ledger instead
    /// leaves the file as it was.
    pub fn commit(&mut self) -> Result<()> {
        run(&self.connection, "COMMIT")
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Whether the ledger had this head once it held this many entries.
    pub fn holds(&self, entries: usize, head: &str) -> Result<bool> {
        Ok(self.head_at(entries)?.as_deref() == Some(head))
    }

    /// The head the ledger had once it held this many entries, if it holds that many.
    pub fn head_at(&self, entries: usize) -> Result<Option<String>> {
        if entries == 0 {
            return self.history.genesis().map(Some);
        }
        self.connection
            .query_row(
                "SELECT head FROM entry WHERE revision = ?1",
                [entries as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(Error::ledger)
    }

    /// The nodes that could hold a secret by now.
    pub fn exposed(&mut self) -> Result<Vec<String>> {
        Ok(self.session.state()?.1)
    }

    /// Whether every one of the edges is already in force.
    pub fn granted(&mut self, edges: &[Edge]) -> Result<bool> {
        Ok(edges.is_empty() || self.session.granted(edges)?)
    }

    /// The last revision in the file and its head.
    pub(super) fn stored(connection: &Connection) -> Result<Option<(i64, String)>> {
        connection
            .query_row(
                "SELECT revision, head FROM entry ORDER BY revision DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(Error::ledger)
    }

    /// Decides the plan's steps after the recorded entries and records them. Between `begin`
    /// and `commit`, so that the entries are all there are.
    ///
    /// After an error the ledger no longer matches its file and must be opened again.
    pub fn record(&mut self, plan: &Plan) -> Result<Admission> {
        let baseline = self.history.entries.len();
        self.history.admissible(plan)?;
        let mut decisions = Vec::with_capacity(plan.steps.len());
        for change in &plan.steps {
            let decision = self.session.decide(change)?;
            let entry = Entry {
                change: change.clone(),
                decision: decision.clone(),
                basis: plan.basis(),
            };
            store(&self.connection, &mut self.history, entry)?;
            decisions.push(decision);
        }
        Ok(Admission {
            baseline,
            decisions,
            head: self.history.head.clone(),
        })
    }
}
