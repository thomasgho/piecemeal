use super::{Outcome, Providers};
use crate::openshell::record::{Event, Reached};

fn at(hosts: &[&str]) -> Vec<Reached> {
    let reached = |host: &&str| Reached {
        host: host.to_string(),
        ports: vec![443],
    };
    hosts.iter().map(reached).collect()
}

fn asked(profile: &str, importing: bool, hosts: &[&str]) -> Event {
    Event::Profile {
        profile: profile.into(),
        importing,
        endpoints: at(hosts),
    }
}

fn imported(profile: &str, hosts: &[&str]) -> Event {
    Event::ProfileReported {
        profile: profile.into(),
        imported: true,
        endpoints: at(hosts),
    }
}

fn provider(name: &str, kind: &str) -> [Event; 2] {
    let provider = name.to_string();
    let kind = kind.to_string();
    [
        Event::Provider {
            provider: provider.clone(),
            kind,
        },
        Event::ProviderCreated { provider },
    ]
}

fn of(events: impl IntoIterator<Item = Event>) -> Providers {
    let mut providers = Providers::default();
    events.into_iter().for_each(|event| providers.take(&event));
    providers
}

fn hosts(providers: &Providers, provider: &str) -> Vec<String> {
    let reached = providers.reach(provider).unwrap();
    reached.into_iter().map(|reached| reached.host).collect()
}

/// A profile and a provider are known once the gateway reports them. Until then there may be
/// an older one under the name.
#[test]
fn a_provider_reaches_what_its_profile_names_once_both_are_reported() {
    let mut providers = of([asked("team/git", true, &["git.test"])]);
    let missing = |found: Result<(), String>, what: &str| {
        let reason = found.unwrap_err();
        assert!(reason.contains(what), "{reason}");
    };
    let kind = providers.may_be("team/mine", "team/git");
    missing(kind, "profile git for the workspace team");
    missing(providers.may_be("team/mine", "git"), "for the platform");
    providers.take(&imported("team/git", &["git.test"]));
    assert_eq!(providers.may_be("team/mine", "team/git"), Ok(()));

    let reach = |providers: &Providers| providers.reach("team/mine").map(drop);
    missing(reach(&providers), "creating the provider team/mine");
    let [asking, created] = provider("team/mine", "team/git");
    providers.take(&asking);
    assert!(providers.awaits("team/mine") && !providers.awaits("team/other"));
    missing(reach(&providers), "creating the provider team/mine");
    providers.take(&created);
    assert!(!providers.awaits("team/mine"));
    assert_eq!(hosts(&providers, "team/mine"), ["git.test"]);
}

/// Which of the changes let through the gateway made last is not known, and a provider of
/// a workspace falls back on the platform's profile.
#[test]
fn a_provider_counts_for_all_it_could_ever_reach() {
    let events = [
        asked("team/git", true, &["a.test"]),
        imported("team/git", &["a.test"]),
        asked("team/git", false, &["b.test"]),
        asked("git", true, &["c.test"]),
        asked("other/git", true, &["d.test"]),
    ];
    let providers = of(events.into_iter().chain(provider("team/mine", "team/git")));
    assert_eq!(
        hosts(&providers, "team/mine"),
        ["a.test", "b.test", "c.test"]
    );
    let mut providers = providers;
    let [again, _] = provider("team/mine", "other/git");
    providers.take(&again);
    assert_eq!(hosts(&providers, "team/mine").len(), 4);
    // One of the platform's own scope never means a workspace's.
    let events = [
        asked("team/git", true, &["a.test"]),
        asked("git", true, &["c.test"]),
        imported("git", &["c.test"]),
    ];
    let providers = of(events.into_iter().chain(provider("team/mine", "git")));
    assert_eq!(hosts(&providers, "team/mine"), ["c.test"]);
}

/// What would come to every sandbox that has a provider is not decided for each, so it is
/// refused while one has it.
#[test]
fn a_profile_or_provider_in_use_is_not_widened() {
    let events = [
        asked("team/git", true, &["a.test"]),
        imported("team/git", &["a.test"]),
        asked("team/other", true, &["o.test"]),
        imported("team/other", &["o.test"]),
    ];
    let mut providers = of(events.into_iter().chain(provider("team/mine", "team/git")));
    let wider = at(&["a.test", "b.test"]);
    assert_eq!(providers.may_reach("team/git", &wider), Ok(()));
    assert_eq!(providers.may_be("team/mine", "team/other"), Ok(()));

    providers.give("team/box", &["team/mine".into()]);
    assert!(providers.has("team/box", "team/mine") && !providers.has("team/box", "team/other"));
    for profile in ["team/git", "git"] {
        let reason = providers.may_reach(profile, &wider).unwrap_err();
        assert!(reason.contains("has the provider team/mine"), "{reason}");
    }
    assert_eq!(providers.may_reach("team/git", &at(&["a.test"])), Ok(()));
    assert_eq!(providers.may_reach("other/git", &wider), Ok(()));
    assert!(providers.may_be("team/mine", "team/other").is_err());
    assert_eq!(providers.may_be("team/mine", "team/git"), Ok(()));
    assert_eq!(providers.may_be("team/new", "team/git"), Ok(()));

    providers.free("team/box");
    assert_eq!(providers.may_reach("team/git", &wider), Ok(()));
    assert_eq!(providers.may_be("team/mine", "team/other"), Ok(()));
}

/// The gateway reports an import without its workspace, so a report that could be about two
/// is taken for neither.
#[test]
fn a_report_of_an_import_is_taken_only_for_the_one_it_must_be_about() {
    let mut providers = of([
        asked("a/git", true, &["x.test"]),
        asked("b/git", true, &["y.test"]),
        asked("c/git", false, &["z.test"]),
    ]);
    let told = |providers: &Providers, id: &str, outcome| {
        let event = providers.reported(id, &outcome)?;
        let Event::ProfileReported { profile, .. } = event else {
            panic!("{event:?}");
        };
        Some(profile)
    };
    let found = |providers: &Providers, hosts: &[&str], covers| {
        let endpoints = at(hosts);
        told(providers, "git", Outcome::Imported { endpoints, covers })
    };
    assert_eq!(found(&providers, &["x.test"], false), Some("a/git".into()));
    assert_eq!(found(&providers, &["y.test"], false), Some("b/git".into()));
    // A replacement is not reported as an import, and neither is what nobody asked for.
    assert_eq!(found(&providers, &["z.test"], false), None);
    assert_eq!(told(&providers, "other", Outcome::Refused), None);
    // Either of the two could have been refused.
    assert_eq!(told(&providers, "git", Outcome::Refused), None);

    // Each report answers one import. The second under `a` is still awaited.
    providers.take(&asked("a/git", true, &["x.test"]));
    providers.take(&imported("a/git", &["x.test"]));
    assert_eq!(found(&providers, &["x.test"], false), Some("a/git".into()));
    providers.take(&asked("b/git", true, &["x.test"]));
    assert_eq!(found(&providers, &["x.test"], false), None);
    providers.take(&imported("a/git", &["x.test"]));
    assert_eq!(found(&providers, &["x.test"], false), Some("b/git".into()));

    // An import that covers a platform profile nobody saw could give way to it later.
    assert_eq!(found(&providers, &["y.test"], true), None);
    providers.take(&asked("git", true, &["p.test"]));
    assert_eq!(found(&providers, &["y.test"], true), None);
    providers.take(&imported("git", &["p.test"]));
    assert_eq!(found(&providers, &["y.test"], true), Some("b/git".into()));
}

/// An import that is refused, as one sent twice is, is no longer awaited. It does not count
/// as the one there is.
#[test]
fn an_import_that_was_refused_does_not_stand_in_the_way() {
    let mut providers = of([asked("a/git", true, &["x.test"])]);
    let refused = providers.reported("git", &Outcome::Refused).unwrap();
    providers.take(&refused);
    assert_eq!(providers.reported("git", &Outcome::Refused), None);
    assert!(providers.may_be("a/mine", "a/git").is_err());

    providers.take(&asked("b/git", true, &["x.test"]));
    let outcome = Outcome::Imported {
        endpoints: at(&["x.test"]),
        covers: false,
    };
    let report = providers.reported("git", &outcome);
    assert_eq!(report, Some(imported("b/git", &["x.test"])));
}
