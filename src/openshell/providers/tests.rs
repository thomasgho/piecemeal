use super::Providers;
use crate::openshell::record::{Event, Reached};

fn at(hosts: &[&str]) -> Vec<Reached> {
    let reached = |host: &&str| Reached {
        host: host.to_string(),
        ports: vec![443],
    };
    hosts.iter().map(reached).collect()
}

fn asked(profile: &str, hosts: &[&str]) -> Event {
    Event::Profile {
        profile: profile.into(),
        endpoints: at(hosts),
    }
}

fn imported(profile: &str) -> Event {
    Event::ProfileImported {
        profile: profile.into(),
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
    let mut providers = of([asked("team/git", &["git.test"])]);
    let missing = |found: Result<(), String>, what: &str| {
        let reason = found.unwrap_err();
        assert!(reason.contains(what), "{reason}");
    };
    let kind = providers.may_be("team/mine", "team/git");
    missing(kind, "profile git for the workspace team");
    missing(providers.may_be("team/mine", "git"), "for the platform");
    providers.take(&imported("team/git"));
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
        asked("team/git", &["a.test"]),
        imported("team/git"),
        asked("team/git", &["b.test"]),
        asked("git", &["c.test"]),
        asked("other/git", &["d.test"]),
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
        asked("team/git", &["a.test"]),
        asked("git", &["c.test"]),
        imported("git"),
    ];
    let providers = of(events.into_iter().chain(provider("team/mine", "git")));
    assert_eq!(hosts(&providers, "team/mine"), ["c.test"]);
}

/// What would come to every sandbox that has a provider is not decided for each, so it is
/// refused while one has it.
#[test]
fn a_profile_or_provider_in_use_is_not_widened() {
    let events = [
        asked("team/git", &["a.test"]),
        imported("team/git"),
        asked("team/other", &["o.test"]),
        imported("team/other"),
    ];
    let mut providers = of(events.into_iter().chain(provider("team/mine", "team/git")));
    let wider = at(&["a.test", "b.test"]);
    assert_eq!(providers.may_reach("team/git", &wider), Ok(()));
    assert_eq!(providers.may_be("team/mine", "team/other"), Ok(()));

    providers.give("team/box", &["team/mine".into()]);
    assert!(providers.has("team/box", "team/mine") && !providers.has("team/box", "team/other"));
    for profile in ["team/git", "git"] {
        let reason = providers.may_reach(profile, &wider).unwrap_err();
        assert!(
            reason.contains("has or had the provider team/mine"),
            "{reason}"
        );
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

/// A report counts once, for a profile that was let through. An import that covers one of the
/// platform's nobody saw could give way to it later.
#[test]
fn an_import_is_known_once_and_not_over_an_unknown_one() {
    let mut providers = of([asked("a/git", &["x.test"])]);
    assert!(providers.awaits_import("a/git", false) && !providers.awaits_import("b/git", false));
    assert!(!providers.awaits_import("a/git", true));
    providers.take(&asked("git", &[]));
    assert!(!providers.awaits_import("a/git", true));
    providers.take(&imported("git"));
    assert!(providers.awaits_import("a/git", true));
    providers.take(&imported("a/git"));
    assert!(!providers.awaits_import("a/git", false) && !providers.awaits_import("git", false));

    assert!(!providers.is_wider("a/git", &at(&["x.test"])) && !providers.is_wider("git", &[]));
    assert!(providers.is_wider("a/git", &at(&["y.test"])) && providers.is_wider("b/git", &[]));
}
