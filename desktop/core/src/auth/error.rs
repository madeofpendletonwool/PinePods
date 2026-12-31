//! Why a sign-in failed, in terms a sign-in screen can explain.

use crate::api::ApiError;

/// The oldest server this client signs in to.
pub const MIN_SERVER_VERSION: (u32, u32, u32) = (0, 9, 0);

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LoginError {
    /// Nothing answered at that address. Holds the network error.
    #[error("couldn't reach the server: {0}")]
    Unreachable(String),
    #[error("that address isn't a PinePods server")]
    NotPinepods,
    #[error("the server runs PinePods {0}, which is too old for this app")]
    OldServer(String),
    #[error("incorrect username or password")]
    WrongCredentials,
    #[error("this server only allows signing in with single sign-on")]
    PasswordLoginDisabled,
    #[error("too many sign-in attempts; wait a minute and try again")]
    TooManyAttempts,
    #[error("that code wasn't accepted")]
    MfaRejected,
    #[error("the server didn't accept that API key")]
    KeyRejected,
    /// An OIDC sign-in came back with the server's error code (`no_access`, …).
    #[error("single sign-on failed: {0}")]
    Oidc(String),
    /// The browser came back from a different sign-in than the one started here.
    #[error("that sign-in link doesn't match the sign-in started here")]
    OidcMismatch,
    #[error("{0}")]
    Other(String),
}

impl LoginError {
    /// Reads an error from a sign-in step: a [`LoginError`] it raised, or an
    /// [`ApiError`] underneath.
    pub fn from_anyhow(err: &anyhow::Error) -> Self {
        if let Some(e) = err.downcast_ref::<LoginError>() {
            return e.clone();
        }
        match err.downcast_ref::<ApiError>() {
            Some(ApiError::Network(e)) => Self::Unreachable(e.to_string()),
            Some(ApiError::Unauthorized) => Self::KeyRejected,
            Some(ApiError::Status { status: 429, .. }) => Self::TooManyAttempts,
            _ => Self::Other(format!("{err:#}")),
        }
    }
}

/// Parses `0.9.2` (or `v0.9.2-rc1`) to compare it; `None` for development builds
/// (`dev_mode`) and anything else that isn't a release number.
pub fn parse_version(version: &str) -> Option<(u32, u32, u32)> {
    let core = version.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    let major = parts.next()??;
    let minor = parts.next().flatten().unwrap_or(0);
    let patch = parts.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

/// True when the server's release is older than [`MIN_SERVER_VERSION`].
pub fn is_too_old(version: &str) -> bool {
    parse_version(version).is_some_and(|v| v < MIN_SERVER_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_releases_are_refused() {
        assert!(is_too_old("0.7.10"));
        assert!(is_too_old("v0.8.2"));
        assert!(!is_too_old("0.9.0"));
        assert!(!is_too_old("0.10.0-rc1"));
        assert!(!is_too_old("dev_mode"));
        assert!(!is_too_old(""));
    }
}
