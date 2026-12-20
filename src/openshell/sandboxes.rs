//! Which node a sandbox's name stands for. A gateway gives a name out again once the
//! sandbox that had it is deleted. The new sandbox is another node, so that it does not
//! inherit what the old one could have learned, and the old one's grants can be ended.
//!
//! How many sandboxes have had a name is also in the ledger, as the deletions recorded
//! there, and is taken from it when the two differ. What is kept only here, the id and the
//! count of creations, can be lost: no grants are then ended, and no change to a sandbox
//! that exists is decided.

use crate::error::{self, Error, Result};
use rusqlite::{Connection, OptionalExtension};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS sandbox (
  name TEXT PRIMARY KEY,
  lifetime INTEGER NOT NULL,
  id TEXT,
  creations INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS gone (
  id TEXT PRIMARY KEY
) STRICT;
CREATE TABLE IF NOT EXISTS advisory (
  recorded INTEGER PRIMARY KEY CHECK (recorded = 1)
) STRICT";

pub struct Sandboxes {
    connection: Connection,
}

/// A sandbox that was deleted, as found by the id the gateway gave it.
#[derive(Debug, PartialEq, Eq)]
pub struct Deleted {
    pub name: String,
    pub node: String,
}

impl Sandboxes {
    /// Opens the record kept in a state directory. While nothing is enforced, operations
    /// that could not be classified go ahead, and the ledger beside this record then knows
    /// less than the fleet does. Such a state is marked and never enforced from.
    pub fn open(path: &Path, enforcing: bool) -> Result<Self> {
        // It names every sandbox, so it is readable by its owner only.
        let mut private = OpenOptions::new();
        private.write(true).create(true).truncate(false).mode(0o600);
        private.open(path).map_err(Error::ledger)?;
        Self::with(Connection::open(path).map_err(Error::ledger)?, enforcing)
    }

    fn with(connection: Connection, enforcing: bool) -> Result<Self> {
        connection.execute_batch(SCHEMA).map_err(Error::ledger)?;
        let marked: i64 = connection
            .query_row("SELECT count(*) FROM advisory", [], |row| row.get(0))
            .map_err(Error::ledger)?;
        if enforcing && marked > 0 {
            return error::ledger(
                "this state was recorded without enforcing, when operations that could not be \
                 classified went ahead. Enforce from an empty state directory",
            );
        }
        if !enforcing {
            let mark = "INSERT OR IGNORE INTO advisory (recorded) VALUES (1)";
            connection.execute(mark, []).map_err(Error::ledger)?;
        }
        Ok(Self { connection })
    }

    fn change(&self, statement: &str, values: &[&dyn rusqlite::ToSql]) -> Result<()> {
        let changed = self.connection.execute(statement, values);
        changed.map(drop).map_err(Error::ledger)
    }

    /// The node a name stands for now: the name itself for the first sandbox that has it
    /// and `NAME:N` for the Nth.
    pub fn node(&self, name: &str) -> Result<String> {
        self.change(
            "INSERT INTO sandbox (name, lifetime, creations) VALUES (?1, 1, 0)
             ON CONFLICT (name) DO NOTHING",
            &[&name],
        )?;
        let lifetime: i64 = self
            .connection
            .query_row(
                "SELECT lifetime FROM sandbox WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .map_err(Error::ledger)?;
        Ok(match lifetime {
            1 => name.to_string(),
            _ => format!("{name}:{lifetime}"),
        })
    }

    /// Notes that the gateway may go on to create a sandbox under a name. It has not said
    /// yet whether it did, or which one.
    pub fn creating(&self, name: &str) -> Result<()> {
        self.node(name)?;
        self.change(
            "UPDATE sandbox SET creations = creations + 1 WHERE name = ?1",
            &[&name],
        )
    }

    /// The id of the sandbox the gateway reported creating under a name, if it reported
    /// one.
    pub fn reported(&self, name: &str) -> Result<Option<String>> {
        let reported = "SELECT id FROM sandbox WHERE name = ?1";
        let id = self
            .connection
            .query_row(reported, [name], |row| row.get(0));
        Ok(id.optional().map_err(Error::ledger)?.flatten())
    }

    /// Notes the id the gateway gave the sandbox it created under a name.
    /// A report that comes late or twice, of a sandbox that is known to be gone, is not
    /// taken for one of the sandbox that has the name now.
    pub fn bind(&self, name: &str, id: &str) -> Result<()> {
        self.node(name)?;
        self.change(
            "UPDATE sandbox SET id = ?2 WHERE name = ?1
             AND NOT EXISTS (SELECT 1 FROM gone WHERE id = ?2)",
            &[&name, &id],
        )
    }

    /// The sandbox with this id, if its name can stand for no other sandbox: exactly one
    /// creation under the name was let through since the name was last given out. With
    /// two, the gateway may have committed either, or one after the other was deleted, and
    /// the grants of both went to one node.
    pub fn deleted(&self, id: &str) -> Result<Option<Deleted>> {
        let found: Option<String> = self
            .connection
            .query_row(
                "SELECT name FROM sandbox WHERE id = ?1 AND creations = 1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Error::ledger)?;
        let Some(name) = found else { return Ok(None) };
        let node = self.node(&name)?;
        Ok(Some(Deleted { name, node }))
    }

    /// Takes the sandbox a name stood for to be gone. If the ledger recorded the end of its
    /// grants, the next sandbox under the name is a new node. A node that held none is
    /// used again, so that the ledger's deletions alone say which node a name stands for.
    pub fn retire(&self, name: &str, recorded: bool) -> Result<()> {
        self.change(
            "INSERT OR IGNORE INTO gone SELECT id FROM sandbox WHERE name = ?1 AND id IS NOT NULL",
            &[&name],
        )?;
        self.change(
            "UPDATE sandbox SET lifetime = lifetime + ?2, id = NULL, creations = 0 WHERE name = ?1",
            &[&name, &i64::from(recorded)],
        )
    }

    /// Takes from the ledger the sandboxes under a name that were deleted, by their ids. A
    /// record that knows of fewer was lost or put back as it once was, and would give the
    /// name of a living sandbox the node of a dead one.
    pub fn deleted_before(&self, name: &str, ids: &[String]) -> Result<()> {
        self.node(name)?;
        for id in ids {
            self.change("INSERT OR IGNORE INTO gone (id) VALUES (?1)", &[id])?;
        }
        self.change(
            "UPDATE sandbox SET lifetime = ?2 + 1, id = NULL, creations = 0
             WHERE name = ?1 AND lifetime <= ?2",
            &[&name, &(ids.len() as i64)],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Deleted, Sandboxes};
    use rusqlite::Connection;

    fn sandboxes() -> Sandboxes {
        Sandboxes::with(Connection::open_in_memory().unwrap(), true).unwrap()
    }

    fn deleted(name: &str, node: &str) -> Option<Deleted> {
        Some(Deleted {
            name: name.into(),
            node: node.into(),
        })
    }

    #[test]
    fn a_name_stands_for_a_new_node_once_its_sandbox_is_deleted() {
        let sandboxes = sandboxes();
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a");
        sandboxes.creating("team/a").unwrap();
        assert_eq!(sandboxes.reported("team/a").unwrap(), None);
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);

        sandboxes.bind("team/a", "id-1").unwrap();
        assert_eq!(
            sandboxes.reported("team/a").unwrap().as_deref(),
            Some("id-1")
        );
        assert_eq!(sandboxes.deleted("id-2").unwrap(), None);
        assert_eq!(
            sandboxes.deleted("id-1").unwrap(),
            deleted("team/a", "team/a")
        );
        sandboxes.retire("team/a", true).unwrap();
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        assert_eq!(sandboxes.reported("team/a").unwrap(), None);
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a:2");
        assert_eq!(sandboxes.node("team/b").unwrap(), "team/b");

        // A sandbox that held no grants leaves its node to the next.
        sandboxes.creating("team/a").unwrap();
        sandboxes.bind("team/a", "id-3").unwrap();
        assert_eq!(
            sandboxes.deleted("id-3").unwrap(),
            deleted("team/a", "team/a:2")
        );
        sandboxes.retire("team/a", false).unwrap();
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a:2");
        assert_eq!(sandboxes.reported("team/a").unwrap(), None);
        sandboxes.creating("team/a").unwrap();
        sandboxes.bind("team/a", "id-4").unwrap();
        assert_eq!(
            sandboxes.deleted("id-4").unwrap(),
            deleted("team/a", "team/a:2")
        );
    }

    /// The gateway is asked about two sandboxes under one name before it reports either.
    /// It may commit the second after the first was deleted, so the first one's deletion
    /// must not end grants: those of the second went to the same node.
    #[test]
    fn two_creations_under_a_name_keep_its_node() {
        for report_first in [true, false] {
            let sandboxes = sandboxes();
            sandboxes.creating("a").unwrap();
            if report_first {
                sandboxes.bind("a", "id-1").unwrap();
            }
            sandboxes.creating("a").unwrap();
            sandboxes.bind("a", "id-1").unwrap();
            assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
            sandboxes.bind("a", "id-2").unwrap();
            assert_eq!(sandboxes.deleted("id-2").unwrap(), None);
            assert_eq!(sandboxes.node("a").unwrap(), "a");
        }
    }

    #[test]
    fn the_ledger_s_deletions_win_over_a_record_that_knows_of_fewer() {
        let sandboxes = sandboxes();
        let ids = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| id.to_string()).collect() };
        sandboxes.creating("a").unwrap();
        sandboxes.bind("a", "id-1").unwrap();
        sandboxes
            .deleted_before("a", &ids(&["id-1", "id-2"]))
            .unwrap();
        assert_eq!(sandboxes.node("a").unwrap(), "a:3");
        assert_eq!(sandboxes.reported("a").unwrap(), None);
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        // A record that is ahead of the ledger keeps its place.
        sandboxes.deleted_before("a", &ids(&["id-1"])).unwrap();
        assert_eq!(sandboxes.node("a").unwrap(), "a:3");
        sandboxes.deleted_before("b", &[]).unwrap();
        assert_eq!(sandboxes.node("b").unwrap(), "b");
    }

    /// A report of a sandbox that is gone, come late or twice, would otherwise let that
    /// sandbox's deletion end the grants of the one that has the name now.
    #[test]
    fn a_sandbox_that_is_gone_is_not_reported_again() {
        let sandboxes = sandboxes();
        sandboxes.creating("a").unwrap();
        sandboxes.bind("a", "id-1").unwrap();
        sandboxes.retire("a", true).unwrap();
        sandboxes.creating("a").unwrap();
        sandboxes.bind("a", "id-1").unwrap();
        assert_eq!(sandboxes.reported("a").unwrap(), None);
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        sandboxes.bind("a", "id-2").unwrap();
        assert_eq!(sandboxes.deleted("id-2").unwrap(), deleted("a", "a:2"));
    }
}
