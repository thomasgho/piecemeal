use crate::error;
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::marker::PhantomData;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const MAX_ITEMS: usize = 100_000;
const MAX_TEXT: usize = 300;
// The YAML reader takes time quadratic in how deeply a document nests, before anything
// here sees it. A megabyte of brackets takes minutes.
const DEADLINE: Duration = Duration::from_secs(10);

thread_local! {
    static ITEMS: Cell<usize> = const { Cell::new(0) };
}

/// Reads one YAML document of at most `limit` bytes.
pub(crate) fn read<T>(input: impl Read, limit: u64) -> error::Result<T>
where
    T: DeserializeOwned + Send + 'static,
{
    let mut data = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(error::Error::invalid)?;
    if data.len() as u64 > limit {
        return error::invalid(format!("the file exceeds {} MiB", limit / (1024 * 1024)));
    }
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        ITEMS.set(0);
        _ = done.send(serde_yaml_ng::from_slice(&data).map_err(error::Error::invalid));
    });
    let seconds = DEADLINE.as_secs();
    result.recv_timeout(DEADLINE).map_err(|_| {
        error::Error::invalid(format!("the file took more than {seconds} seconds to read"))
    })?
}

fn bounded<E: Error>(text: &str) -> Result<String, E> {
    if text.len() > MAX_TEXT {
        return Err(E::custom(format!("a value exceeds {MAX_TEXT} bytes")));
    }
    Ok(text.to_string())
}

/// A short string that was written as one. A YAML alias can repeat a long value without
/// repeating its text, and a bare `null` or `1e3` is not a name anyone meant.
pub(crate) struct PlainString(pub(crate) String);

impl<'de> Deserialize<'de> for PlainString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Written;

        impl Visitor<'_> for Written {
            type Value = PlainString;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a string")
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<PlainString, E> {
                bounded(text).map(PlainString)
            }
        }

        deserializer.deserialize_any(Written)
    }
}

/// A short map key, taken as it is written.
struct Key(String);

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Written;

        impl Visitor<'_> for Written {
            type Value = Key;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a key")
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<Key, E> {
                bounded(text).map(Key)
            }
        }

        deserializer.deserialize_str(Written)
    }
}

fn count<E: Error>() -> Result<(), E> {
    let read = ITEMS.get() + 1;
    if read > MAX_ITEMS {
        return Err(E::custom(format!(
            "the file holds more than {MAX_ITEMS} entries"
        )));
    }
    ITEMS.set(read);
    Ok(())
}

/// Reads a list while counting its items against one limit for the whole file. A YAML alias
/// can repeat a list without repeating its text, so the size of the file is no bound.
pub(crate) fn limited_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Counted<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Counted<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = list.next_element()? {
                count()?;
                items.push(item);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(Counted(PhantomData))
}

/// Reads a map under the same limit and refuses a key that appears twice.
pub(crate) fn limited_map<'de, D, T>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Counted<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Counted<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a map")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut items = BTreeMap::new();
            while let Some((Key(key), value)) = map.next_entry::<Key, T>()? {
                count()?;
                if items.contains_key(&key) {
                    return Err(A::Error::custom(format!("{key} appears twice")));
                }
                items.insert(key, value);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_map(Counted(PhantomData))
}
