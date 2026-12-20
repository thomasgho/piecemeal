//! A ledger held open by the process that writes to it, with a kernel that has followed its
//! history. A decision then costs one step and not a replay of everything before it.

use super::{
    Admission, Entry, History, connect, create_private, initialize, json, load, store, text,
};
use crate::kernel::{Kernel, Session};
use crate::plan::{Edge, Plan};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::fs;
use std::os::unix::fs::MetadataExt;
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
    pub fn open(kernel: &Kernel, path: &Path) -> Result<Option<Self>, String> {
        if !path.exists() {
            return Ok(None);
        }
        let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        match load(&connection)? {
            Some(history) => Self::follow(kernel, connection, history).map(Some),
            None => Ok(None),
        }
    }

    /// Whether the path still names the file this ledger was opened from. A file that was
    /// removed or replaced would take what is recorded from now on with it.
    pub fn is_in_place(&self, path: &Path) -> bool {
        let found = fs::metadata(path).map(|file| (file.dev(), file.ino()));
        found.is_ok_and(|found| found == self.file)
    }

    /// Starts a ledger for the fleet and the catalog of a plan, or opens the one another
    /// process started in the meantime.
    pub fn create(kernel: &Kernel, path: &Path, plan: &Plan) -> Result<Self, String> {
        create_private(path)?;
        let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        let history = match load(&transaction)? {
            Some(history) => history,
            None => initialize(&transaction, plan)?,
        };
        transaction.commit().map_err(text)?;
        Self::follow(kernel, connection, history)
    }

    fn follow(kernel: &Kernel, connection: Connection, history: History) -> Result<Self, String> {
        if let Some(reason) = history.unreadable()? {
            return Err(reason);
        }
        let mut session = kernel.follow(&history.sources, &history.sinks)?;
        for (index, entry) in history.entries.iter().enumerate() {
            let decision = session.decide(&entry.change)?;
            if decision != entry.decision {
                return Err(format!(
                    "revision {} was recorded as {} and replays as {}",
                    index + 1,
                    json(&entry.decision)?,
                    json(&decision)?
                ));
            }
        }
        let path = connection.path().ok_or("the ledger has no file")?;
        let file = fs::metadata(path).map_err(text)?;
        Ok(Self {
            file: (file.dev(), file.ino()),
            connection,
            history,
            session,
        })
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Whether the ledger had this head once it held this many entries.
    pub fn holds(&self, entries: usize, head: &str) -> Result<bool, String> {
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
            .map_err(text)?;
        Ok(stored.as_deref() == Some(head))
    }

    /// The edges in force.
    pub fn grants(&mut self) -> Result<Vec<Edge>, String> {
        Ok(self.session.state()?.0)
    }

    /// Whether every one of the edges is already in force.
    pub fn granted(&mut self, edges: &[Edge]) -> Result<bool, String> {
        self.session.granted(edges)
    }

    /// The number of entries in the file and the head of the last.
    fn stored(transaction: &Connection) -> Result<(i64, Option<String>), String> {
        let last = "SELECT head FROM entry ORDER BY revision DESC LIMIT 1";
        transaction
            .query_row(
                &format!("SELECT count(*), ({last}) FROM entry"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(text)
    }

    /// Decides the plan's steps after the recorded entries and records them, all or none.
    /// None if the file was written to by someone else since it was opened.
    ///
    /// After an error, or none, the ledger no longer matches its file and must be opened
    /// again.
    pub fn record(&mut self, plan: &Plan) -> Result<Option<Admission>, String> {
        // The write lock is held while the kernel decides, so writers queue behind one another.
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        let baseline = self.history.entries.len();
        let last = (baseline > 0).then(|| self.history.head.clone());
        if Self::stored(&transaction)? != (baseline as i64, last) {
            return Ok(None);
        }
        self.history.admissible(plan)?;
        let mut decisions = Vec::with_capacity(plan.steps.len());
        for change in &plan.steps {
            let decision = self.session.decide(change)?;
            let entry = Entry {
                change: change.clone(),
                decision: decision.clone(),
            };
            store(&transaction, &mut self.history, entry)?;
            decisions.push(decision);
        }
        transaction.commit().map_err(text)?;
        Ok(Some(Admission {
            baseline,
            decisions,
            head: self.history.head.clone(),
        }))
    }
}
