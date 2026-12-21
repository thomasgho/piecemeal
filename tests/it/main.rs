//! Tests of the installed bundle, which `make build` puts in `dist/`. One program, so that it
//! is linked once and runs its tests side by side. Each folder holds what is about one part:
//!
//! - `kernel`: the kernel as the command runs it, through its protocol
//! - `ledger`: what is recorded, that it cannot be changed, and who shares it
//! - `cli`: the command, given plans, policies and exports
//! - `openshell`: a gateway's operations, in this process and over the socket
//! - `model`: generated fleets and gateways, held to models that share no code with this one

#![allow(
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    clippy::string_slice,
    clippy::wildcard_enum_match_arm
)]

mod cli;
mod kernel;
mod ledger;
mod model;
mod openshell;
mod support;
