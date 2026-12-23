use super::{Catalog, ReleasePoint, Role, is_address};

const EXAMPLE: &str = include_str!("../../../../examples/shared-store/catalog.yaml");

#[test]
fn reads_example() {
    let catalog = Catalog::read(EXAMPLE.as_bytes()).unwrap();
    assert_eq!(catalog.fleet(), "example");
    for (host, role) in [
        (
            "customers.internal.test",
            Role::Source {
                node: "customer-data".into(),
            },
        ),
        (
            "docs.internal.test",
            Role::Store {
                node: "docs".into(),
            },
        ),
        (
            "collector.public.test",
            Role::Sink {
                node: "release-collector".into(),
            },
        ),
        ("inference.internal.test", Role::Trusted),
    ] {
        assert_eq!(catalog.role_of(host, 443), Some(&role));
        assert_eq!(catalog.role_of(host, 80), None);
    }

    let moved = EXAMPLE.replace("default: public\n", "").replacen(
        "version: 1",
        "default: public\nversion: 1",
        1,
    );
    let same = Catalog::read(moved.as_bytes()).unwrap();
    let recorded = Catalog::from_recorded(catalog.text()).unwrap();
    assert!(recorded.places().eq(catalog.places()) && recorded.fleet() == "example");
    for other in [format!("{} ", catalog.text()), "{}".into(), "0".repeat(64)] {
        assert!(Catalog::from_recorded(&other).is_err(), "{other}");
    }
    assert_eq!(same.text(), catalog.text());
    for (old, new) in [
        ("fleet: example", "fleet: other"),
        ("  docs:", "  wiki:"),
        (":443\nsinks", ":8443\nsinks"),
        ("trusted:", "trusted:\n  - https://more.test"),
    ] {
        assert!(EXAMPLE.contains(old), "{old}");
        let changed = Catalog::read(EXAMPLE.replacen(old, new, 1).as_bytes()).unwrap();
        assert_ne!(changed.text(), catalog.text(), "{new}");
    }
}

#[test]
fn reads_release_points() {
    let plain = Catalog::read(EXAMPLE.as_bytes()).unwrap();
    assert!(plain.release_points().is_empty());
    let names = ["customer-data", "docs", "public", "release-collector"];
    assert!(plain.names().into_iter().eq(names));

    let endpoint = "    endpoint: https://collector.public.test:443";
    let serving = format!("{endpoint}\n    releases: http://releases.internal.test:8080");
    let serving = EXAMPLE.replace(endpoint, &serving);
    let catalog = Catalog::read(serving.as_bytes()).unwrap();
    let released = Role::ReleasePoint {
        node: "release-collector.releases".into(),
        sink: "release-collector".into(),
    };
    assert_eq!(
        catalog.role_of("releases.internal.test", 8080),
        Some(&released)
    );
    let served = ReleasePoint {
        node: "release-collector.releases".into(),
        sink: "release-collector".into(),
    };
    assert_eq!(catalog.release_points(), [served]);
    let added = &catalog.names() - &plain.names();
    assert!(added.into_iter().eq(["release-collector.releases"]));
    assert_eq!(catalog.sinks(), ["release-collector"]);
    assert_ne!(catalog.text(), plain.text());

    let taken = serving.replace("  docs:", "  release-collector.releases:");
    let taken = Catalog::read(taken.as_bytes()).unwrap_err().to_string();
    assert!(taken.contains("listed twice"), "{taken}");
    let twice = serving.replace(":8080", "").replace(
        "http://releases.internal.test",
        "https://docs.internal.test",
    );
    assert!(Catalog::read(twice.as_bytes()).is_err());
    for odd in ["a/exp", "..", ".a"] {
        let named = serving.replace("  release-collector:", &format!("  {odd}:"));
        let refused = Catalog::read(named.as_bytes()).unwrap_err().to_string();
        assert!(refused.contains("may not hold a /"), "{odd}: {refused}");
    }
}

#[test]
fn tells_addresses_from_names() {
    for host in [
        "10.0.5.20",
        "167772180",
        "0x0a000514",
        "10.0.0.*",
        "*.*.*.*",
        "**.0.5",
        "1*.0.0.5",
        "api.*",
        "x.0*",
    ] {
        assert!(is_address(host), "{host}");
    }
    for host in [
        "example.com",
        "*.example.com",
        "**.test",
        "a1.b2",
        "10.0.0.5.nip.io",
        "x.a*",
    ] {
        assert!(!is_address(host), "{host}");
    }
}

#[test]
fn reads_a_catalog_of_one_mebibyte() {
    let padded = |size: usize| format!("{EXAMPLE}#{}\n", "x".repeat(size - EXAMPLE.len() - 2));
    assert!(Catalog::read(padded(1 << 20).as_bytes()).is_ok());
    let error = Catalog::read(padded((1 << 20) + 1).as_bytes()).unwrap_err();
    assert!(error.to_string().contains("exceeds 1 MiB"), "{error}");
}

#[test]
fn rejects_invalid_catalogs() {
    let docs = "https://docs.internal.test:443";
    for (old, new, reason) in [
        ("version: 1", "version: 2", "unsupported catalog version"),
        ("default: public", "default: private", "default must be"),
        ("default: public", "", "missing field `default`"),
        ("fleet: example", "fleet: 'a b'", "invalid node name"),
        ("fleet: example", "fleet: null", "null is not allowed"),
        ("  docs:", "  Customer_Data:", "differ only in case"),
        ("  release-collector:", "  Public:", "differ only in case"),
        ("  release-collector:", "  docs:", "docs is listed twice"),
        (docs, "https://Customers.Internal.Test.", "listed twice"),
        (
            docs,
            "https://d.test\n    also: [https://customers.internal.test]",
            "customers.internal.test:443 is listed twice",
        ),
        (
            docs,
            "https://d.test\n    also: [d.test]",
            "must begin with",
        ),
        (docs, "docs.internal.test:443", "must begin with"),
        (docs, "https://docs.internal.test:0", "no valid port"),
        (docs, "https://docs.internal.test:+443", "no valid port"),
        (docs, "https://docs.internal.test:0443", "no valid port"),
        (docs, "https://docs.internal.test:443/repo", "no valid port"),
        (
            docs,
            "https://docs.internal.test/repo",
            "one host and no path",
        ),
        (docs, "https://a@docs.internal.test", "one host and no path"),
        (docs, "'https://*.internal.test'", "one host and no path"),
        (docs, "'https://[::1]:443'", "one host and no path"),
        (docs, "https://0x0a000005", "four decimal numbers"),
        (docs, "https://167772165", "four decimal numbers"),
        (docs, "null", "null is not allowed"),
        (
            "default: public",
            "default: public\nextra: 1",
            "unknown field",
        ),
        (
            "stores:",
            "stores:\n  docs: {endpoint: 'https://d.test'}",
            "duplicate mapping key",
        ),
    ] {
        assert!(EXAMPLE.contains(old), "{old}");
        let error = Catalog::read(EXAMPLE.replacen(old, new, 1).as_bytes()).unwrap_err();
        assert!(error.to_string().contains(reason), "{new}: {error}");
    }
    let empty = "version: 1\nfleet: f\nsecrets: {}\ndefault: public\n";
    let error = Catalog::read(empty.as_bytes()).unwrap_err();
    assert!(error.to_string().contains("no secret"), "{error}");
    let address = EXAMPLE.replacen(docs, "https://10.0.5.20", 1);
    let catalog = Catalog::read(address.as_bytes()).unwrap();
    assert_eq!(
        catalog.role_of("10.0.5.20", 443),
        Some(&Role::Store {
            node: "docs".into()
        })
    );
}
