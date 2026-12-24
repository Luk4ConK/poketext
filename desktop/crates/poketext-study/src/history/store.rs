//! The [`HandStore`] behind the study simulator: writes straight to the database, except while the
//! importer collects a chunk of hands to store them in a single transaction.

use std::sync::Arc;
use std::thread::{self, ThreadId};

use parking_lot::Mutex;
use poketext_core::{HandRecord, HandStore, OpponentModel, Result, TableRecord};
use poketext_storage::db::PoketextDb;
use serde_json::Value;

struct Pending {
    /// Only records written by the importing thread are held back.
    owner: ThreadId,
    tables: Vec<TableRecord>,
    hands: Vec<HandRecord>,
}

pub(crate) struct ImportStore {
    db: Arc<PoketextDb>,
    pending: Mutex<Option<Pending>>,
}

impl ImportStore {
    pub(crate) fn new(db: Arc<PoketextDb>) -> Self {
        Self { db, pending: Mutex::new(None) }
    }

    /// Hold back what this thread records until [`ImportBatch::commit`]. If another thread is
    /// already collecting a batch, this one simply keeps writing hand by hand.
    pub(crate) fn begin_batch(&self) -> ImportBatch<'_> {
        let mut pending = self.pending.lock();
        let owned = pending.is_none();
        if owned {
            *pending = Some(Pending { owner: thread::current().id(), tables: Vec::new(), hands: Vec::new() });
        }
        ImportBatch { store: self, owned }
    }

    /// Store the pending batch. If the transaction fails, fall back to one write per record so
    /// that only the records from the failing one onwards are missing, as without batching.
    fn flush(&self) -> Result<()> {
        let Some(p) = self.pending.lock().take() else { return Ok(()) };
        if self.db.record_tables_and_hands(&p.tables, &p.hands).is_ok() {
            return Ok(());
        }
        p.tables.iter().try_for_each(|t| self.db.upsert_table(t))?;
        p.hands.iter().try_for_each(|h| self.db.record_hand(h))
    }

    /// Run `f` on the pending batch if it belongs to the current thread.
    fn with_own_batch<T>(&self, f: impl FnOnce(&mut Pending) -> T) -> Option<T> {
        let me = thread::current().id();
        self.pending.lock().as_mut().filter(|p| p.owner == me).map(f)
    }
}

impl HandStore for ImportStore {
    fn upsert_table(&self, rec: &TableRecord) -> Result<()> {
        match self.with_own_batch(|p| p.tables.push(rec.clone())) {
            Some(()) => Ok(()),
            None => self.db.upsert_table(rec),
        }
    }

    fn record_hand(&self, rec: &HandRecord) -> Result<()> {
        match self.with_own_batch(|p| p.hands.push(rec.clone())) {
            Some(()) => Ok(()),
            None => self.db.record_hand(rec),
        }
    }
}

/// The opponent model behind the study simulator. The simulator attaches every seat's profile to
/// every state it returns; a batched import discards them, so they are not computed there.
pub(crate) struct ImportModel {
    pub(crate) model: Arc<dyn OpponentModel>,
    pub(crate) store: Arc<ImportStore>,
}

impl OpponentModel for ImportModel {
    fn get_rnr_guidance(&self, player_id: &str, node_key: &str) -> Value {
        self.model.get_rnr_guidance(player_id, node_key)
    }

    fn get_profile(&self, player_id: &str) -> Value {
        match self.store.with_own_batch(|_| ()) {
            Some(()) => Value::Null,
            None => self.model.get_profile(player_id),
        }
    }
}

/// Guard of a batch. Dropping it without `commit` (an aborted import) still stores the hands
/// collected so far, as if they had been written one by one.
pub(crate) struct ImportBatch<'a> {
    store: &'a ImportStore,
    owned: bool,
}

impl ImportBatch<'_> {
    pub(crate) fn contains_hand(&self, hand_id: &str) -> bool {
        self.owned
            && self.store.with_own_batch(|p| p.hands.iter().any(|h| h.hand_id == hand_id)).unwrap_or(false)
    }

    pub(crate) fn commit(mut self) -> Result<()> {
        if !std::mem::take(&mut self.owned) {
            return Ok(());
        }
        self.store.flush()
    }
}

impl Drop for ImportBatch<'_> {
    fn drop(&mut self) {
        if self.owned {
            let _ = self.store.flush();
        }
    }
}
