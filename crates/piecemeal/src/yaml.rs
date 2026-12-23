use crate::error::{self, Error, Result};
use serde::de::DeserializeOwned;
use serde_saphyr::{
    DuplicateKeyPolicy, MergeKeyPolicy, SnippetMode, UserMessageFormatter, budget, options,
    render_options,
};
use std::io::Read;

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
mod tests;
