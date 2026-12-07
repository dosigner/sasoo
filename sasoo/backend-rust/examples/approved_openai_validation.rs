//! One explicitly approved OpenAI validation. Never prints credential values.
use sasoo_backend::{
    error::{Result, SasooError},
    storage::credentials::{
        CredentialManager, CredentialRepository, EncryptedSecretUpdate, OsKeyStore, SecretRecord,
    },
    types::{KeyEpoch, ProviderId},
};
use std::{collections::BTreeMap, sync::Arc};
struct ApprovedSource;
impl CredentialRepository for ApprovedSource {
    fn authorize_write(&self) -> Result<()> {
        Err(SasooError::Forbidden("Approved source is read-only".into()))
    }
    fn read(&self, provider: ProviderId) -> Result<SecretRecord> {
        if provider != ProviderId::OpenAi {
            return Err(SasooError::Forbidden("Only OpenAI was approved".into()));
        }
        let c = rusqlite::Connection::open_with_flags(
            "/Users/dongj/dev/논문_사수_개발중/sasoo/backend/library/sasoo.db",
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| {
            SasooError::CredentialUnavailable("Approved source cannot be opened".into())
        })?;
        use rusqlite::OptionalExtension;
        let stored = c
            .query_row(
                "SELECT value FROM settings WHERE key='openai_api_key'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| {
                SasooError::CredentialUnavailable("Approved setting cannot be read".into())
            })?;
        Ok(SecretRecord {
            epoch: KeyEpoch(0),
            stored,
        })
    }
    fn commit_batch(
        &self,
        _: Vec<EncryptedSecretUpdate>,
        _: BTreeMap<String, String>,
    ) -> Result<Vec<(ProviderId, KeyEpoch)>> {
        self.authorize_write()?;
        unreachable!()
    }
}
fn main() {
    let manager = CredentialManager::new(Arc::new(OsKeyStore), Arc::new(ApprovedSource), None);
    match manager.read_secret(ProviderId::OpenAi) {
        Ok(Some(_)) => println!("{{\"openai_credential\":\"readable\",\"provider_calls\":0}}"),
        Ok(None) => {
            println!("{{\"openai_credential\":\"missing\",\"provider_calls\":0}}");
            std::process::exit(2)
        }
        Err(_) => {
            println!("{{\"openai_credential\":\"unreadable\",\"provider_calls\":0}}");
            std::process::exit(3)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approved_source_cannot_write_or_read_another_provider() {
        assert!(ApprovedSource.authorize_write().is_err());
        assert!(ApprovedSource.read(ProviderId::Gemini).is_err());
    }
}
