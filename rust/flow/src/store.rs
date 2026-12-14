//! What the engine needs from the catalogue, as traits P4 implements over fusion-resources: where
//! outputs and the memo are written ([`OutputStore`]), and which resources a run takes in, page by page
//! behind a cursor ([`Resources`]).

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::memo::MemoKey;
use crate::predicate::{Predicate, ResourceView};
use crate::step::{RunId, StepOutputs, Values};

/// One item's result for the catalogue.
#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub resource: i64,
    pub run: RunId,
    pub item: i64,
    pub node: String,
    pub step: String,
    pub version: u32,
    pub shard: String,
    /// The memo key the outputs are kept under (None: not memoized).
    pub memo: Option<MemoKey>,
    pub what: Committed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Committed {
    /// The step ran. Write its outputs (derivatives with their files moved out of `work_dir`, facts,
    /// texts, child resources, made things), then the memo row, in one transaction. `inputs` are the
    /// input digests (the memo row's `inputs`); `parts` are the shards' memo keys when this is a sharded
    /// node's merged values (a hit on it later stands for theirs).
    Ran {
        inputs: Value,
        outputs: Box<StepOutputs>,
        work_dir: PathBuf,
        parts: Vec<MemoKey>,
    },
    /// A memo hit: the outputs kept under `memo`, maybe another copy's, hold for this resource too
    /// (derivative rows are cloned onto it; files are shared).
    Cached,
}

/// A commit the catalogue already took for an item: its row in the catalogue's commit ledger (ADR-035), written in
/// the same transaction as the outputs. The engine asks for these at start for items it left running, so an item whose
/// outputs landed just before the app stopped is marked done with them, not run (and written) again.
#[derive(Clone, Debug, PartialEq)]
pub struct Landed {
    pub run: RunId,
    pub item: i64,
    /// What the item put out, when the step ran (None for a memo hit: the engine looks it up again, which costs
    /// nothing and writes nothing twice).
    pub values: Option<Values>,
    pub memo: Option<MemoKey>,
    /// The child resources the commit catalogued (they enter the run).
    pub children: Vec<i64>,
}

/// Where outputs and the memo live: the catalogue (P4: fusion-resources' `commit_outputs` on the
/// engine's own writer connection).
pub trait OutputStore: Send + Sync + 'static {
    /// The values kept under `key`: a memo hit.
    fn lookup(&self, key: &MemoKey) -> Result<Option<Values>, String>;

    /// Writes the batch, each commit in order, in one transaction (the engine batches at 50 commits or
    /// 200 ms). Returns, per commit, the ids of the child resources it catalogued (they enter the same
    /// run). An error leaves nothing written; the engine tries the batch again.
    ///
    /// Exactly once: a commit for a run and item the store already took (the engine stopped between the store's
    /// transaction and its own) writes nothing again and returns the children it catalogued the first time.
    fn commit(&self, batch: &[Commit]) -> Result<Vec<Vec<i64>>, String>;

    /// The commits of these items (run, item) the store already took, in any order; items it has none for are left
    /// out. The default keeps no ledger: those items run again.
    fn landed(&self, items: &[(RunId, i64)]) -> Result<Vec<Landed>, String> {
        let _ = items;
        Ok(Vec::new())
    }
}

/// The resources a manual run is over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Scope {
    /// These, in this order (paged by the engine itself).
    Ids {
        ids: Vec<i64>,
    },
    Collection {
        id: i64,
    },
    /// Everything the flow takes.
    All,
    /// What a search finds.
    Search {
        q: String,
    },
    /// No resource (ADR-113): one item for [`NO_RESOURCE`], whose view is [`ResourceView::none`]. What the run has to
    /// work on comes in its input ([`crate::RunOptions::input`]): a trigger's message, a hook's payload. What its
    /// steps find become resources of their own (no parent); what they say of the resource itself is not kept.
    None,
}

/// The resource a [`Scope::None`] run's item is for: no catalogue row has this id.
pub const NO_RESOURCE: i64 = 0;

/// Where a run's resources come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "feed", rename_all = "snake_case")]
pub enum Feed {
    Scope {
        scope: Scope,
    },
    /// New resources (`resources.id` past the cursor).
    ResourceAdded,
    /// New recordings (`media.id` past the cursor), as their resources (`for_media` makes the link).
    MediaAdded,
    /// Recordings transcribed (`results.updated` past the cursor, `kind = 'ok'`), as their resources.
    MediaTranscribed,
}

/// A page of a feed: resource ids in order, the cursor after the last, and whether the feed has ended
/// (a scope's last page; live feeds never end).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub ids: Vec<i64>,
    pub cursor: Option<Value>,
    pub done: bool,
}

/// The catalogue's resources, for the engine (P4: over `resources_all`, `media`, `results`).
pub trait Resources: Send + Sync + 'static {
    /// Views of these resources; ids no longer there are left out.
    fn views(&self, ids: &[i64]) -> Result<Vec<ResourceView>, String>;

    /// The next page of `feed` after `cursor` (None: from its start), at most `limit` ids. `takes` is
    /// the flow's predicate, a hint: a page may leave out what it can tell doesn't match, never what
    /// does. A `Scope::Ids` feed never comes here.
    fn page(
        &self,
        feed: &Feed,
        takes: &Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> Result<Page, String>;

    /// The cursor at the end of a live feed now: a new live run starts there and sees what comes after.
    fn head(&self, feed: &Feed) -> Result<Option<Value>, String>;
}

/// The catalogue's resources with [`NO_RESOURCE`] seen as [`ResourceView::none`] (the runner wraps its own in it), so a
/// [`Scope::None`] run's item routes and runs like any other.
pub(crate) struct WithNone(pub Arc<dyn Resources>);

impl Resources for WithNone {
    fn views(&self, ids: &[i64]) -> Result<Vec<ResourceView>, String> {
        if !ids.contains(&NO_RESOURCE) {
            return self.0.views(ids);
        }
        let rest: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| *id != NO_RESOURCE)
            .collect();
        let mut out = if rest.is_empty() {
            Vec::new()
        } else {
            self.0.views(&rest)?
        };
        out.push(ResourceView::none());
        Ok(out)
    }

    fn page(
        &self,
        feed: &Feed,
        takes: &Predicate,
        cursor: Option<&Value>,
        limit: usize,
    ) -> Result<Page, String> {
        match feed {
            Feed::Scope { scope: Scope::None } => Ok(Page {
                ids: match cursor {
                    None => vec![NO_RESOURCE],
                    Some(_) => Vec::new(),
                },
                cursor: Some(Value::Bool(true)),
                done: true,
            }),
            _ => self.0.page(feed, takes, cursor, limit),
        }
    }

    fn head(&self, feed: &Feed) -> Result<Option<Value>, String> {
        self.0.head(feed)
    }
}
