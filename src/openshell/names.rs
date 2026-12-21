//! Which node a sandbox's name stands for. A gateway gives a name out again once the
//! sandbox that had it is deleted. The new sandbox is another node, so that it does not
//! inherit what the old one could have learned, and the old one's grants can be ended.
//!
//! Nothing is kept for this beside the ledger. Every creation that was let through, every
//! report that told which sandbox a name stands for and every deletion is an entry, and
//! this is what they add up to.

use super::record::{Event, Record};
use crate::kernel::Decision;
use crate::ledger::Entry;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
struct Name {
    /// How many sandboxes under the name were deleted when it stood for no other.
    ended: usize,
    /// How many creations were let through since the name was last given out.
    creations: usize,
    /// The id the gateway last reported creating under the name.
    reported: Option<String>,
}

#[derive(Debug, Default)]
pub struct Names {
    names: HashMap<String, Name>,
    /// The sandboxes the gateway reported gone.
    gone: HashSet<String>,
    /// Where the policies that took effect lead, by the node they were given to.
    granted: HashSet<(String, String)>,
    /// How many entries of the ledger were taken in.
    pub taken: usize,
}

impl Names {
    /// Takes in the entries that come after the first `from` of a history. A history that
    /// is taken from its start is another one than was taken in before.
    pub fn resume(&mut self, from: usize, news: &[Entry]) {
        if from == 0 {
            *self = Self::default();
        }
        for entry in news {
            let record = entry.basis.as_ref().and_then(Record::read);
            if let Some(record) = record {
                self.take(&record, matches!(entry.decision, Decision::Approve(_)));
            }
        }
        self.taken = from + news.len();
    }

    fn take(&mut self, record: &Record, approved: bool) {
        // While nothing is enforced the gateway goes on with a creation that was refused.
        let went_ahead = approved || record.advisory;
        // A release is no sandbox's.
        if matches!(record.event, Event::Released { .. }) {
            return;
        }
        let name = self.names.entry(record.sandbox.clone()).or_default();
        if let Some(reach) = record.reach().filter(|_| approved) {
            self.granted.insert((record.node.clone(), reach));
        }
        match &record.event {
            Event::Granted { creating: true, .. } if went_ahead => name.creations += 1,
            Event::Granted { .. } => {}
            Event::Reported { id } => name.reported = Some(id.clone()),
            Event::Deleted { id } => {
                *name = Name {
                    ended: name.ended + 1,
                    ..Name::default()
                };
                self.gone.insert(id.clone());
            }
            Event::Gone { id } => {
                name.reported = None;
                self.gone.insert(id.clone());
            }
            Event::Released { .. } => {}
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

    /// Whether a node was given this policy before, so that giving it again tells nothing.
    pub fn knows(&self, record: &Record) -> bool {
        let given = record.reach().map(|reach| (record.node.clone(), reach));
        given.is_some_and(|given| self.granted.contains(&given))
    }

    /// The id of the sandbox the gateway reported creating under a name, if it did.
    pub fn reported(&self, sandbox: &str) -> Option<&str> {
        self.names.get(sandbox)?.reported.as_deref()
    }

    /// How many creations under a name were let through since it was last given out.
    pub fn creations(&self, sandbox: &str) -> usize {
        self.names.get(sandbox).map_or(0, |name| name.creations)
    }

    /// Whether a report of a creation tells something: a creation under the name was let
    /// through, and the sandbox is not known to be gone or reported already. A report that
    /// comes late or twice is then not taken for the sandbox that has the name now.
    pub fn is_news(&self, sandbox: &str, id: &str) -> bool {
        self.creations(sandbox) > 0 && !self.gone.contains(id) && self.reported(sandbox) != Some(id)
    }

    /// The name a sandbox was reported under, if it still is the one reported for it.
    pub fn bound(&self, id: &str) -> Option<&str> {
        let bound = |(_, name): &(&String, &Name)| name.reported.as_deref() == Some(id);
        self.names
            .iter()
            .find(bound)
            .map(|(sandbox, _)| sandbox.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Names;
    use crate::kernel::Decision;
    use crate::ledger::Entry;
    use crate::openshell::record::{Event, Record};
    use crate::plan::Change;

    fn entry(sandbox: &str, event: Event, approved: bool, advisory: bool) -> Entry {
        let record = Record {
            node: sandbox.into(),
            sandbox: sandbox.into(),
            advisory,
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

    fn created() -> Event {
        Event::Granted {
            creating: true,
            endpoints: vec![],
            unmodelled: None,
        }
    }

    fn reported(id: &str) -> Event {
        Event::Reported { id: id.into() }
    }

    fn deleted(id: &str) -> Event {
        Event::Deleted { id: id.into() }
    }

    /// Takes in what a history holds beyond what was taken.
    fn follow(names: &mut Names, entries: &[Entry]) {
        names.resume(names.taken, &entries[names.taken..]);
    }

    #[test]
    fn a_name_stands_for_a_new_node_once_its_sandbox_is_deleted() {
        let mut names = Names::default();
        let mut entries = vec![entry("team/a", created(), true, false)];
        follow(&mut names, &entries);
        assert_eq!(names.node("team/a"), "team/a");
        assert_eq!(
            (names.creations("team/a"), names.reported("team/a")),
            (1, None)
        );
        assert!(names.is_news("team/a", "id-1") && !names.is_news("team/b", "id-1"));

        entries.push(entry("team/a", reported("id-1"), true, false));
        follow(&mut names, &entries);
        assert_eq!(names.reported("team/a"), Some("id-1"));
        assert_eq!(
            (names.bound("id-1"), names.bound("id-2")),
            (Some("team/a"), None)
        );
        assert!(!names.is_news("team/a", "id-1"));

        entries.push(entry("team/a", deleted("id-1"), true, false));
        follow(&mut names, &entries);
        assert_eq!(names.node("team/a"), "team/a:2");
        assert_eq!(
            (names.creations("team/a"), names.reported("team/a")),
            (0, None)
        );
        assert_eq!(names.node("team/b"), "team/b");
        // A report of the sandbox that is gone, come late or twice, tells nothing.
        entries.push(entry("team/a", created(), true, false));
        follow(&mut names, &entries);
        assert!(!names.is_news("team/a", "id-1") && names.is_news("team/a", "id-2"));
        assert_eq!(names.taken, 4);

        // Taken in at once, the entries add up to the same.
        let mut again = Names::default();
        follow(&mut again, &entries);
        assert_eq!(again.node("team/a"), "team/a:2");
        assert_eq!(again.creations("team/a"), 1);
    }

    #[test]
    fn only_a_creation_the_gateway_went_on_with_is_counted() {
        let mut names = Names::default();
        let change = Event::Granted {
            creating: false,
            endpoints: vec![],
            unmodelled: None,
        };
        names.resume(
            0,
            &[
                entry("a", created(), false, false),
                entry("a", change, true, false),
                entry("b", created(), false, true),
            ],
        );
        assert_eq!((names.creations("a"), names.creations("b")), (0, 1));
    }

    #[test]
    fn a_sandbox_that_is_gone_while_its_name_may_stand_for_another_keeps_the_node() {
        let mut names = Names::default();
        names.resume(
            0,
            &[
                entry("a", created(), true, false),
                entry("a", created(), true, false),
                entry("a", reported("id-1"), true, false),
                entry("a", Event::Gone { id: "id-1".into() }, true, false),
            ],
        );
        assert_eq!(
            (names.node("a"), names.creations("a")),
            ("a".to_string(), 2)
        );
        assert_eq!(names.reported("a"), None);
        assert!(!names.is_news("a", "id-1") && names.is_news("a", "id-2"));
    }
}
