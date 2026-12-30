//! Unit 6's default store and snapshots: copies.py's copier (every transcribed recording, with its
//! transcripts, copied to the default store) and offsite.py (the catalogue and its indexes kept
//! there as snapshots another machine starts from), and backup.py (encrypted backups, and putting them
//! back). `fusion_reads::copies::where_` (a copy to play
//! from) and the storage routes that need no copier stay in fusion-reads.

#![forbid(unsafe_code)]

pub mod archive;
pub mod backup;
pub mod backup_api;
pub mod before_update;
pub mod copies;
pub mod gpg;
pub mod home_move;
pub mod locked;
pub mod locked_store;
pub mod mail_archive;
pub mod multipart;
pub mod offsite;
pub mod places;
pub mod repository;
pub mod storage_api;
pub mod vault;
pub mod vault_lock;
pub mod vault_words;
