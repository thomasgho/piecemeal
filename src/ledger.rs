mod live;

use crate::catalog::beyond_release;
use crate::error::{self, Error, Result};
use crate::kernel::{Answer, Decision, Kernel, Outcome, PROTOCOL};
use crate::plan::{Change, Edge, Origin, Plan, Presence, alike};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FORMAT: u32 = 1;
const APPLICATION_ID: i64 = 0x504d_4c31; // "PML1"
/// How long an exported history may be. A million entries of one endpoint take half of it.
pub const MAX_BUNDLE: u64 = 1024 * 1024 * 1024;
// A writer replays the whole history while it holds the lock, which can take minutes.
const WRITER_WAIT: Duration = Duration::from_secs(600);
const SCHEMA: [&str; 6] = [
    "CREATE TABLE fleet (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  protocol TEXT NOT NULL,
  sources TEXT NOT NULL,
  sinks TEXT NOT NULL,
  catalog TEXT
) STRICT",
    "CREATE TABLE entry (
  revision INTEGER PRIMARY KEY,
  change TEXT NOT NULL,
  decision TEXT NOT NULL,
  basis TEXT,
  head TEXT NOT NULL
) STRICT",
    "CREATE TRIGGER fleet_update BEFORE UPDATE ON fleet
  BEGIN SELECT RAISE(ABORT, 'the fleet is fixed'); END",
    "CREATE TRIGGER fleet_delete BEFORE DELETE ON fleet
  BEGIN SELECT RAISE(ABORT, 'the fleet is fixed'); END",
    "CREATE TRIGGER entry_update BEFORE UPDATE ON entry
  BEGIN SELECT RAISE(ABORT, 'entries are append-only'); END",
    "CREATE TRIGGER entry_delete BEFORE DELETE ON entry
  BEGIN SELECT RAISE(ABORT, 'entries are append-only'); END",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub change: Change,
    pub decision: Decision,
    /// What an adapter decided the change from, such as the endpoints of a policy. It is
    /// chained with the entry and not read here, so that a history can be decided again
    /// from what it was decided from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<serde_json::Value>,
}

/// A fleet and every decision made about it. Also the audit bundle format.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    version: u32,
    protocol: String,
    pub sources: Vec<String>,
    pub sinks: Vec<String>,
    /// The catalog the history was decided with, if it was decided from policies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog: Option<String>,
    pub entries: Vec<Entry>,
    /// Chains the fleet and every entry in order.
    pub head: String,
    /// The edges in force that each node is an end of.
    #[serde(skip)]
    in_force: HashMap<String, BTreeSet<Edge>>,
}

pub(crate) use live::Live;

/// What a plan's steps were decided to be on top of a ledger.
#[derive(Debug)]
pub struct Admission {
    /// The number of entries the steps were decided after.
    pub baseline: usize,
    pub decisions: Vec<Decision>,
    pub head: String,
}

/// The ledger a command works on. With a head, the command stops unless the ledger still has
/// it, which is the only protection against a file that was replaced or rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    pub path: PathBuf,
    pub head: Option<String>,
}

impl Ledger {
    fn expect(&self, history: &History) -> Result<()> {
        match &self.head {
            Some(expected) if *expected != history.head => error::ledger(format!(
                "the ledger has head {}, not the expected one",
                history.head
            )),
            _ => Ok(()),
        }
    }
}

pub enum Replay {
    Consistent(Outcome),
    Diverged(String),
}

fn json(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(Error::ledger)
}

// Each part ends in a newline. Compact JSON holds none, so the parts cannot run together.
fn link(previous: &str, parts: [&str; 2]) -> String {
    let mut digest = Sha256::new();
    for part in [previous, parts[0], parts[1]] {
        digest.update(part.as_bytes());
        digest.update(b"\n");
    }
    crate::hex(&digest.finalize())
}

impl History {
    fn start(sources: Vec<String>, sinks: Vec<String>, catalog: Option<String>) -> Result<Self> {
        let mut history = Self {
            version: FORMAT,
            protocol: PROTOCOL.into(),
            sources,
            sinks,
            catalog,
            entries: Vec::new(),
            head: String::new(),
            in_force: HashMap::new(),
        };
        history.head = history.genesis()?;
        Ok(history)
    }

    pub fn read(input: impl Read) -> Result<Self> {
        let mut data = Vec::new();
        input
            .take(MAX_BUNDLE + 1)
            .read_to_end(&mut data)
            .map_err(Error::ledger)?;
        if data.len() > MAX_BUNDLE as usize {
            return error::invalid("the bundle exceeds 1 GiB");
        }
        let mut history: Self = serde_json::from_slice(&data).map_err(Error::ledger)?;
        for index in 0..history.entries.len() {
            let entry = &history.entries[index];
            if matches!(entry.decision, Decision::Approve(_)) {
                let change = entry.change.clone();
                history.follow(&change);
            }
        }
        Ok(history)
    }

    fn genesis(&self) -> Result<String> {
        let fleet = link(&self.protocol, [&json(&self.sources)?, &json(&self.sinks)?]);
        Ok(match &self.catalog {
            None => fleet,
            Some(catalog) => link(&fleet, ["catalog", catalog]),
        })
    }

    /// Refuses a name that differs only in case or punctuation from one the ledger holds.
    fn distinct<'a>(&self, names: impl Iterator<Item = &'a str>) -> Result<()> {
        let recorded = self.entries.iter().flat_map(|entry| {
            let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
            edges.iter().flatten()
        });
        let held: BTreeSet<&str> = recorded
            .chain(&self.sources)
            .chain(&self.sinks)
            .map(String::as_str)
            .collect();
        let known: BTreeMap<_, _> = held.iter().map(|name| (alike(name), name)).collect();
        for name in names {
            match known.get(&alike(name)) {
                Some(other) if !held.contains(name) => {
                    return error::invalid(format!(
                        "{name} differs only in case or punctuation from {other}, which the \
                         ledger holds"
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The catalog the history was decided with, as its text, if it was decided with one.
    pub fn catalog(&self) -> Option<&str> {
        self.catalog.as_deref()
    }

    /// The rejection of this very change that still stands: one recorded after the last
    /// approved entry, since when nothing in force has changed.
    pub fn rejection(&self, change: &Change) -> Option<(usize, &[String])> {
        let recent = self.entries.iter().enumerate().rev();
        let rejected = recent.map_while(|(index, entry)| match &entry.decision {
            Decision::Reject(route) => Some((index + 1, &entry.change, route.as_slice())),
            Decision::Approve(_) => None,
        });
        let mut same = rejected.filter(|(_, recorded, _)| *recorded == change);
        same.next().map(|(revision, _, route)| (revision, route))
    }

    /// Where the route of a rejected revision came from: each of its edges with the
    /// revision that granted it, which is the rejected one for an edge it asked for. The
    /// secret is followed along the route as the history unfolds, so an edge that was
    /// ended since is found at the revision that granted it then.
    pub fn route(&self, revision: usize) -> Option<Vec<(Edge, usize)>> {
        let entry = self.entries.get(revision.checked_sub(1)?)?;
        let (Decision::Reject(route), Change::Add(asked)) = (&entry.decision, &entry.change) else {
            return None;
        };
        let mut hops = route
            .windows(2)
            .map(|pair| [pair[0].clone(), pair[1].clone()]);
        let mut next = hops.next();
        let mut granted: BTreeMap<&Edge, usize> = BTreeMap::new();
        let mut steps = Vec::new();
        for (index, earlier) in self.entries[..revision - 1].iter().enumerate() {
            match (&earlier.decision, &earlier.change) {
                (Decision::Reject(_), _) => continue,
                (_, Change::Add(edges)) => edges.iter().for_each(|edge| {
                    granted.entry(edge).or_insert(index + 1);
                }),
                (_, Change::Remove(edges)) => edges.iter().for_each(|edge| {
                    granted.remove(edge);
                }),
            }
            while let Some(at) = next.as_ref().and_then(|hop| granted.get(hop)) {
                steps.push((next.take()?, *at));
                next = hops.next();
            }
        }
        // The rest of the way is over edges that are in force or asked for.
        for hop in next.into_iter().chain(hops) {
            let at = granted.get(&hop).copied();
            let at = at.or_else(|| asked.contains(&hop).then_some(revision))?;
            steps.push((hop, at));
        }
        Some(steps)
    }

    /// The edges in force that a node is an end of.
    pub fn grants(&self, node: &str) -> BTreeSet<Edge> {
        self.in_force.get(node).cloned().unwrap_or_default()
    }

    /// Whether the history can be continued from there. What a destination is must not
    /// change under a history, and a node is the one it was when first recorded, so a
    /// misspelt name must not pass for a new one. A node that reads what was released is
    /// held to its sink with all it was ever given.
    pub fn accepts(&self, origin: Option<&Origin>, added: &[Edge]) -> Result<()> {
        let origin = match (origin, &self.catalog) {
            (None, None) => return Ok(()),
            (Some(origin), Some(catalog)) if origin.catalog == *catalog => origin,
            (Some(_), Some(_)) => {
                return error::invalid("the ledger was started with another catalog");
            }
            (Some(_), None) => return error::invalid("the ledger was started without a catalog"),
            (None, Some(_)) => {
                return error::invalid(
                    "the ledger was started with a catalog and continues from policies",
                );
            }
        };
        let subject = &origin.subject;
        if origin.typed {
            self.distinct([subject.as_str()].into_iter())?;
        }
        // A change that was rejected was never made, so it began nothing.
        let held = || {
            self.entries.iter().any(|entry| {
                let (Change::Add(edges) | Change::Remove(edges)) = &entry.change;
                matches!(entry.decision, Decision::Approve(_))
                    && edges.iter().flatten().any(|name| name == subject)
            })
        };
        // The history is read only where it matters, so that a subject that may be either
        // costs nothing as the ledger grows.
        match origin.presence {
            Presence::New if held() => {
                return error::invalid(format!(
                    "{subject} is already in the ledger, so it is not new"
                ));
            }
            Presence::Known if !held() => {
                return error::invalid(format!("{subject} is not in the ledger, so it is new"));
            }
            _ => {}
        }
        if origin.released.is_empty() || added.is_empty() {
            return Ok(());
        }
        let mut edges = self.grants(subject);
        edges.extend(added.iter().cloned());
        match beyond_release(&origin.released, subject, &edges) {
            Some(reason) => error::unresolved(reason),
            None => Ok(()),
        }
    }

    fn next(head: &str, entry: &Entry) -> Result<String> {
        let decided = link(head, [&json(&entry.change)?, &json(&entry.decision)?]);
        Ok(match &entry.basis {
            None => decided,
            Some(basis) => link(&decided, ["basis", &json(basis)?]),
        })
    }

    fn push(&mut self, entry: Entry) -> Result<()> {
        self.head = Self::next(&self.head, &entry)?;
        if matches!(entry.decision, Decision::Approve(_)) {
            self.follow(&entry.change);
        }
        self.entries.push(entry);
        Ok(())
    }

    /// Notes what an approved change did to the edges in force.
    fn follow(&mut self, change: &Change) {
        let (Change::Add(edges) | Change::Remove(edges)) = change;
        for edge in edges {
            for node in edge {
                let held = self.in_force.entry(node.clone()).or_default();
                match change {
                    Change::Add(_) => held.insert(edge.clone()),
                    Change::Remove(_) => held.remove(edge),
                };
            }
        }
    }

    /// Why the history cannot be replayed at all, if so: a format this version does not
    /// read, or entries that do not chain to the head it states.
    fn unreadable(&self) -> Result<Option<String>> {
        if self.version != FORMAT || self.protocol != PROTOCOL {
            let found = format!("format {} for {:?}", self.version, self.protocol);
            return Ok(Some(format!("unsupported {found}")));
        }
        let mut head = self.genesis()?;
        for entry in &self.entries {
            head = Self::next(&head, entry)?;
        }
        Ok((head != self.head)
            .then(|| format!("the entries chain to head {head}, not {}", self.head)))
    }

    fn decide(&self, kernel: &Kernel, steps: &[Change]) -> Result<Replay> {
        if let Some(reason) = self.unreadable()? {
            return Ok(Replay::Diverged(reason));
        }
        let changes = self.entries.iter().map(|entry| entry.change.clone());
        let plan = Plan {
            sources: self.sources.clone(),
            sinks: self.sinks.clone(),
            steps: changes.chain(steps.iter().cloned()).collect(),
            origin: None,
        };
        if plan.steps.is_empty() {
            return error::ledger("the history holds no entries");
        }
        let recorded: Vec<_> = self
            .entries
            .iter()
            .map(|entry| entry.decision.clone())
            .collect();
        // The kernel compares exactly, so a forged route or list is caught. This ties a
        // ledger to the choices the kernel makes where its specification leaves them open.
        match kernel.replay(&plan, &recorded)? {
            Answer::Decided(outcome) => Ok(Replay::Consistent(outcome)),
            Answer::Diverged { revision, decision } => Ok(Replay::Diverged(format!(
                "revision {revision} was recorded as {} and replays as {}",
                json(&recorded[revision - 1])?,
                json(&decision)?
            ))),
        }
    }

    pub fn replay(&self, kernel: &Kernel) -> Result<Replay> {
        self.decide(kernel, &[])
    }

    /// Whether the plan continues this history: the same fleet, the same catalog and no
    /// name that could be mistaken for a recorded one.
    fn admissible(&self, plan: &Plan) -> Result<()> {
        self.accepts(plan.origin.as_ref(), &plan.added())?;
        let endpoints = |nodes: &[String]| {
            let mut sorted = nodes.to_vec();
            sorted.sort();
            sorted
        };
        if endpoints(&plan.sources) != endpoints(&self.sources)
            || endpoints(&plan.sinks) != endpoints(&self.sinks)
        {
            return error::invalid("the plan and the ledger name different sources or sinks");
        }
        // A plan written by hand declares its own nodes, so it could spell a recorded name
        // another way. A plan made from a grant names its subject and the catalog's nodes.
        match &plan.origin {
            None => self.distinct(plan.names()),
            Some(_) => Ok(()),
        }
    }

    fn admit(&self, kernel: &Kernel, plan: &Plan) -> Result<Vec<Decision>> {
        self.admissible(plan)?;
        match self.decide(kernel, &plan.steps)? {
            Replay::Consistent(outcome) => Ok(outcome.decisions),
            Replay::Diverged(reason) => {
                error::ledger(format!("the ledger does not replay: {reason}"))
            }
        }
    }
}

fn connect(path: &Path, flags: OpenFlags) -> Result<Connection> {
    // SQLite gives an empty name, ":memory:" and "file:" names meanings of their own.
    if path.as_os_str().is_empty() {
        return error::invalid("the ledger needs a file name");
    }
    let path = std::path::absolute(path).map_err(Error::ledger)?;
    let connection = Connection::open_with_flags(path, flags).map_err(Error::ledger)?;
    connection
        .busy_timeout(WRITER_WAIT)
        .map_err(Error::ledger)?;
    Ok(connection)
}

/// Whether the file holds a ledger. A file that holds something else is refused.
fn is_ledger(connection: &Connection) -> Result<bool> {
    let pragma = |name: &str| {
        connection
            .query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
            .map_err(Error::ledger)
    };
    let tables: i64 = connection
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .map_err(Error::ledger)?;
    let identity = (pragma("application_id")?, pragma("user_version")?);
    if identity == (0, 0) && tables == 0 {
        return Ok(false);
    }
    if identity != (APPLICATION_ID, i64::from(FORMAT)) {
        return error::ledger("not a ledger this version can read");
    }
    Ok(true)
}

/// Refuses a ledger whose tables or triggers are not exactly the ones a ledger is made
/// with. A dropped trigger would let an entry be rewritten.
fn check_schema(connection: &Connection) -> Result<()> {
    let objects: Vec<(String, Option<String>)> = connection
        .prepare("SELECT name, sql FROM sqlite_schema")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(Error::ledger)?;
    // SQLite keeps the "sqlite_" prefix for its own tables, such as statistics.
    let mut schema: Vec<String> = objects
        .into_iter()
        .filter(|(name, _)| !name.starts_with("sqlite_"))
        .map(|(_, sql)| sql.unwrap_or_default())
        .collect();
    schema.sort();
    let mut expected = SCHEMA.map(String::from);
    expected.sort();
    if schema != expected {
        return error::ledger("the ledger's tables or triggers were changed");
    }
    Ok(())
}

/// The history a ledger was started with, before any entry.
fn fleet(connection: &Connection) -> Result<History> {
    let (protocol, sources, sinks, catalog): (String, String, String, Option<String>) = connection
        .query_row(
            "SELECT protocol, sources, sinks, catalog FROM fleet",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(Error::ledger)?;
    let mut history = History {
        version: FORMAT,
        protocol,
        sources: serde_json::from_str(&sources).map_err(Error::ledger)?,
        sinks: serde_json::from_str(&sinks).map_err(Error::ledger)?,
        catalog,
        entries: Vec::new(),
        head: String::new(),
        in_force: HashMap::new(),
    };
    history.head = history.genesis()?;
    Ok(history)
}

/// Reads a ledger, checking that each entry chains to the head stored with it.
fn load(connection: &Connection) -> Result<Option<History>> {
    if !is_ledger(connection)? {
        return Ok(None);
    }
    check_schema(connection)?;
    let mut history = fleet(connection)?;
    extend(connection, &mut history)?;
    Ok(Some(history))
}

/// Reads the entries a ledger holds after those of a history. Each must chain to the one
/// before, by the head the history has. What the file holds before that is not read again.
fn extend(connection: &Connection, history: &mut History) -> Result<()> {
    let mut statement = connection
        .prepare(
            "SELECT revision, change, decision, basis, head FROM entry
             WHERE revision > ?1 ORDER BY revision",
        )
        .map_err(Error::ledger)?;
    let rows = statement
        .query_map([history.entries.len() as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(Error::ledger)?;
    for row in rows {
        let (revision, change, decision, basis, head) = row.map_err(Error::ledger)?;
        let read = |text: &String| serde_json::from_str(text).map_err(Error::ledger);
        history.push(Entry {
            change: serde_json::from_str(&change).map_err(Error::ledger)?,
            decision: serde_json::from_str(&decision).map_err(Error::ledger)?,
            basis: basis.as_ref().map(read).transpose()?,
        })?;
        if revision != history.entries.len() as i64 || head != history.head {
            return error::ledger(format!(
                "revision {revision} does not match its recorded head"
            ));
        }
    }
    Ok(())
}

/// The recorded history as it stands in the file. The kernel has not decided it again.
pub fn recorded(ledger: &Ledger) -> Result<History> {
    // Writable when possible, so that an interrupted write can be rolled back.
    let mut connection = connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .or_else(|_| connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
    let snapshot = connection.transaction().map_err(Error::ledger)?;
    let history = load(&snapshot)?.ok_or_else(|| Error::ledger("the ledger is empty"))?;
    ledger.expect(&history)?;
    Ok(history)
}

/// The recorded history and the state it leaves, once the kernel has reproduced it.
pub fn verified(kernel: &Kernel, ledger: &Ledger) -> Result<(History, Outcome)> {
    let history = recorded(ledger)?;
    match history.replay(kernel)? {
        Replay::Consistent(outcome) => Ok((history, outcome)),
        Replay::Diverged(reason) => error::ledger(format!("the ledger does not replay: {reason}")),
    }
}

pub fn preview(kernel: &Kernel, ledger: &Ledger, plan: &Plan) -> Result<Admission> {
    let history = recorded(ledger)?;
    Ok(Admission {
        baseline: history.entries.len(),
        decisions: history.admit(kernel, plan)?,
        head: history.head,
    })
}

/// Makes an empty database the ledger of a history that has no entries yet.
fn initialize(transaction: &Connection, history: &History) -> Result<()> {
    transaction
        .execute_batch(&SCHEMA.join(";\n"))
        .map_err(Error::ledger)?;
    transaction
        .pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(Error::ledger)?;
    transaction
        .pragma_update(None, "user_version", FORMAT)
        .map_err(Error::ledger)?;
    transaction
        .execute(
            "INSERT INTO fleet (id, protocol, sources, sinks, catalog) VALUES (1, ?1, ?2, ?3, ?4)",
            (
                PROTOCOL,
                json(&history.sources)?,
                json(&history.sinks)?,
                &history.catalog,
            ),
        )
        .map_err(Error::ledger)?;
    Ok(())
}

/// Makes the file a new ledger is kept in, unless there is one. A ledger describes who can
/// reach what, so it is readable by its owner only.
///
/// The file is never removed again. An empty one is a ledger that was not started, and
/// removing it could remove the ledger another process started in it meanwhile.
fn create_private(path: &Path) -> Result<()> {
    let mut options = OpenOptions::new();
    match options.write(true).create_new(true).mode(0o600).open(path) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => error::ledger(error),
        _ => Ok(()),
    }
}

/// Decides the plan's steps after the recorded entries and records them, all or none. A new
/// ledger is started only with `create`, so a mistyped path does not begin a second history.
pub fn record(kernel: &Kernel, ledger: &Ledger, plan: &Plan, create: bool) -> Result<Admission> {
    let path = &ledger.path;
    if path.as_os_str().is_empty() {
        return error::invalid("the ledger needs a file name");
    }
    if !create && !path.exists() {
        return error::invalid("there is no ledger here; pass --create to start one");
    }
    if create {
        create_private(path)?;
    }
    append(kernel, ledger, plan, create)
}

/// Adds an entry to the history and to the ledger's file, with the head it chains to.
fn store(transaction: &Connection, history: &mut History, entry: Entry) -> Result<()> {
    let (change, decision) = (json(&entry.change)?, json(&entry.decision)?);
    let basis = entry.basis.as_ref().map(json).transpose()?;
    history.push(entry)?;
    let revision = history.entries.len() as i64;
    let inserted = transaction
        .execute(
            "INSERT INTO entry (revision, change, decision, basis, head)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (revision, change, decision, basis, &history.head),
        )
        .map_err(Error::ledger)?;
    match inserted {
        1 => Ok(()),
        _ => error::ledger("the entry was not stored"),
    }
}

/// The device and inode of a file, which a path stops naming when it is replaced.
fn identity(path: &Path) -> Result<(u64, u64)> {
    let file = fs::metadata(path).map_err(Error::ledger)?;
    Ok((file.dev(), file.ino()))
}

/// Does something while nobody can write to a ledger, if it still ends at a head. For
/// putting another file in its place: whoever waits to write finds it replaced.
pub fn while_at<T>(path: &Path, head: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::ledger)?;
    match Live::stored(&transaction)? {
        Some((_, stored)) if stored == head => action(),
        _ => error::ledger("the ledger was written to meanwhile. Try again"),
    }
}

fn append(kernel: &Kernel, ledger: &Ledger, plan: &Plan, create: bool) -> Result<Admission> {
    let file = identity(&ledger.path)?;
    let mut connection = connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // The write lock is held while the kernel runs, so writers queue behind one another.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::ledger)?;
    let mut history = match (load(&transaction)?, create) {
        (Some(history), false) => history,
        (None, true) => {
            let catalog = plan.origin.as_ref().map(|origin| origin.catalog.clone());
            let history = History::start(plan.sources.clone(), plan.sinks.clone(), catalog)?;
            initialize(&transaction, &history)?;
            history
        }
        (Some(_), true) => return error::invalid("the ledger already exists"),
        (None, false) => return error::invalid("the ledger is empty; pass --create to start it"),
    };
    ledger.expect(&history)?;
    if identity(&ledger.path)? != file {
        return error::ledger("the ledger was replaced meanwhile. Try again");
    }
    let baseline = history.entries.len();
    let decisions = history.admit(kernel, plan)?;
    for (change, decision) in plan.steps.iter().zip(&decisions) {
        let entry = Entry {
            change: change.clone(),
            decision: decision.clone(),
            basis: plan.basis(),
        };
        store(&transaction, &mut history, entry)?;
    }
    transaction.commit().map_err(Error::ledger)?;
    Ok(Admission {
        baseline,
        decisions,
        head: history.head,
    })
}
