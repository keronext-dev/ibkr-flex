//! Local vault storage contracts.
//!
//! `PlaintextVault` is a deliberately insecure development backend. Callers
//! must opt into it explicitly and must never use it for production secrets.

use keepass::{
    DatabaseKey,
    config::{DatabaseConfig, KdfConfig},
    db::{Database, fields},
};
use keronext_credentials_core::{
    CredentialError, CredentialReference, CredentialStore, SecretValue,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VaultError {
    InvalidReference,
    NotFound,
    AlreadyLocked,
    Io,
    InvalidDocument,
    UnlockFailed,
    AlreadyInitialized,
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidReference => "invalid credential reference",
            Self::NotFound => "credential is not available",
            Self::AlreadyLocked => "vault is already locked by another process",
            Self::Io => "vault storage operation failed",
            Self::InvalidDocument => "vault document is invalid",
            Self::UnlockFailed => "vault cannot be unlocked",
            Self::AlreadyInitialized => "vault is already initialized",
        })
    }
}

impl std::error::Error for VaultError {}

impl From<CredentialError> for VaultError {
    fn from(_: CredentialError) -> Self {
        Self::InvalidReference
    }
}

/// A file-system lock held while a vault mutation is prepared and committed.
/// The lock is advisory and intentionally contains no secret.
#[derive(Debug)]
pub struct VaultLock {
    path: PathBuf,
}

impl VaultLock {
    pub fn acquire(vault_path: &Path) -> Result<Self, VaultError> {
        let path = vault_path.with_extension("lock");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    VaultError::AlreadyLocked
                } else {
                    VaultError::Io
                }
            })?;
        Ok(Self { path })
    }
}

impl Drop for VaultLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Default, Serialize, Deserialize)]
struct PlaintextDocument {
    entries: BTreeMap<String, String>,
}

const CONFIGURATION_ENTRY: &str = "configuration";
const YAML_FIELD: &str = "yaml";

/// KDBX Argon2id parameters. They are deliberately part of the vault facade,
/// rather than exposed by callers to the underlying KDBX implementation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct KdfParameters {
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

impl Default for KdfParameters {
    fn default() -> Self {
        Self {
            memory_kib: 65_536,
            iterations: 3,
            parallelism: 4,
        }
    }
}

/// Password-encrypted KDBX 4.1 vault.
///
/// This is the stable local-storage facade used by the CLI. Its application
/// API deliberately does not expose the KDBX crate, so its implementation can
/// evolve without changing configuration or collection workflows.
pub struct EncryptedVault {
    path: PathBuf,
    kdf: KdfParameters,
}

/// A vault that has been unlocked by the composition layer. Collection code
/// receives this generic credential source rather than a vault path or a
/// password prompt.
pub struct UnlockedVault<'vault, 'passphrase> {
    vault: &'vault EncryptedVault,
    passphrase: &'passphrase str,
}

impl EncryptedVault {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            kdf: KdfParameters::default(),
        }
    }

    pub fn with_kdf(path: impl Into<PathBuf>, kdf: KdfParameters) -> Result<Self, VaultError> {
        if kdf.memory_kib == 0 || kdf.iterations == 0 || kdf.parallelism == 0 {
            return Err(VaultError::InvalidDocument);
        }
        Ok(Self {
            path: path.into(),
            kdf,
        })
    }

    /// Path of the single rollback copy retained before each successful vault
    /// replacement. The backup remains password-encrypted KDBX data.
    pub fn backup_path(&self) -> PathBuf {
        backup_path(&self.path)
    }

    /// Restores the most recent on-disk rollback copy after first verifying
    /// that it unlocks with the supplied passphrase. The current vault becomes
    /// the next rollback copy, so recovery itself is also reversible.
    pub fn restore_backup(&self, passphrase: &str) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        let backup = fs::read(self.backup_path()).map_err(|_| VaultError::NotFound)?;
        Database::open(
            &mut backup.as_slice(),
            DatabaseKey::new().with_password(passphrase),
        )
        .map_err(|_| VaultError::UnlockFailed)?;
        atomic_write(&self.path, &backup)
    }

    /// Creates an empty encrypted vault. This is deliberately separate from
    /// `put` so an interactive client can make vault initialisation explicit.
    pub fn initialize(&self, passphrase: &str) -> Result<(), VaultError> {
        if passphrase.is_empty() {
            return Err(VaultError::InvalidDocument);
        }
        let _lock = VaultLock::acquire(&self.path)?;
        if self.path.exists() {
            return Err(VaultError::AlreadyInitialized);
        }
        self.write(&PlaintextDocument::default(), passphrase)
    }

    /// Verifies the opening secret once and returns a storage-agnostic
    /// credential source. It does not expose the vault format to callers.
    pub fn unlock<'vault, 'passphrase>(
        &'vault self,
        passphrase: &'passphrase str,
    ) -> Result<UnlockedVault<'vault, 'passphrase>, VaultError> {
        self.read(passphrase)?;
        Ok(UnlockedVault {
            vault: self,
            passphrase,
        })
    }

    pub fn get(
        &self,
        reference: &CredentialReference,
        passphrase: &str,
    ) -> Result<SecretValue, VaultError> {
        let document = self.read(passphrase)?;
        document
            .entries
            .get(reference.as_str())
            .cloned()
            .map(SecretValue::new)
            .ok_or(VaultError::NotFound)
    }

    pub fn references(&self, passphrase: &str) -> Result<Vec<String>, VaultError> {
        Ok(self.read(passphrase)?.entries.into_keys().collect())
    }

    /// Returns a complete in-memory snapshot for callers that need to prepare
    /// and validate a multi-entry change before one atomic replacement.
    pub fn snapshot(&self, passphrase: &str) -> Result<BTreeMap<String, SecretValue>, VaultError> {
        Ok(self
            .read(passphrase)?
            .entries
            .into_iter()
            .map(|(reference, value)| (reference, SecretValue::new(value)))
            .collect())
    }

    /// Replaces all entries in one locked, atomic write. Callers must retain
    /// entries outside their managed namespace in the supplied snapshot.
    pub fn replace_snapshot(
        &self,
        entries: BTreeMap<String, SecretValue>,
        passphrase: &str,
    ) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        let entries = entries
            .into_iter()
            .map(|(reference, value)| (reference, value.expose()))
            .collect();
        self.write(&PlaintextDocument { entries }, passphrase)
    }

    pub fn put(
        &self,
        reference: &CredentialReference,
        secret: SecretValue,
        passphrase: &str,
    ) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        let mut document = self.read(passphrase)?;
        document
            .entries
            .insert(reference.as_str().to_owned(), secret.expose());
        self.write(&document, passphrase)
    }

    /// Removes one opaque reference. The caller is responsible for checking
    /// higher-level associations before removing a shared credential.
    pub fn remove(
        &self,
        reference: &CredentialReference,
        passphrase: &str,
    ) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        let mut document = self.read(passphrase)?;
        if document.entries.remove(reference.as_str()).is_none() {
            return Err(VaultError::NotFound);
        }
        self.write(&document, passphrase)
    }

    fn read(&self, passphrase: &str) -> Result<PlaintextDocument, VaultError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PlaintextDocument::default());
            }
            Err(_) => return Err(VaultError::Io),
        };
        let key = DatabaseKey::new().with_password(passphrase);
        let database =
            Database::open(&mut bytes.as_slice(), key).map_err(|_| VaultError::UnlockFailed)?;
        let mut entries = BTreeMap::new();
        collect_entries(&database, &mut entries)?;
        Ok(PlaintextDocument { entries })
    }

    fn write(&self, document: &PlaintextDocument, passphrase: &str) -> Result<(), VaultError> {
        let mut config = DatabaseConfig::default();
        config.kdf_config = KdfConfig::Argon2id {
            memory: u64::from(self.kdf.memory_kib) * 1024,
            iterations: u64::from(self.kdf.iterations),
            parallelism: self.kdf.parallelism,
            version: argon2::Version::Version13,
        };
        let mut database = Database::with_config(config);
        {
            let mut root = database.root_mut();
            for (reference, value) in &document.entries {
                let mut entry = root.add_entry();
                entry.set_unprotected(fields::TITLE, reference);
                if reference == CONFIGURATION_ENTRY {
                    entry.set_unprotected(YAML_FIELD, value);
                } else {
                    entry.set_protected(fields::PASSWORD, value);
                }
            }
        }
        let mut bytes = Vec::new();
        database
            .save(&mut bytes, &DatabaseKey::new().with_password(passphrase))
            .map_err(|_| VaultError::Io)?;
        atomic_write(&self.path, &bytes)
    }
}

fn collect_entries(
    database: &Database,
    entries: &mut BTreeMap<String, String>,
) -> Result<(), VaultError> {
    for entry in database.iter_all_entries() {
        let title = entry
            .get(fields::TITLE)
            .ok_or(VaultError::InvalidDocument)?;
        let value = if title == CONFIGURATION_ENTRY {
            entry.get(YAML_FIELD).ok_or(VaultError::InvalidDocument)?
        } else {
            entry
                .get(fields::PASSWORD)
                .ok_or(VaultError::InvalidDocument)?
        };
        if entries.insert(title.to_owned(), value.to_owned()).is_some() {
            return Err(VaultError::InvalidDocument);
        }
    }
    Ok(())
}

impl CredentialStore for UnlockedVault<'_, '_> {
    fn get(&self, reference: &CredentialReference) -> Result<SecretValue, CredentialError> {
        self.vault
            .get(reference, self.passphrase)
            .map_err(|_| CredentialError::NotAvailable)
    }
}

fn atomic_write(path: &Path, content: &[u8]) -> Result<(), VaultError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|_| VaultError::Io)?;
    if path.exists() {
        atomic_replace(
            &backup_path(path),
            &fs::read(path).map_err(|_| VaultError::Io)?,
        )?;
    }
    atomic_replace(path, content)
}

fn backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("vault");
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{file_name}.bak"))
}

fn atomic_replace(path: &Path, content: &[u8]) -> Result<(), VaultError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("vault"),
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| VaultError::Io)?;
    if file
        .write_all(content)
        .and_then(|_| file.sync_all())
        .is_err()
    {
        let _ = fs::remove_file(&temporary);
        return Err(VaultError::Io);
    }
    fs::rename(temporary, path).map_err(|_| VaultError::Io)
}

/// Explicitly insecure, plaintext backend for local development only.
pub struct PlaintextVault {
    path: PathBuf,
}

/// Deterministic vault fake for unit tests. It never persists or encrypts a
/// value and must not be used by application code outside tests.
#[derive(Default)]
pub struct InMemoryVault {
    entries: BTreeMap<String, String>,
}

impl InMemoryVault {
    pub fn put(
        &mut self,
        reference: &CredentialReference,
        secret: SecretValue,
    ) -> Result<(), VaultError> {
        self.entries
            .insert(reference.as_str().to_owned(), secret.expose());
        Ok(())
    }

    pub fn get(&self, reference: &CredentialReference) -> Result<SecretValue, VaultError> {
        self.entries
            .get(reference.as_str())
            .cloned()
            .map(SecretValue::new)
            .ok_or(VaultError::NotFound)
    }

    pub fn references(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
}

impl PlaintextVault {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn get(&self, reference: &CredentialReference) -> Result<SecretValue, VaultError> {
        let document = self.read()?;
        document
            .entries
            .get(reference.as_str())
            .cloned()
            .map(SecretValue::new)
            .ok_or(VaultError::NotFound)
    }

    pub fn put(
        &self,
        reference: &CredentialReference,
        secret: SecretValue,
    ) -> Result<(), VaultError> {
        let _lock = VaultLock::acquire(&self.path)?;
        let mut document = self.read().unwrap_or_default();
        document
            .entries
            .insert(reference.as_str().to_owned(), secret.expose());
        self.write(&document)
    }

    fn read(&self) -> Result<PlaintextDocument, VaultError> {
        match fs::read_to_string(&self.path) {
            Ok(value) => toml::from_str(&value).map_err(|_| VaultError::InvalidDocument),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(PlaintextDocument::default())
            }
            Err(_) => Err(VaultError::Io),
        }
    }

    fn write(&self, document: &PlaintextDocument) -> Result<(), VaultError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|_| VaultError::Io)?;
        let temporary = parent.join(format!(
            ".{}.{}.tmp",
            self.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("vault"),
            std::process::id()
        ));
        let content = toml::to_string(document).map_err(|_| VaultError::InvalidDocument)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|_| VaultError::Io)?;
        file.write_all(content.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| VaultError::Io)?;
        fs::rename(temporary, &self.path).map_err(|_| VaultError::Io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("keronext-vault-{name}-{}", std::process::id()))
    }

    #[test]
    fn writes_and_reads_a_secret_without_exposing_it_in_errors() {
        let file = path("round-trip.toml");
        let _ = fs::remove_file(&file);
        let vault = PlaintextVault::new(&file);
        let reference = CredentialReference::parse("vault:ibkr-pea").unwrap();
        vault
            .put(&reference, SecretValue::new("never-log-this"))
            .unwrap();
        assert_eq!(vault.get(&reference).unwrap().expose(), "never-log-this");
        assert!(!format!("{:?}", VaultError::Io).contains("never-log-this"));
        let _ = fs::remove_file(file);
    }

    #[test]
    fn refuses_a_second_writer_lock() {
        let file = path("lock.toml");
        let _ = fs::remove_file(&file);
        let lock = VaultLock::acquire(&file).unwrap();
        assert_eq!(
            VaultLock::acquire(&file).unwrap_err(),
            VaultError::AlreadyLocked
        );
        drop(lock);
        let _ = fs::remove_file(file);
    }

    #[test]
    fn encrypted_vault_round_trips_without_leaking_the_secret_to_disk() {
        let file = path("encrypted.toml");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let reference = CredentialReference::parse("vault:ibkr-pea").unwrap();
        vault
            .put(
                &reference,
                SecretValue::new("secret-on-disk"),
                "correct horse",
            )
            .unwrap();
        assert_eq!(
            vault.get(&reference, "correct horse").unwrap().expose(),
            "secret-on-disk"
        );
        assert!(!String::from_utf8_lossy(&fs::read(&file).unwrap()).contains("secret-on-disk"));
        assert_eq!(
            vault.get(&reference, "wrong horse").unwrap_err(),
            VaultError::UnlockFailed
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn kdbx_v41_uses_the_documented_configuration_and_token_shape() {
        let file = path("kdbx-shape.kdbx");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let mut snapshot = BTreeMap::new();
        snapshot.insert(
            "configuration".to_owned(),
            SecretValue::new("schema_version: 1.0.1\n"),
        );
        snapshot.insert(
            "flex-token:550e8400-e29b-41d4-a716-446655440000".to_owned(),
            SecretValue::new("secret-token"),
        );
        vault.replace_snapshot(snapshot, "passphrase").unwrap();

        let bytes = fs::read(&file).unwrap();
        assert_eq!(&bytes[..4], &[0x03, 0xd9, 0xa2, 0x9a]);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            0xb54b_fb67
        );
        assert_eq!(u16::from_le_bytes(bytes[8..10].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(bytes[10..12].try_into().unwrap()), 4);
        let database = Database::open(
            &mut bytes.as_slice(),
            DatabaseKey::new().with_password("passphrase"),
        )
        .unwrap();
        let configuration = database
            .iter_all_entries()
            .find(|entry| entry.get(fields::TITLE) == Some("configuration"))
            .unwrap();
        assert_eq!(
            configuration.get(YAML_FIELD),
            Some("schema_version: 1.0.1\n")
        );
        assert!(
            configuration
                .fields
                .get(YAML_FIELD)
                .is_some_and(|item| !item.is_protected())
        );
        let token = database
            .iter_all_entries()
            .find(|entry| {
                entry.get(fields::TITLE) == Some("flex-token:550e8400-e29b-41d4-a716-446655440000")
            })
            .unwrap();
        assert_eq!(token.get(fields::PASSWORD), Some("secret-token"));
        assert!(
            token
                .fields
                .get(fields::PASSWORD)
                .is_some_and(|item| item.is_protected())
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn initializes_an_empty_encrypted_vault_once() {
        let file = path("initialize.toml");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        vault.initialize("long enough password").unwrap();
        assert!(vault.references("long enough password").unwrap().is_empty());
        assert_eq!(
            vault.initialize("long enough password").unwrap_err(),
            VaultError::AlreadyInitialized
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn encrypted_vault_detects_tampering() {
        let file = path("tampered.toml");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let reference = CredentialReference::parse("vault:ibkr-pea").unwrap();
        vault
            .put(&reference, SecretValue::new("secret"), "passphrase")
            .unwrap();
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&file, bytes).unwrap();
        assert_eq!(
            vault.get(&reference, "passphrase").unwrap_err(),
            VaultError::UnlockFailed
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn unlocked_vault_implements_the_generic_credential_store() {
        let file = path("credential-store.toml");
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        vault.initialize("passphrase").unwrap();
        let reference = CredentialReference::parse("vault:flex-token").unwrap();
        vault
            .put(&reference, SecretValue::new("token"), "passphrase")
            .unwrap();
        assert_eq!(
            CredentialStore::get(&vault.unlock("passphrase").unwrap(), &reference)
                .unwrap()
                .expose(),
            "token"
        );
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn in_memory_vault_allows_a_key_to_be_shared_by_two_portfolio_mappings() {
        let mut vault = InMemoryVault::default();
        let key = CredentialReference::parse("vault:ibkr-key-christophe").unwrap();
        let cto = CredentialReference::parse("vault:ibkr-portfolio-cto-christophe").unwrap();
        let pea = CredentialReference::parse("vault:ibkr-portfolio-pea-christophe").unwrap();
        vault.put(&key, SecretValue::new("token-value")).unwrap();
        vault.put(&cto, SecretValue::new(key.as_str())).unwrap();
        vault.put(&pea, SecretValue::new(key.as_str())).unwrap();
        for portfolio in [&cto, &pea] {
            let key_reference =
                CredentialReference::parse(vault.get(portfolio).unwrap().expose()).unwrap();
            assert_eq!(vault.get(&key_reference).unwrap().expose(), "token-value");
        }
    }

    #[test]
    fn encrypted_vault_removes_an_existing_reference() {
        let file = path("remove.toml");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let reference = CredentialReference::parse("vault:ibkr-key-demo").unwrap();
        vault
            .put(&reference, SecretValue::new("secret"), "passphrase")
            .unwrap();
        vault.remove(&reference, "passphrase").unwrap();
        assert_eq!(
            vault.get(&reference, "passphrase").unwrap_err(),
            VaultError::NotFound
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn encrypted_vault_replaces_a_prepared_snapshot_atomically() {
        let file = path("snapshot.toml");
        let _ = fs::remove_file(&file);
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let old = CredentialReference::parse("vault:old").unwrap();
        vault
            .put(&old, SecretValue::new("old-secret"), "passphrase")
            .unwrap();
        let mut snapshot = vault.snapshot("passphrase").unwrap();
        snapshot.remove("vault:old");
        snapshot.insert("vault:new".to_owned(), SecretValue::new("new-secret"));
        vault.replace_snapshot(snapshot, "passphrase").unwrap();
        assert_eq!(
            vault.get(&old, "passphrase").unwrap_err(),
            VaultError::NotFound
        );
        assert_eq!(
            vault
                .snapshot("passphrase")
                .unwrap()
                .remove("vault:new")
                .unwrap()
                .expose(),
            "new-secret"
        );
        let _ = fs::remove_file(file);
    }

    #[test]
    fn encrypted_vault_restores_the_previous_atomic_backup() {
        let file = path("restore-backup.kdbx");
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(backup_path(&file));
        let vault = EncryptedVault::with_kdf(
            &file,
            KdfParameters {
                memory_kib: 8,
                iterations: 1,
                parallelism: 1,
            },
        )
        .unwrap();
        let old = CredentialReference::parse("vault:old").unwrap();
        let new = CredentialReference::parse("vault:new").unwrap();
        vault
            .put(&old, SecretValue::new("old-secret"), "passphrase")
            .unwrap();
        vault
            .put(&new, SecretValue::new("new-secret"), "passphrase")
            .unwrap();
        assert!(vault.backup_path().exists());

        vault.restore_backup("passphrase").unwrap();

        assert_eq!(
            vault.get(&old, "passphrase").unwrap().expose(),
            "old-secret"
        );
        assert_eq!(
            vault.get(&new, "passphrase").unwrap_err(),
            VaultError::NotFound
        );
        let _ = fs::remove_file(file);
        let _ = fs::remove_file(vault.backup_path());
    }
}
