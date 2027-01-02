use super::db::{Db, db_sql_error};
use crate::error::Result;
use std::collections::BTreeMap;

pub fn read_settings(db: &Db) -> Result<BTreeMap<String, String>> {
    db.blocking_call(|conn| {
        let mut query = conn
            .prepare("SELECT key,value FROM settings ORDER BY key")
            .map_err(db_sql_error)?;
        let rows = query
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(db_sql_error)?;
        rows.collect::<rusqlite::Result<BTreeMap<_, _>>>()
            .map_err(db_sql_error)
    })
}

pub fn apply_settings(db: &Db, updates: &BTreeMap<String, String>) -> Result<()> {
    let updates = updates.clone();
    db.blocking_call(move |conn|{
  let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(db_sql_error)?;
  let mut changed=0;
  for (key,value) in updates {changed+=tx.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=CURRENT_TIMESTAMP WHERE settings.value IS NOT excluded.value",(key,value)).map_err(db_sql_error)?;}
  if changed>0 {
   let runtime_exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='runtime_server_state')",[],|r|r.get(0)).map_err(db_sql_error)?;
   if runtime_exists {tx.execute("UPDATE runtime_server_state SET settings_revision=settings_revision+1 WHERE singleton=1",[]).map_err(db_sql_error)?;}
  }
  tx.commit().map_err(db_sql_error)
 })
}

#[cfg(feature = "pdf-xberg-native")]
pub(crate) mod development {
    use super::*;
    use crate::{
        error::SasooError,
        storage::credentials::{
            CredentialRepository, DbCredentialRepository, EncryptedSecretUpdate, SecretRecord,
        },
        types::{KeyEpoch, ProviderId},
    };

    // Settings, masks and write preconditions must refer to the same SQLite snapshot.
    pub(crate) struct Snapshot {
        repository: DbCredentialRepository,
        pub rows: BTreeMap<String, String>,
        pub revision: i64,
        pub epochs: [(ProviderId, KeyEpoch); 3],
    }

    impl Snapshot {
        pub fn load(db: &Db) -> Result<Self> {
            let owner = db.owner_id()?.to_owned();
            let (rows,revision,epochs)=db.blocking_call(move|conn|{
                let tx=conn.transaction().map_err(db_sql_error)?;
                let (revision,openai,gemini,anthropic,authorized):(i64,i64,i64,i64,bool)=tx.query_row(
                    "SELECT settings_revision,
                     COALESCE((SELECT epoch FROM runtime_credential_epochs WHERE provider='openai'),0),
                     COALESCE((SELECT epoch FROM runtime_credential_epochs WHERE provider='gemini'),0),
                     COALESCE((SELECT epoch FROM runtime_credential_epochs WHERE provider='anthropic'),0),
                     owner_id=?1 AND quiescing=0
                     FROM runtime_server_state WHERE singleton=1",[owner],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).map_err(db_sql_error)?;
                if !authorized {return Err(SasooError::Conflict("Server ownership changed or shutdown has begun.".into()));}
                let rows=tx.prepare("SELECT key,value FROM settings WHERE value IS NOT NULL").map_err(db_sql_error)?
                    .query_map([],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).map_err(db_sql_error)?
                    .collect::<rusqlite::Result<BTreeMap<_,_>>>().map_err(db_sql_error)?;
                tx.commit().map_err(db_sql_error)?;
                Ok((rows,revision,[(ProviderId::OpenAi,KeyEpoch(openai)),(ProviderId::Gemini,KeyEpoch(gemini)),(ProviderId::Anthropic,KeyEpoch(anthropic))]))
            })?;
            Ok(Self {
                repository: DbCredentialRepository { db: db.clone() },
                rows,
                revision,
                epochs,
            })
        }
    }

    impl CredentialRepository for Snapshot {
        fn authorize_write(&self) -> Result<()> {
            self.repository.authorize_write()
        }
        fn read(&self, provider: ProviderId) -> Result<SecretRecord> {
            let (key, epoch) = match provider {
                ProviderId::OpenAi => ("openai_api_key", self.epochs[0].1),
                ProviderId::Gemini => ("gemini_api_key", self.epochs[1].1),
                ProviderId::Anthropic => ("anthropic_api_key", self.epochs[2].1),
            };
            // A replay placeholder is not a credential and must never open the OS key store.
            let stored = self
                .rows
                .get(key)
                .filter(|value| value.as_str() != "enc:v1:synthetic")
                .cloned();
            Ok(SecretRecord { stored, epoch })
        }
        fn commit_batch(
            &self,
            secrets: Vec<EncryptedSecretUpdate>,
            settings: BTreeMap<String, String>,
        ) -> Result<Vec<(ProviderId, KeyEpoch)>> {
            self.repository
                .commit_checked(secrets, settings, Some(self.revision))
        }
    }
}
