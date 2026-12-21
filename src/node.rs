use crate::error::{self, Result};

const MAX_NAME: usize = 160;

pub type Edge = [String; 2];

pub(crate) fn similarity_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    if name.len() > MAX_NAME {
        return error::invalid(format!("node name exceeds {MAX_NAME} bytes"));
    }
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:/".contains(&c))
    {
        return error::invalid(format!("invalid node name: {name:?}"));
    }
    Ok(())
}
