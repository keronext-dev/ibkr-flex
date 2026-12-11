//! Stable, storage-agnostic contracts for credentials used by local clients.
//! This crate deliberately contains no persistence, cryptography, broker, or
//! product-specific credential type.

use std::{collections::BTreeMap, env, fmt};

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

    /// Borrows the secret for adapters that must deserialize an already-owned
    /// value without moving it out of their storage snapshot.
    pub fn expose_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

pub trait CredentialStore {
    fn get(&self, reference: &CredentialReference) -> Result<SecretValue, CredentialError>;
}

/// Non-persistent resolver intended for automation and the migration period.
/// It accepts only references such as `env:KERONEXT_API_KEY`.
pub struct EnvironmentCredentialStore;

impl CredentialStore for EnvironmentCredentialStore {
    fn get(&self, reference: &CredentialReference) -> Result<SecretValue, CredentialError> {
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

/// Deterministic store for tests and for callers that assemble credentials
/// outside a local vault. It intentionally has no persistence.
#[derive(Default)]
pub struct InMemoryCredentialStore {
    entries: BTreeMap<String, String>,
}

impl InMemoryCredentialStore {
    pub fn put(&mut self, reference: CredentialReference, value: SecretValue) {
        self.entries.insert(reference.0, value.expose());
    }
}

impl CredentialStore for InMemoryCredentialStore {
    fn get(&self, reference: &CredentialReference) -> Result<SecretValue, CredentialError> {
        self.entries
            .get(reference.as_str())
            .cloned()
            .map(SecretValue::new)
            .ok_or(CredentialError::NotAvailable)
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

    #[test]
    fn in_memory_store_is_an_interchangeable_credential_source() {
        let reference = CredentialReference::parse("test:flex-token").unwrap();
        let mut store = InMemoryCredentialStore::default();
        store.put(reference.clone(), SecretValue::new("secret"));
        assert_eq!(store.get(&reference).unwrap().expose(), "secret");
    }
}
