//! Headers the user adds for an access proxy in front of their server.

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};

const MAX_NAME: usize = 256;
const MAX_VALUE: usize = 8192;

/// Headers the app or HTTP itself sets. Overriding one would break requests.
const RESERVED: &[&str] = &[
    "accept-encoding",
    "api-key",
    "authorization",
    "connection",
    "content-encoding",
    "content-length",
    "content-type",
    "expect",
    "host",
    "if-range",
    "keep-alive",
    "range",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];
const RESERVED_PREFIXES: &[&str] = &["proxy-", "sec-"];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomHeader {
    pub name: String,
    pub value: String,
}

/// Values are secrets, so only the name is ever printed.
impl std::fmt::Debug for CustomHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CustomHeader({})", self.name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderProblem {
    EmptyName,
    InvalidName,
    ReservedName,
    EmptyValue,
    InvalidValue,
    TooLong,
}

pub fn check_name(name: &str) -> Result<(), HeaderProblem> {
    if name.is_empty() {
        return Err(HeaderProblem::EmptyName);
    }
    if name.len() > MAX_NAME {
        return Err(HeaderProblem::TooLong);
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
    {
        return Err(HeaderProblem::InvalidName);
    }
    let lower = name.to_ascii_lowercase();
    if RESERVED.contains(&lower.as_str()) || RESERVED_PREFIXES.iter().any(|p| lower.starts_with(p))
    {
        return Err(HeaderProblem::ReservedName);
    }
    Ok(())
}

pub fn check_value(value: &str) -> Result<(), HeaderProblem> {
    if value.trim().is_empty() {
        return Err(HeaderProblem::EmptyValue);
    }
    if value.len() > MAX_VALUE {
        return Err(HeaderProblem::TooLong);
    }
    if !value.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(HeaderProblem::InvalidValue);
    }
    Ok(())
}

/// The usable ones as a header map, marked sensitive.
pub(super) fn to_map(headers: &[CustomHeader]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for h in headers {
        if check_name(&h.name).is_err() || check_value(&h.value).is_err() {
            continue;
        }
        if let (Ok(name), Ok(mut value)) = (
            HeaderName::from_bytes(h.name.as_bytes()),
            HeaderValue::from_str(&h.value),
        ) {
            value.set_sensitive(true);
            map.insert(name, value);
        }
    }
    map
}
