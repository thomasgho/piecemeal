use super::read;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

type Lists = BTreeMap<String, Vec<String>>;

fn lists(text: &str) -> Result<Lists, String> {
    read(text.as_bytes(), 1 << 20).map_err(|error| error.to_string())
}

#[test]
fn requires_quotes() {
    let quoted = "a: [plain, 'no', '1', \"null\", '0x10', 1.2.3]";
    let expected = ["plain", "no", "1", "null", "0x10", "1.2.3"];
    assert_eq!(lists(quoted).unwrap()["a"], expected);
    for bare in ["1", "1.0", "1e3", "0x10", "true", "null", "~"] {
        assert!(lists(&format!("a: [{bare}]")).is_err(), "{bare}");
    }
}

#[test]
fn rejects_ambiguous_yaml() {
    for text in [
        "a: [x]\na: [y]",
        "a: [x]\n---\na: [y]",
        "x: &x {a: [y]}\n<<: *x",
    ] {
        assert!(lists(text).is_err(), "{text}");
    }
}

#[test]
fn limits_expansion() {
    let started = Instant::now();
    let deep = format!("a: {}", "[".repeat(1 << 19));
    let item = vec!["x"; 1000].join(", ");
    let aliases = format!("a: &a [{item}]\nb: [{}]", vec!["*a"; 10_000].join(", "));
    for text in [deep, aliases] {
        assert!(read::<serde_json::Value>(text.as_bytes(), 1 << 20).is_err());
    }
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(read::<Lists>("a: [x]".as_bytes(), 3).is_err());
}
