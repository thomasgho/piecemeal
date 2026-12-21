//! Every operation an OpenShell v0.1.12 gateway lets an interceptor see, and how this adapter
//! treats it. A test compares the list with upstream's own, in `integrations/openshell`, so
//! that an operation a later version adds is noticed.

/// What an operation can do to what a sandbox reaches, as far as this adapter reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// Read, turned into a grant and decided.
    Decided,
    /// Can widen what a sandbox reaches in a way that is not modelled, so it is asked about
    /// and never approved.
    Unresolved(&'static str),
    /// Cannot widen what a sandbox the ledger holds reaches, so it is not asked about.
    Unaffected(&'static str),
}

use Coverage::{Decided, Unaffected, Unresolved};

const NARROWS: Coverage = Unaffected("takes reach away or ends a lifetime");
const RESUMES: Coverage = Unaffected("resumes a sandbox with the grants it had");
const CREDENTIAL: Coverage = Unaffected("changes a credential, not where traffic goes");
const DRAFT: Coverage = Unaffected("changes a proposal that is not in force until approved");

pub const OPERATIONS: [(&str, Coverage); 30] = [
    ("openshell.v1.OpenShell/CreateSandbox", Decided),
    ("openshell.v1.OpenShell/UpdateConfig", Decided),
    ("openshell.v1.OpenShell/AttachSandboxProvider", Decided),
    (
        "openshell.v1.OpenShell/ExposeService",
        Unresolved("an exposed service answers callers the policy does not name"),
    ),
    (
        "openshell.v1.OpenShell/SubmitPolicyAnalysis",
        Unresolved("the gateway can approve what it proposes without another call"),
    ),
    (
        "openshell.v1.OpenShell/ApproveDraftChunk",
        Unresolved("merges a proposed rule into the policy in force"),
    ),
    (
        "openshell.v1.OpenShell/ApproveAllDraftChunks",
        Unresolved("merges proposed rules into the policy in force"),
    ),
    ("openshell.v1.OpenShell/EditDraftChunk", DRAFT),
    ("openshell.v1.OpenShell/RejectDraftChunk", NARROWS),
    ("openshell.v1.OpenShell/UndoDraftChunk", NARROWS),
    ("openshell.v1.OpenShell/ClearDraftChunks", NARROWS),
    ("openshell.v1.OpenShell/DetachSandboxProvider", NARROWS),
    ("openshell.v1.OpenShell/DeleteSandbox", NARROWS),
    ("openshell.v1.OpenShell/StopSandbox", NARROWS),
    ("openshell.v1.OpenShell/SuspendSandbox", NARROWS),
    ("openshell.v1.OpenShell/DeleteService", NARROWS),
    ("openshell.v1.OpenShell/RevokeSshSession", NARROWS),
    ("openshell.v1.OpenShell/StartSandbox", RESUMES),
    ("openshell.v1.OpenShell/ResumeSandbox", RESUMES),
    (
        "openshell.v1.OpenShell/CreateSshSession",
        Unaffected("an operator's own way in, which no policy covers"),
    ),
    ("openshell.v1.OpenShell/CreateProvider", Decided),
    ("openshell.v1.OpenShell/ImportProviderProfiles", Decided),
    ("openshell.v1.OpenShell/UpdateProviderProfiles", Decided),
    (
        "openshell.v1.OpenShell/UpdateProvider",
        Unaffected("cannot change a provider's type, which says what it adds"),
    ),
    (
        "openshell.v1.OpenShell/DeleteProvider",
        Unaffected("deletes a provider that no sandbox has"),
    ),
    (
        "openshell.v1.OpenShell/DeleteProviderProfile",
        Unaffected("deletes a profile that no provider names"),
    ),
    (
        "openshell.v1.OpenShell/ConfigureProviderRefresh",
        CREDENTIAL,
    ),
    ("openshell.v1.OpenShell/DeleteProviderRefresh", CREDENTIAL),
    (
        "openshell.v1.OpenShell/RotateProviderCredential",
        CREDENTIAL,
    ),
    (
        "openshell.v1.SandboxUpdates/UpdateSandbox",
        Unaffected("changes a stopped sandbox's image, command or environment"),
    ),
];

/// The operations the gateway must report once it has carried them out.
pub const REPORTED: [&str; 4] = [
    "openshell.v1.OpenShell/CreateSandbox",
    "openshell.v1.OpenShell/ImportProviderProfiles",
    "openshell.v1.OpenShell/CreateProvider",
    "openshell.v1.OpenShell/DeleteSandbox",
];

/// The operation that the interceptor also changes, by adding annotations to its profiles.
pub const IMPORT_PROFILES: &str = "openshell.v1.OpenShell/ImportProviderProfiles";

/// The operations the gateway must ask about: those decided and those never approved.
pub fn asked_about() -> impl Iterator<Item = &'static str> {
    let needs_answer = |(_, coverage): &&(&str, Coverage)| !matches!(coverage, Unaffected(_));
    OPERATIONS
        .iter()
        .filter(needs_answer)
        .map(|(operation, _)| *operation)
}

/// Why an operation that is asked about is never approved, if that is so.
pub fn never_approved(service: &str, method: &str) -> Option<&'static str> {
    let named =
        |(operation, _): &&(&str, Coverage)| operation.split_once('/') == Some((service, method));
    match OPERATIONS.iter().find(named) {
        Some((_, Unresolved(reason))) => Some(reason),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Coverage, OPERATIONS, asked_about};
    use std::collections::BTreeSet;

    /// Upstream's own list, from `crates/openshell-gateway-interceptors/src/routes.rs`.
    const INTERCEPTABLE: &str =
        include_str!("../../integrations/openshell/v0.1.12/interceptable.txt");

    #[test]
    fn every_operation_an_interceptor_can_see_is_classified() {
        let upstream: BTreeSet<&str> = INTERCEPTABLE.lines().collect();
        let classified: BTreeSet<&str> =
            OPERATIONS.iter().map(|(operation, _)| *operation).collect();
        assert_eq!(classified, upstream);
        assert_eq!(classified.len(), OPERATIONS.len());
        let decided = |(_, coverage): &&(&str, Coverage)| *coverage == Coverage::Decided;
        assert_eq!(OPERATIONS.iter().filter(decided).count(), 6);
        assert_eq!(asked_about().count(), 10);
    }
}
