use super::Providers;
use crate::openshell::events::{Event, RecordedEndpoint};

fn at(hosts: &[&str]) -> Vec<RecordedEndpoint> {
    let reached = |host: &&str| RecordedEndpoint {
        host: host.to_string(),
        ports: vec![443],
    };
    hosts.iter().map(reached).collect()
}

fn asked(profile: &str, hosts: &[&str]) -> Event {
    Event::ProfileAllowed {
        profile: profile.into(),
        endpoints: at(hosts),
    }
}

fn imported(profile: &str) -> Event {
    Event::ProfileImported {
        profile: profile.into(),
    }
}

fn provider(name: &str, profile: &str) -> [Event; 2] {
    let provider = name.to_string();
    let profile = profile.to_string();
    [
        Event::ProviderAllowed {
            provider: provider.clone(),
            profile,
        },
        Event::ProviderCreated { provider },
    ]
}

fn of(events: impl IntoIterator<Item = Event>) -> Providers {
    let mut providers = Providers::default();
    events.into_iter().for_each(|event| providers.apply(&event));
    providers
}

fn hosts(providers: &Providers, provider: &str) -> Vec<String> {
    let reached = providers.endpoints_of(provider).unwrap();
    reached.into_iter().map(|reached| reached.host).collect()
}

/// A profile and a provider are known once the gateway reports them. Until then there may be
/// an older one under the name.
#[test]
fn a_provider_reaches_what_its_profile_names_once_both_are_reported() {
    let mut providers = of([asked("team/git", &["git.test"])]);
    let missing = |found: crate::error::Result<()>, what: &str| {
        let reason = found.unwrap_err().to_string();
        assert!(reason.contains(what), "{reason}");
    };
    let kind = providers.check_provider("team/mine", "team/git");
    missing(kind, "profile git for the workspace team");
    missing(
        providers.check_provider("team/mine", "git"),
        "for the platform",
    );
    providers.apply(&imported("team/git"));
    assert_eq!(providers.check_provider("team/mine", "team/git"), Ok(()));

    let reach = |providers: &Providers| providers.endpoints_of("team/mine").map(drop);
    missing(reach(&providers), "creating the provider team/mine");
    let [asking, created] = provider("team/mine", "team/git");
    providers.apply(&asking);
    assert!(
        providers.is_new_provider_report("team/mine")
            && !providers.is_new_provider_report("team/other")
    );
    missing(reach(&providers), "creating the provider team/mine");
    providers.apply(&created);
    assert!(!providers.is_new_provider_report("team/mine"));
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
    providers.apply(&again);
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
    assert_eq!(providers.check_profile("team/git", &wider), Ok(()));
    assert_eq!(providers.check_provider("team/mine", "team/other"), Ok(()));

    providers.attach("team/box", &["team/mine".into()]);
    assert!(
        providers.is_attached("team/box", "team/mine")
            && !providers.is_attached("team/box", "team/other")
    );
    for profile in ["team/git", "git"] {
        let reason = providers.check_profile(profile, &wider).unwrap_err();
        assert!(
            reason
                .to_string()
                .contains("has or had a provider of the type"),
            "{reason}"
        );
    }
    assert_eq!(
        providers.check_profile("team/git", &at(&["a.test"])),
        Ok(())
    );
    assert_eq!(providers.check_profile("other/git", &wider), Ok(()));
    assert!(providers.check_provider("team/mine", "team/other").is_err());
    assert_eq!(providers.check_provider("team/mine", "team/git"), Ok(()));
    assert_eq!(providers.check_provider("team/new", "team/git"), Ok(()));

    providers.detach_all("team/box");
    assert_eq!(providers.check_profile("team/git", &wider), Ok(()));
    assert_eq!(providers.check_provider("team/mine", "team/other"), Ok(()));
}

/// A report counts once, for a profile that was let through. An import that covers one of the
/// platform's nobody saw could give way to it later.
#[test]
fn an_import_is_known_once_and_not_over_an_unknown_one() {
    let mut providers = of([asked("a/git", &["x.test"])]);
    assert!(
        providers.is_new_import_report("a/git", false)
            && !providers.is_new_import_report("b/git", false)
    );
    assert!(!providers.is_new_import_report("a/git", true));
    providers.apply(&asked("git", &[]));
    assert!(!providers.is_new_import_report("a/git", true));
    providers.apply(&imported("git"));
    assert!(providers.is_new_import_report("a/git", true));
    providers.apply(&imported("a/git"));
    assert!(
        !providers.is_new_import_report("a/git", false)
            && !providers.is_new_import_report("git", false)
    );

    assert!(
        !providers.widens_profile("a/git", &at(&["x.test"]))
            && !providers.widens_profile("git", &[])
    );
    assert!(
        providers.widens_profile("a/git", &at(&["y.test"]))
            && providers.widens_profile("b/git", &[])
    );
}
