use crate::error::{self, Error, Result};
use serde::de::DeserializeOwned;
use serde_saphyr::{
    DuplicateKeyPolicy, MergeKeyPolicy, SnippetMode, UserMessageFormatter, budget, options,
    render_options,
};
use std::io::Read;

/// Reads one YAML document of at most `limit` bytes.
///
/// The files come from people and agents, and are read strictly. A key may not appear twice.
/// Text that YAML could also read as a number, a boolean or null must be quoted, so that a
/// name is what its author sees. The library's limits on nesting, aliases and the number of
/// values stop a small file from growing without bound.
pub(crate) fn read<T: DeserializeOwned>(input: impl Read, limit: usize) -> Result<T> {
    let options = options! {
        budget: budget! {
            max_reader_input_bytes: Some(limit),
            max_documents: 1,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        no_schema: true,
    };
    let mut data = Vec::new();
    let limit = limit as u64;
    let mut input = input.take(limit + 1);
    input.read_to_end(&mut data).map_err(Error::invalid)?;
    if data.len() as u64 > limit {
        return error::invalid(format!("the file exceeds {} MiB", limit / (1024 * 1024)));
    }
    serde_saphyr::from_slice_with_options(&data, options).map_err(|error| {
        let plain = render_options! {
            formatter: &UserMessageFormatter,
            snippets: SnippetMode::Off,
        };
        Error::invalid(error.render_with_options(plain))
    })
}

#[cfg(test)]
mod tests {
    use super::read;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    type Lists = BTreeMap<String, Vec<String>>;

    fn lists(text: &str) -> Result<Lists, String> {
        read(text.as_bytes(), 1 << 20).map_err(|error| error.to_string())
    }

    #[test]
    fn text_that_could_be_another_value_must_be_quoted() {
        let quoted = "a: [plain, 'no', '1', \"null\", '0x10', 1.2.3]";
        let expected = ["plain", "no", "1", "null", "0x10", "1.2.3"];
        assert_eq!(lists(quoted).unwrap()["a"], expected);
        for bare in ["1", "1.0", "1e3", "0x10", "true", "null", "~"] {
            assert!(lists(&format!("a: [{bare}]")).is_err(), "{bare}");
        }
    }

    #[test]
    fn what_could_be_read_in_two_ways_is_refused() {
        for text in [
            "a: [x]\na: [y]",
            "a: [x]\n---\na: [y]",
            "x: &x {a: [y]}\n<<: *x",
        ] {
            assert!(lists(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_small_file_cannot_take_long_or_grow_without_bound() {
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
}
