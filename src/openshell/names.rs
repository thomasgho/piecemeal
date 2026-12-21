//! Which node a sandbox's name stands for. A gateway gives a name out again once the
//! sandbox that had it is deleted. The new sandbox is another node, so that it does not
//! inherit what the old one could have learned, and the old one's grants can be ended.
//!
//! Nothing is kept for this beside the ledger. Every creation that was let through, every
//! report that told which sandbox a name stands for and every deletion is an entry, and
//! this is what they add up to.

use super::adapter::Mode;
use super::providers::Providers;
use super::record::{Event, Record, places};
use crate::error::{self, Result};
use crate::kernel::Decision;
use crate::ledger::{Entry, History};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Default)]
struct Name {
    /// How many sandboxes under the name were deleted when it stood for no other.
    ended: usize,
    /// How many creations were let through since the name was last given out.
    creations: usize,
    /// The sandboxes the gateway reported creating under the name since then. All were let
    /// through here, and the grants of all went to the name's node.
    reported: HashSet<String>,
}

#[derive(Debug, Default)]
pub struct Names {
    names: HashMap<String, Name>,
    /// The sandboxes the gateway reported gone.
    gone: HashSet<String>,
    /// The endpoints that policies gave each node.
    granted: HashMap<String, HashSet<(String, u16)>>,
    pub providers: Providers,
    /// The mode the ledger was started for, if it was started for a gateway.
    pub mode: Option<Mode>,
    /// How many entries of the ledger were taken in.
    pub taken: usize,
}

impl Names {
    /// Takes in the entries that come after the first `from` of a history. A history that
    /// is taken from its start is another one than was taken in before.
    ///
    /// An entry this version cannot read could say anything of a name, so it is an error.
    pub fn resume(&mut self, from: usize, news: &[Entry]) -> Result<()> {
        if from == 0 {
            *self = Self::default();
        }
        for (index, entry) in news.iter().enumerate() {
            let Some(record) = entry.basis.as_ref().and_then(Record::read) else {
                return error::ledger(format!(
                    "revision {} was not recorded by an interceptor this version can follow",
                    from + index + 1
                ));
            };
            self.take(&record, matches!(entry.decision, Decision::Approve(_)));
        }
        self.taken = from + news.len();
        Ok(())
    }

    fn take(&mut self, record: &Record, approved: bool) {
        // While nothing is enforced the gateway goes on with a creation that was refused.
        let went_ahead = approved || self.mode == Some(Mode::Advisory);
        if approved && !record.endpoints().is_empty() {
            let given = self.granted.entry(record.node.clone()).or_default();
            given.extend(places(record.endpoints()));
        }
        if went_ahead {
            self.providers.give(&record.node, record.providers());
        }
        let name = self.names.entry(record.sandbox.clone()).or_default();
        match &record.event {
            Event::Granted { creating, .. } => {
                name.creations += usize::from(*creating && went_ahead)
            }
            Event::Reported { id } => _ = name.reported.insert(id.clone()),
            Event::Deleted { id } => {
                *name = Name {
                    ended: name.ended + 1,
                    ..Name::default()
                };
                self.gone.insert(id.clone());
                self.providers.free(&record.node);
            }
            Event::Gone { id } => {
                name.reported.remove(id);
                self.gone.insert(id.clone());
            }
            Event::Started { mode } => self.mode = Some(*mode),
            Event::Released { .. } | Event::Rebased { .. } => {}
            event => self.providers.take(event),
        }
    }

    /// The node a name stands for now: the name itself for the first sandbox that has it
    /// and `NAME:N` for the Nth.
    pub fn node(&self, sandbox: &str) -> String {
        match self.names.get(sandbox).map_or(0, |name| name.ended) {
            0 => sandbox.to_string(),
            ended => format!("{sandbox}:{}", ended + 1),
        }
    }

    /// Whether a node was given every endpoint and provider of this policy before, so that
    /// giving it again tells nothing under any catalog.
    pub fn knows(&self, record: &Record) -> bool {
        let node = &record.node;
        let given = self.granted.get(node);
        let mut places = places(record.endpoints());
        let mut providers = record.providers().iter();
        places.all(|place| given.is_some_and(|given| given.contains(&place)))
            && providers.all(|provider| self.providers.has(node, provider))
    }

    /// Whether a sandbox, or for none any sandbox, was reported under a name.
    pub fn reported(&self, sandbox: &str, id: Option<&str>) -> bool {
        let reported = self.names.get(sandbox).map(|name| &name.reported);
        reported.is_some_and(|reported| match id {
            Some(id) => reported.contains(id),
            None => !reported.is_empty(),
        })
    }

    /// Whether a creation under a name is one more sandbox it may stand for. With two it
    /// already keeps its node for good, and a third changes nothing.
    pub fn counts(&self, sandbox: &str) -> bool {
        self.names
            .get(sandbox)
            .is_none_or(|name| name.creations < 2)
    }

    /// Whether a report of a creation tells something: a creation under the name was let
    /// through, and the sandbox is not known to be gone or reported already.
    pub fn is_news(&self, sandbox: &str, id: &str) -> bool {
        let awaited = self
            .names
            .get(sandbox)
            .is_some_and(|name| name.creations > 0);
        awaited && !self.gone.contains(id) && !self.reported(sandbox, Some(id))
    }

    /// The sandboxes that were reported and are not known to be gone, by id, with the name
    /// each was reported under.
    pub fn standing(&self) -> BTreeMap<String, String> {
        let named = |(name, known): (&String, &Name)| {
            let ids = known.reported.iter();
            ids.map(|id| (id.clone(), name.clone())).collect::<Vec<_>>()
        };
        self.names.iter().flat_map(named).collect()
    }

    /// The name a sandbox was reported under, and whether the name can stand for no other:
    /// exactly one creation under it was let through since it was last given out. With two
    /// the gateway may have gone on with either, or with one after the other was deleted,
    /// and the grants of both went to one node.
    pub fn bound(&self, id: &str) -> Option<(&str, bool)> {
        let (sandbox, name) = self
            .names
            .iter()
            .find(|(_, name)| name.reported.contains(id))?;
        Some((sandbox, name.creations == 1 && name.reported.len() == 1))
    }
}

/// The node a sandbox's name stands for by a ledger kept for a gateway.
pub fn node(history: &History, sandbox: &str) -> Result<String> {
    let mut names = Names::default();
    names.resume(0, &history.entries)?;
    Ok(names.node(sandbox))
}

#[cfg(test)]
mod tests {
    use super::Names;
    use crate::kernel::Decision;
    use crate::ledger::Entry;
    use crate::openshell::Mode;
    use crate::openshell::record::{Event, Reached, Record};
    use crate::plan::Change;

    fn entry(sandbox: &str, event: Event, approved: bool) -> Entry {
        let record = Record {
            node: sandbox.into(),
            sandbox: sandbox.into(),
            event,
        };
        Entry {
            change: Change::Add(vec![]),
            decision: match approved {
                true => Decision::Approve(vec![]),
                false => Decision::Reject(vec!["s".into(), "t".into()]),
            },
            basis: Some(record.basis()),
        }
    }

    fn granted(creating: bool, hosts: &[&str]) -> Event {
        let reached = |host: &&str| Reached {
            host: host.to_string(),
            ports: vec![443],
        };
        Event::Granted {
            creating,
            endpoints: hosts.iter().map(reached).collect(),
            providers: vec![],
        }
    }

    fn reported(id: &str) -> Event {
        Event::Reported { id: id.into() }
    }

    fn follow(names: &mut Names, entries: &[Entry]) {
        names.resume(names.taken, &entries[names.taken..]).unwrap();
    }

    fn of(entries: &[Entry]) -> Names {
        let mut names = Names::default();
        follow(&mut names, entries);
        names
    }

    #[test]
    fn a_name_stands_for_a_new_node_once_its_sandbox_is_deleted() {
        let mut names = Names::default();
        let mut entries = vec![entry("team/a", granted(true, &[]), true)];
        follow(&mut names, &entries);
        assert_eq!(names.node("team/a"), "team/a");
        assert!(!names.reported("team/a", None));
        assert!(names.is_news("team/a", "id-1") && !names.is_news("team/b", "id-1"));

        entries.push(entry("team/a", reported("id-1"), true));
        follow(&mut names, &entries);
        assert!(names.reported("team/a", None) && names.reported("team/a", Some("id-1")));
        assert!(!names.reported("team/a", Some("id-2")) && !names.reported("team/a", Some("")));
        assert_eq!(names.bound("id-1"), Some(("team/a", true)));
        assert_eq!(names.bound("id-2"), None);
        assert!(!names.is_news("team/a", "id-1"));

        entries.push(entry("team/a", Event::Deleted { id: "id-1".into() }, true));
        follow(&mut names, &entries);
        assert_eq!(names.node("team/a"), "team/a:2");
        assert!(!names.reported("team/a", None));
        assert_eq!(names.node("team/b"), "team/b");
        // A report of the sandbox that is gone, come late or twice, tells nothing.
        entries.push(entry("team/a", granted(true, &[]), true));
        follow(&mut names, &entries);
        assert!(!names.is_news("team/a", "id-1") && names.is_news("team/a", "id-2"));

        // Taken in at once, the entries add up to the same.
        let again = of(&entries);
        assert_eq!((again.node("team/a"), again.taken), ("team/a:2".into(), 4));
        assert!(again.counts("team/a"));
    }

    #[test]
    fn only_a_creation_the_gateway_went_on_with_is_counted() {
        let refused = entry("a", granted(true, &[]), false);
        let change = entry("a", granted(false, &[]), true);
        let names = of(&[refused.clone(), change]);
        assert!(!names.is_news("a", "id-1"));
        // While nothing is enforced the gateway goes on with what was refused.
        let start = entry(
            "",
            Event::Started {
                mode: Mode::Advisory,
            },
            true,
        );
        let names = of(&[start, refused]);
        assert!(names.is_news("a", "id-1"));
    }

    /// Two sandboxes under one name may both be reported, in either order. Both were let
    /// through here, so either speaks for the name, and neither's deletion ends its node.
    #[test]
    fn two_sandboxes_under_a_name_keep_its_node() {
        let mut entries = vec![
            entry("a", granted(true, &[]), true),
            entry("a", granted(true, &[]), true),
            entry("a", reported("id-2"), true),
            entry("a", reported("id-1"), true),
        ];
        let names = of(&entries);
        assert!(names.reported("a", Some("id-1")) && names.reported("a", Some("id-2")));
        assert!(!names.counts("a"));
        assert_eq!(names.bound("id-1"), Some(("a", false)));

        entries.push(entry("a", Event::Gone { id: "id-1".into() }, true));
        let names = of(&entries);
        assert_eq!(names.node("a"), "a");
        assert!(!names.reported("a", Some("id-1")) && names.reported("a", Some("id-2")));
        assert!(!names.is_news("a", "id-1"));
        assert_eq!(names.bound("id-2"), Some(("a", false)));
    }

    #[test]
    fn a_node_knows_the_endpoints_it_was_given_however_they_come_together() {
        let names = of(&[
            entry("a", granted(false, &["x.test"]), true),
            entry("a", granted(false, &["y.test"]), true),
            entry("a", granted(false, &["z.test"]), false),
        ]);
        let knows = |node: &str, hosts: &[&str]| {
            names.knows(&Record {
                node: node.into(),
                sandbox: node.into(),
                event: granted(false, hosts),
            })
        };
        assert!(knows("a", &["y.test", "x.test"]) && knows("b", &[]));
        assert!(!knows("a", &["x.test", "z.test"]) && !knows("b", &["x.test"]));
    }

    #[test]
    fn an_entry_that_cannot_be_read_is_an_error() {
        let mut unknown = entry("a", reported("id-1"), true);
        unknown.basis = Some(serde_json::json!({"node": "a", "event": "renamed"}));
        let mut names = Names::default();
        let error = names.resume(3, &[unknown]).unwrap_err().to_string();
        assert!(error.contains("revision 4 was not recorded by"), "{error}");
    }
}
