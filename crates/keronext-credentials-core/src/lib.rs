//! Stable, storage-agnostic contracts for credentials used by local Keronext
//! clients. This crate deliberately contains no persistence or cryptography.

use std::{env, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialKind {
    IbkrFlexWebServiceToken,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CredentialScope {
    LocalPortfolioProfile { profile: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CredentialReference(String);

impl CredentialReference {
    /// Parses an opaque reference. The `env:` resolver is the only adapter
    /// supplied by this crate; a future encrypted vault can add `vault:`
    /// references without changing callers.
    pub fn parse(value: impl Into<String>) -> Result<Self, CredentialError> {
        let value = value.into();
        let (scheme, identifier) = value
            .split_once(':')
            .ok_or(CredentialError::InvalidReference)?;
        if scheme.is_empty() || identifier.is_empty() {
            return Err(CredentialError::InvalidReference);
        }
        if scheme == "env"
            && !identifier
                .chars()
                .all(|character| character == '_' || character.is_ascii_alphanumeric())
        {
            return Err(CredentialError::InvalidReference);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(self) -> String {
        self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

pub trait CredentialStore {
    fn resolve(
        &self,
        reference: &CredentialReference,
        expected_kind: CredentialKind,
        scope: &CredentialScope,
    ) -> Result<SecretValue, CredentialError>;
}

/// Non-persistent resolver intended for automation and the migration period.
/// It accepts only references such as `env:KERONEXT_API_KEY`.
pub struct EnvironmentCredentialStore;

impl CredentialStore for EnvironmentCredentialStore {
    fn resolve(
        &self,
        reference: &CredentialReference,
        _expected_kind: CredentialKind,
        _scope: &CredentialScope,
    ) -> Result<SecretValue, CredentialError> {
        let variable = reference
            .as_str()
            .strip_prefix("env:")
            .ok_or(CredentialError::UnsupportedReference)?;
        let secret = env::var(variable).map_err(|_| CredentialError::NotAvailable)?;
        if secret.trim().is_empty() {
            return Err(CredentialError::NotAvailable);
        }
        Ok(SecretValue(secret))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialError {
    InvalidReference,
    UnsupportedReference,
    NotAvailable,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidReference => formatter.write_str("invalid credential reference"),
            Self::UnsupportedReference => formatter.write_str("unsupported credential reference"),
            Self::NotAvailable => formatter.write_str("credential is not available"),
        }
    }
}

impl std::error::Error for CredentialError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_an_environment_reference() {
        assert_eq!(
            CredentialReference::parse("env:FLEX_PEA_CASH_TOKEN")
                .unwrap()
                .as_str(),
            "env:FLEX_PEA_CASH_TOKEN"
        );
    }

    #[test]
    fn refuses_an_invalid_environment_reference() {
        assert_eq!(
            CredentialReference::parse("env:BAD-NAME").unwrap_err(),
            CredentialError::InvalidReference
        );
    }

    #[test]
    fn secret_values_are_redacted_in_debug_output() {
        let value = SecretValue("do-not-log".to_owned());
        assert_eq!(format!("{value:?}"), "[REDACTED]");
    }
}
