//! The history of a fleet: every change that was decided, in order, with its decision. The
//! fleet's current state is what the approved changes add up to, and is stored nowhere else.
//!
//! - `history`: a history in memory, its chain of hashes, and what may be added to it
//! - `file`: the SQLite file a history is kept in, and commands that read or add to it once
//! - `open`: a ledger that stays open for one decision after another

mod file;
mod history;
mod open;

pub use file::{LedgerFile, preview, read_unverified, read_verified, record, with_lock_at_head};
pub use history::{Entry, History, MAX_BUNDLE, RecordedDecisions, Replay};
pub(crate) use open::OpenLedger;
