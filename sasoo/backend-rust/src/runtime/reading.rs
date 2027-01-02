//! Reader-stage model calls. They go through the interactive ledger path like chat does,
//! so budget, permits and cost are recorded the same way.
use super::interactive::{self, InteractiveRequest};
use crate::{error::Result, providers::transport::BoxFuture, storage::db::Db, types::Json};
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

/// Injected as a request extension by tests; production uses `ledger`.
#[derive(Clone)]
pub struct ReadingModel(
    pub Arc<dyn Fn(InteractiveRequest) -> BoxFuture<'static, Result<Json>> + Send + Sync>,
);

impl ReadingModel {
    pub fn ledger(db: Db, root: PathBuf, production: bool) -> Self {
        Self(Arc::new(move |request| {
            let (db, root) = (db.clone(), root.clone());
            Box::pin(async move {
                interactive::call_for(
                    &db,
                    &root,
                    production,
                    request,
                    CancellationToken::new(),
                    None,
                )
                .await
            })
        }))
    }
}
