//! A ledger held open by the process that writes to it, with a kernel that has followed its
//! history. A decision then costs one step and not a replay of everything before it.

use super::{
    Admission, Entry, History, connect, create_private, extend, identity, initialize, json, load,
    store,
};
use crate::error::{self, Error, Result};
use crate::kernel::{Kernel, Session};
use crate::plan::{Edge, Plan};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::path::Path;

pub struct Live {
    connection: Connection,
    history: History,
    session: Session,
    /// The device and inode of the file, which a path stops naming when it is replaced.
    file: (u64, u64),
}

impl Live {
    /// Opens the ledger at a path, if there is one. The kernel decides every recorded change
    /// again, and must decide each as it was recorded.
    pub fn open(kernel: &Kernel, path: &Path) -> Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        // Taken first: if another file takes the place of this one from here on, what is
        // opened is not taken for what the path names.
        let file = identity(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // One snapshot for the whole read. Another process may be starting the ledger, and
        // a read that straddled its commit would see half of what makes a file a ledger.
        let snapshot = connection.transaction().map_err(Error::ledger)?;
        let history = load(&snapshot)?;
        drop(snapshot);
        match history {
            Some(history) => Self::follow(kernel, connection, file, history).map(Some),
            None => Ok(None),
        }
    }

    /// Whether the path still names the file this ledger was opened from. A file that was
    /// removed or replaced would take what is recorded from now on with it.
    pub fn is_in_place(&self, path: &Path) -> bool {
        identity(path).is_ok_and(|found| found == self.file)
    }

    /// Starts a ledger for the fleet and the catalog of a plan, or opens the one another
    /// process started in the meantime.
    pub fn create(kernel: &Kernel, path: &Path, plan: &Plan) -> Result<Self> {
        create_private(path)?;
        let file = identity(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::ledger)?;
        let history = match load(&transaction)? {
            Some(history) => history,
            None => initialize(&transaction, plan)?,
        };
        transaction.commit().map_err(Error::ledger)?;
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

    /// Takes in what others recorded since. Whether the ledger now ends where its file does,
    /// which it cannot if the file lost what it held. After an error it must be opened again.
    pub fn catch_up(&mut self) -> Result<bool> {
        if self.is_current() {
            return Ok(true);
        }
        let held = self.history.entries.len();
        let snapshot = self.connection.transaction().map_err(Error::ledger)?;
        extend(&snapshot, &mut self.history)?;
        drop(snapshot);
        self.decide_again(held)?;
        Ok(self.history.entries.len() > held)
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Whether the ledger had this head once it held this many entries.
    pub fn holds(&self, entries: usize, head: &str) -> Result<bool> {
        if entries == 0 {
            return Ok(self.history.genesis()? == head);
        }
        let stored: Option<String> = self
            .connection
            .query_row(
                "SELECT head FROM entry WHERE revision = ?1",
                [entries as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(Error::ledger)?;
        Ok(stored.as_deref() == Some(head))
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

    /// What the file should end with, by what is held.
    fn held(&self) -> Option<(i64, String)> {
        let entries = self.history.entries.len() as i64;
        (entries > 0).then(|| (entries, self.history.head.clone()))
    }

    /// Whether the file still ends where this ledger does. A file that cannot be read is
    /// not taken to.
    fn is_current(&self) -> bool {
        Self::stored(&self.connection).is_ok_and(|stored| stored == self.held())
    }

    /// Decides the plan's steps after the recorded entries and records them, all or none.
    /// None if the file was written to by someone else since, or another is in its place.
    ///
    /// After an error the ledger no longer matches its file and must be opened again.
    pub fn record(&mut self, plan: &Plan) -> Result<Option<Admission>> {
        let baseline = self.history.entries.len();
        let held = self.held();
        // The write lock is held while the kernel decides, so writers queue behind one another.
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::ledger)?;
        // Whoever puts another file in this one's place holds the lock while doing so.
        let place = transaction.path().map(|path| identity(Path::new(path)));
        if Self::stored(&transaction)? != held || place.transpose()? != Some(self.file) {
            return Ok(None);
        }
        self.history.admissible(plan)?;
        let mut decisions = Vec::with_capacity(plan.steps.len());
        for change in &plan.steps {
            let decision = self.session.decide(change)?;
            let entry = Entry {
                change: change.clone(),
                decision: decision.clone(),
                basis: plan.basis(),
            };
            store(&transaction, &mut self.history, entry)?;
            decisions.push(decision);
        }
        transaction.commit().map_err(Error::ledger)?;
        Ok(Some(Admission {
            baseline,
            decisions,
            head: self.history.head.clone(),
        }))
    }
}
