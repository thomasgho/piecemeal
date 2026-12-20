//! Which node a sandbox's name stands for. A gateway gives a name out again once the
//! sandbox that had it is deleted. The new sandbox is another node, so that it does not
//! inherit what the old one could have learned, and the old one's grants can be ended.

use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS sandbox (
  name TEXT PRIMARY KEY,
  lifetime INTEGER NOT NULL,
  id TEXT,
  creations INTEGER NOT NULL,
  bound_at INTEGER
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

fn text(error: rusqlite::Error) -> String {
    error.to_string()
}

impl Sandboxes {
    /// Opens the record kept in a state directory. While nothing is enforced, operations
    /// that could not be classified go ahead, and the ledger beside this record then knows
    /// less than the fleet does. Such a state is marked and never enforced from.
    pub fn open(path: &Path, enforcing: bool) -> Result<Self, String> {
        let connection = Connection::open(path).map_err(text)?;
        connection.execute_batch(SCHEMA).map_err(text)?;
        let marked: i64 = connection
            .query_row("SELECT count(*) FROM advisory", [], |row| row.get(0))
            .map_err(text)?;
        if enforcing && marked > 0 {
            return Err(
                "this state was recorded without enforcing, when operations that \
                        could not be classified went ahead. Enforce from an empty state \
                        directory"
                    .into(),
            );
        }
        if !enforcing {
            let mark = "INSERT OR IGNORE INTO advisory (recorded) VALUES (1)";
            connection.execute(mark, []).map_err(text)?;
        }
        Ok(Self { connection })
    }

    /// The node a name stands for now: the name itself for the first sandbox that has it
    /// and `NAME:N` for the Nth.
    pub fn node(&self, name: &str) -> Result<String, String> {
        self.connection
            .execute(
                "INSERT INTO sandbox (name, lifetime, creations) VALUES (?1, 1, 0)
                 ON CONFLICT (name) DO NOTHING",
                [name],
            )
            .map_err(text)?;
        let lifetime: i64 = self
            .connection
            .query_row(
                "SELECT lifetime FROM sandbox WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .map_err(text)?;
        Ok(match lifetime {
            1 => name.to_string(),
            _ => format!("{name}:{lifetime}"),
        })
    }

    /// Notes that the gateway may go on to create a sandbox under a name. It has not said
    /// yet whether it did, or which one.
    pub fn creating(&self, name: &str) -> Result<(), String> {
        let counted = "UPDATE sandbox SET creations = creations + 1 WHERE name = ?1";
        self.connection
            .execute(counted, [name])
            .map(drop)
            .map_err(text)
    }

    /// Notes the id the gateway gave the sandbox it created under a name.
    pub fn bind(&self, name: &str, id: &str) -> Result<(), String> {
        self.node(name)?;
        let bound = "UPDATE sandbox SET id = ?2, bound_at = creations WHERE name = ?1";
        self.connection
            .execute(bound, [name, id])
            .map(drop)
            .map_err(text)
    }

    /// The sandbox with this id, if its name still stands for it and for nothing else: no
    /// creation under the name was asked about since the gateway reported this one. A
    /// later creation may be of the sandbox that takes the name over, and its grants went
    /// to the same node.
    pub fn deleted(&self, id: &str) -> Result<Option<Deleted>, String> {
        let found: Option<String> = self
            .connection
            .query_row(
                "SELECT name FROM sandbox WHERE id = ?1 AND bound_at = creations",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(text)?;
        let Some(name) = found else { return Ok(None) };
        let node = self.node(&name)?;
        Ok(Some(Deleted { name, node }))
    }

    /// Ends the lifetime a name stands for, so that the next sandbox under it is a new node.
    pub fn retire(&self, name: &str) -> Result<(), String> {
        let next = "UPDATE sandbox SET lifetime = lifetime + 1, id = NULL, bound_at = NULL
                    WHERE name = ?1";
        self.connection
            .execute(next, [name])
            .map(drop)
            .map_err(text)
    }
}

#[cfg(test)]
mod tests {
    use super::{Deleted, Sandboxes};
    use std::path::Path;

    fn deleted(name: &str, node: &str) -> Option<Deleted> {
        Some(Deleted {
            name: name.into(),
            node: node.into(),
        })
    }

    #[test]
    fn a_name_stands_for_a_new_node_once_its_sandbox_is_deleted() {
        let sandboxes = Sandboxes::open(Path::new(":memory:"), true).unwrap();
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a");
        sandboxes.creating("team/a").unwrap();
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);

        sandboxes.bind("team/a", "id-1").unwrap();
        assert_eq!(sandboxes.deleted("id-2").unwrap(), None);
        assert_eq!(
            sandboxes.deleted("id-1").unwrap(),
            deleted("team/a", "team/a")
        );
        sandboxes.retire("team/a").unwrap();
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a:2");
        assert_eq!(sandboxes.node("team/b").unwrap(), "team/b");

        sandboxes.creating("team/a").unwrap();
        sandboxes.bind("team/a", "id-3").unwrap();
        assert_eq!(
            sandboxes.deleted("id-3").unwrap(),
            deleted("team/a", "team/a:2")
        );
        sandboxes.retire("team/a").unwrap();
        assert_eq!(sandboxes.node("team/a").unwrap(), "team/a:3");
    }

    #[test]
    fn a_creation_that_may_go_ahead_keeps_the_name_s_node() {
        let sandboxes = Sandboxes::open(Path::new(":memory:"), true).unwrap();
        sandboxes.node("a").unwrap();
        sandboxes.creating("a").unwrap();
        sandboxes.bind("a", "id-1").unwrap();
        // The gateway is asked about a new sandbox under the name before it reports that
        // the old one is gone. The new one's grants went to the node the name stood for.
        sandboxes.creating("a").unwrap();
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        // Once the gateway reports the new sandbox, the name stands for that one.
        sandboxes.bind("a", "id-2").unwrap();
        assert_eq!(sandboxes.deleted("id-1").unwrap(), None);
        assert_eq!(sandboxes.deleted("id-2").unwrap(), deleted("a", "a"));
    }
}
