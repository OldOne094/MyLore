//! Trash application service (MISSION-044).
//!
//! Soft-delete / restore orchestration over `media` and `trash` repositories.
//! Deleting writes a full JSON before-image of the aggregate to `trash` and
//! then removes the real row (cascades); restoring re-creates the aggregate
//! from that image; purging forgets it forever.

use std::collections::HashSet;

use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::AppError;
use crate::infrastructure::repositories::media;
use crate::infrastructure::repositories::node;
use crate::infrastructure::repositories::review;
use crate::infrastructure::repositories::tracking;
use crate::infrastructure::repositories::trash;

/// One collection membership saved with a deleted media.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CollectionMemberBackup {
    pub collection_id: String,
    pub added_at: String,
    pub position: i64,
}

/// Everything that hangs off a media row and would be lost to `ON DELETE
/// CASCADE`: the media itself plus its content tree, per-node progress, review,
/// tracking and collection memberships (code-review #1).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MediaTrashPayload {
    pub media: media::MediaRecord,
    #[serde(default)]
    pub nodes: Vec<node::NodeRecord>,
    #[serde(default)]
    pub progress: Vec<tracking::NodeProgress>,
    #[serde(default)]
    pub review: Option<review::ReviewRecord>,
    #[serde(default)]
    pub tracking: Option<tracking::TrackingRecord>,
    #[serde(default)]
    pub collections: Vec<CollectionMemberBackup>,
}

/// Trash rows written before code-review #1 were a bare `MediaRecord`; accept
/// both shapes so an existing trash entry still restores its media.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredMediaTrash {
    Full(Box<MediaTrashPayload>),
    Legacy(Box<media::MediaRecord>),
}

impl StoredMediaTrash {
    fn into_payload(self) -> MediaTrashPayload {
        match self {
            StoredMediaTrash::Full(payload) => *payload,
            StoredMediaTrash::Legacy(media) => MediaTrashPayload {
                media: *media,
                nodes: Vec::new(),
                progress: Vec::new(),
                review: None,
                tracking: None,
                collections: Vec::new(),
            },
        }
    }
}

/// Collection memberships of one media, with the fields needed to put them
/// back in the same order.
async fn collection_members_for(
    pool: &SqlitePool,
    media_id: &str,
) -> Result<Vec<CollectionMemberBackup>, AppError> {
    let rows = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT collection_id, added_at, position FROM collection_member
         WHERE media_id = ? ORDER BY collection_id",
    )
    .bind(media_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(collection_id, added_at, position)| CollectionMemberBackup {
                collection_id,
                added_at,
                position,
            },
        )
        .collect())
}

/// A trashed item as surfaced to the UI.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TrashItem {
    pub id: String,
    pub kind: String,
    /// Display title parsed from the before-image payload (media kind).
    pub title: String,
    pub deleted_at: String,
}

/// Trash use-cases.
pub struct TrashService {
    pool: SqlitePool,
}

impl TrashService {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Soft-delete a media: store its full aggregate before-image in trash, then
    /// cascade the row away. Both writes land in one transaction; resolves with
    /// the trash id (for undo).
    pub async fn delete_media(&self, id: &str) -> Result<String, AppError> {
        let record = media::get(&self.pool, id)
            .await?
            .ok_or_else(|| AppError::validation(format!("media not found: {id}")))?;

        let payload = MediaTrashPayload {
            media: record,
            nodes: node::list_by_media(&self.pool, id).await?,
            progress: tracking::progress_for_media(&self.pool, id).await?,
            review: review::get(&self.pool, id).await?,
            tracking: tracking::get_tracking(&self.pool, id).await?,
            collections: collection_members_for(&self.pool, id).await?,
        };
        let payload = serde_json::to_string(&payload)?;
        let trash_id = format!("t-{}", Uuid::new_v4());
        let deleted_at = Utc::now().to_rfc3339();

        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO trash (id, kind, payload, deleted_at, restored) \
             VALUES (?, 'media', ?, ?, 0)",
        )
        .bind(&trash_id)
        .bind(&payload)
        .bind(&deleted_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM media WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        Ok(trash_id)
    }

    /// List active trash entries (media + merge kinds) for the trash page.
    pub async fn list_trash(&self) -> Result<Vec<TrashItem>, AppError> {
        let rows = trash::list(&self.pool).await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let title = if row.kind == "media" {
                serde_json::from_str::<StoredMediaTrash>(&row.payload)
                    .map(|stored| stored.into_payload().media.title_main)
                    .unwrap_or_default()
            } else if row.kind == "merge" {
                serde_json::from_str::<crate::application::merge_service::MergeTrashPayload>(
                    &row.payload,
                )
                .map(|payload| payload.media.title_main)
                .unwrap_or_default()
            } else {
                String::new()
            };
            items.push(TrashItem {
                id: row.id,
                kind: row.kind,
                title,
                deleted_at: row.deleted_at,
            });
        }
        Ok(items)
    }

    /// Restore a soft-deleted aggregate from its trash before-image. For a
    /// plain `media` entry that re-creates the row; for a `merge` entry
    /// (MISSION-089) it reverses the whole merge — re-creates the duplicate,
    /// pulls its nodes back from the survivor, moves a borrowed review /
    /// tracking home and re-adds its collection memberships.
    pub async fn restore_media(&self, id: &str) -> Result<(), AppError> {
        let row = trash::get(&self.pool, id)
            .await?
            .ok_or_else(|| AppError::validation(format!("trash item not found: {id}")))?;
        if row.restored {
            return Err(AppError::validation("this item was already restored"));
        }

        match row.kind.as_str() {
            "media" => self.restore_plain(&row).await?,
            "merge" => self.restore_merge(&row).await?,
            other => {
                return Err(AppError::validation(format!(
                    "cannot restore kind `{other}`"
                )))
            }
        }
        trash::mark_restored(&self.pool, id).await?;
        Ok(())
    }

    async fn restore_plain(
        &self,
        row: &crate::infrastructure::repositories::trash::TrashRow,
    ) -> Result<(), AppError> {
        let stored: StoredMediaTrash = serde_json::from_str(&row.payload)?;
        let payload = stored.into_payload();
        let media_id = payload.media.id.clone();

        if let Err(error) = self.restore_plain_rows(&payload).await {
            // One delete undoes every restored child: each hangs off the media
            // row by FK cascade (code-review #1).
            let _ = media::delete(&self.pool, &media_id).await;
            return Err(error);
        }
        Ok(())
    }

    async fn restore_plain_rows(&self, payload: &MediaTrashPayload) -> Result<(), AppError> {
        media::create(&self.pool, &payload.media).await?;

        // Parents before children: content_node.parent_id is a live FK.
        let mut pending = payload.nodes.clone();
        let mut inserted: HashSet<String> = HashSet::new();
        while !pending.is_empty() {
            let before = pending.len();
            let mut next = Vec::new();
            for node in pending {
                let parent_ready = node
                    .parent_id
                    .as_ref()
                    .is_none_or(|parent| inserted.contains(parent));
                if parent_ready {
                    node::create(&self.pool, &node).await?;
                    inserted.insert(node.id.clone());
                } else {
                    next.push(node);
                }
            }
            if next.len() == before {
                return Err(AppError::internal(
                    "trash item has an unresolvable node hierarchy",
                ));
            }
            pending = next;
        }

        for progress in &payload.progress {
            tracking::set_progress(&self.pool, progress).await?;
        }
        if let Some(review) = &payload.review {
            review::upsert(&self.pool, review).await?;
        }
        if let Some(tracking) = &payload.tracking {
            tracking::upsert_tracking(&self.pool, tracking).await?;
        }
        for member in &payload.collections {
            sqlx::query(
                "INSERT OR IGNORE INTO collection_member (collection_id, media_id, position, added_at) \
                 VALUES (?, ?, ?, ?)",
            )
            .bind(&member.collection_id)
            .bind(&payload.media.id)
            .bind(member.position)
            .bind(&member.added_at)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    async fn restore_merge(
        &self,
        row: &crate::infrastructure::repositories::trash::TrashRow,
    ) -> Result<(), AppError> {
        let payload: crate::application::merge_service::MergeTrashPayload =
            serde_json::from_str(&row.payload)?;
        let duplicate_id = payload.media.id.clone();

        // Undo the survivor's fold first: it releases the duplicate's provider
        // ids so re-creating the duplicate cannot collide on (provider, ext_id)
        // (code-review #9). Legacy rows without a snapshot keep the old path.
        if let Some(before) = &payload.survivor_before {
            media::update(&self.pool, before).await?;
        }

        // Re-create the duplicate exactly as it was before the merge.
        media::create(&self.pool, &payload.media).await?;

        // Pull the merged nodes back — only those still sitting on the
        // survivor (a node deleted since cannot come back).
        for node_id in &payload.node_ids {
            sqlx::query("UPDATE content_node SET media_id = ? WHERE id = ? AND media_id = ?")
                .bind(&duplicate_id)
                .bind(node_id)
                .bind(&payload.survivor_id)
                .execute(&self.pool)
                .await?;
        }

        // A review/tracking that was *moved* (not copied) goes home; the
        // duplicate was just re-created without one, so the move is exact.
        if payload.moved_review {
            sqlx::query("UPDATE review SET media_id = ? WHERE media_id = ?")
                .bind(&duplicate_id)
                .bind(&payload.survivor_id)
                .execute(&self.pool)
                .await?;
        } else if let Some(review) = &payload.duplicate_review {
            // Both sides had one: the duplicate's own is recreated from the
            // undo image (it is not on the survivor to move back).
            review::upsert(&self.pool, review).await?;
        }
        if payload.moved_tracking {
            sqlx::query("UPDATE tracking SET media_id = ? WHERE media_id = ?")
                .bind(&duplicate_id)
                .bind(&payload.survivor_id)
                .execute(&self.pool)
                .await?;
        } else if let Some(tracking) = &payload.duplicate_tracking {
            tracking::upsert_tracking(&self.pool, tracking).await?;
        }

        // Collection memberships are re-added additively: memberships the
        // survivor already had stay untouched.
        for collection_id in &payload.collection_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO collection_member (collection_id, media_id, added_at) \
                 VALUES (?, ?, ?)",
            )
            .bind(collection_id)
            .bind(&duplicate_id)
            .bind(Utc::now().to_rfc3339())
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Permanently forget a trash entry (the aggregate row is already gone).
    pub async fn purge(&self, id: &str) -> Result<(), AppError> {
        trash::purge(&self.pool, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::media_service::{AddMediaInput, MediaListInput, MediaService};
    use crate::infrastructure::test_support::migrated_pool;

    fn input(title: &str) -> AddMediaInput {
        AddMediaInput {
            title: title.into(),
            content_type: "novel".into(),
            format: Some("light_novel".into()),
            pub_status: Some("ongoing".into()),
            synopsis: Some("A test synopsis.".into()),
            release_year: Some(2026),
            language: Some("ja".into()),
            country: Some("JP".into()),
            pages: Some(320),
            duration_min: None,
            ep_count: None,
            ch_count: None,
            genres: vec!["fantasy".into()],
        }
    }

    #[tokio::test]
    async fn delete_media_moves_to_trash_and_removes() {
        let (pool, _path) = migrated_pool("trash_service_delete.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());

        let id = media_service
            .add_media(input("Sword of the Dawn"))
            .await
            .expect("add");
        assert!(media_service
            .get_media(id.as_str())
            .await
            .expect("get")
            .is_some());

        let trash_id = trash_service
            .delete_media(id.as_str())
            .await
            .expect("delete");
        assert!(trash_id.starts_with("t-"));

        assert!(media_service
            .get_media(id.as_str())
            .await
            .expect("get")
            .is_none());
        let items = trash_service.list_trash().await.expect("list");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, trash_id);
        assert_eq!(items[0].title, "Sword of the Dawn");
    }

    #[tokio::test]
    async fn delete_media_rejects_unknown_id() {
        let (pool, _path) = migrated_pool("trash_service_delete_missing.db").await;
        let service = TrashService::new(pool.clone());
        let err = service
            .delete_media("m-nope")
            .await
            .expect_err("unknown media rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn restore_brings_the_aggregate_back_and_flag_is_set() {
        let (pool, _path) = migrated_pool("trash_service_restore.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());

        let id = media_service
            .add_media(input("Red Strings"))
            .await
            .expect("add");
        let trash_id = trash_service
            .delete_media(id.as_str())
            .await
            .expect("delete");

        trash_service
            .restore_media(&trash_id)
            .await
            .expect("restore");

        let restored = media_service.get_media(id.as_str()).await.expect("get");
        let restored = restored.expect("media back");
        assert_eq!(restored.title_main, "Red Strings");
        assert_eq!(restored.genres, vec!["fantasy".to_string()]);
        assert_eq!(restored.release_year, Some(2026));

        let items = trash_service.list_trash().await.expect("list");
        assert!(items.is_empty(), "restored item leaves the active list");

        let err = trash_service
            .restore_media(&trash_id)
            .await
            .expect_err("double restore rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn restore_rejects_unknown_or_non_media() {
        let (pool, _path) = migrated_pool("trash_service_restore_bad.db").await;
        let service = TrashService::new(pool.clone());

        let err = service.restore_media("t-nope").await.expect_err("missing");
        assert!(matches!(err, AppError::Validation(_)));

        // `bulk` is a valid storage kind but has no restore path.
        trash::insert(&pool, "t-x", "bulk", "{}", "2026-01-01T00:00:00Z")
            .await
            .expect("insert");
        let err = service
            .restore_media("t-x")
            .await
            .expect_err("non-media kind");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn purge_forgets_the_entry() {
        let (pool, _path) = migrated_pool("trash_service_purge.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());

        let id = media_service
            .add_media(input("Gone Tomorrow"))
            .await
            .expect("add");
        let trash_id = trash_service
            .delete_media(id.as_str())
            .await
            .expect("delete");

        trash_service.purge(&trash_id).await.expect("purge");
        assert!(trash_service.list_trash().await.expect("list").is_empty());
        assert!(media_service
            .get_media(id.as_str())
            .await
            .expect("get")
            .is_none());
    }

    /// code-review #1: delete cascades every dependent row (nodes, progress,
    /// review, tracking, collection membership). Restore must bring all of them
    /// back, not just the media row.
    #[tokio::test]
    async fn restore_brings_back_the_whole_aggregate() {
        use crate::infrastructure::repositories::node::NodeRecord;
        use crate::infrastructure::repositories::review::ReviewRecord;
        use crate::infrastructure::repositories::tracking::{NodeProgress, TrackingRecord};

        let (pool, _path) = migrated_pool("trash_service_full_restore.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());
        let id = media_service
            .add_media(input("Sword of the Dawn"))
            .await
            .expect("add");

        node::create(
            &pool,
            &NodeRecord {
                id: "n-1".into(),
                media_id: id.as_str().into(),
                parent_id: None,
                kind: "chapter".into(),
                position: 1,
                number: Some("1".into()),
                title: Some("Chapter 1".into()),
                release_date: None,
                duration_min: None,
                page_count: Some(20),
                synopsis: None,
                external_id: None,
                is_special: false,
                created_at: "2026-01-01".into(),
            },
        )
        .await
        .expect("node");
        tracking::set_progress(
            &pool,
            &NodeProgress {
                node_id: "n-1".into(),
                state: "read".into(),
                read_at: Some("2026-01-02".into()),
                note: None,
                rating: Some(8),
                updated_at: "2026-01-02".into(),
            },
        )
        .await
        .expect("progress");
        review::upsert(
            &pool,
            &ReviewRecord {
                media_id: id.as_str().into(),
                rating: Some(9),
                review: Some("Loved it".into()),
                short_review: None,
                notes: None,
                favorite: true,
                is_spoiler: false,
                moods: vec!["hopeful".into()],
                pace: Some("medium".into()),
                content_warnings: Vec::new(),
                warnings_acknowledged_at: None,
                created_at: "2026-01-03".into(),
                updated_at: "2026-01-03".into(),
            },
        )
        .await
        .expect("review");
        tracking::upsert_tracking(
            &pool,
            &TrackingRecord {
                media_id: id.as_str().into(),
                core_status: "completed".into(),
                custom_status_id: None,
                started_at: Some("2026-01-01".into()),
                finished_at: Some("2026-01-02".into()),
                repeat_count: 0,
                current_node_id: Some("n-1".into()),
                current_position: Some(1),
                auto_track: 1,
                updated_at: "2026-01-02".into(),
            },
        )
        .await
        .expect("tracking");
        sqlx::query(
            "INSERT INTO collection (id, name, created_at) VALUES ('c-1', 'Reading', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO collection_member (collection_id, media_id, position, added_at) VALUES ('c-1', ?, 0, '2026-01-01')")
            .bind(id.as_str())
            .execute(&pool)
            .await
            .unwrap();

        let trash_id = trash_service
            .delete_media(id.as_str())
            .await
            .expect("delete");
        for (sql, what) in [
            ("SELECT COUNT(*) FROM content_node", "nodes"),
            ("SELECT COUNT(*) FROM node_progress", "progress"),
            ("SELECT COUNT(*) FROM review", "review"),
            ("SELECT COUNT(*) FROM tracking", "tracking"),
            ("SELECT COUNT(*) FROM collection_member", "membership"),
        ] {
            let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
            assert_eq!(n, 0, "{what} cascade-deleted with the media");
        }

        trash_service
            .restore_media(&trash_id)
            .await
            .expect("restore");

        let (nodes,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM content_node WHERE media_id = ?")
                .bind(id.as_str())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(nodes, 1, "the content tree comes back");
        let (progress,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM node_progress WHERE node_id = 'n-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(progress, 1, "per-node progress comes back");
        let restored_review = review::get(&pool, id.as_str())
            .await
            .unwrap()
            .expect("review restored");
        assert_eq!(restored_review.rating, Some(9));
        assert!(restored_review.favorite);
        let restored_tracking = tracking::get_tracking(&pool, id.as_str())
            .await
            .unwrap()
            .expect("tracking restored");
        assert_eq!(restored_tracking.core_status, "completed");
        let (members,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM collection_member WHERE media_id = ?")
                .bind(id.as_str())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(members, 1, "collection membership comes back");
    }

    #[tokio::test]
    async fn delete_invalidates_library_listing() {
        let (pool, _path) = migrated_pool("trash_service_list_invalidate.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());

        media_service
            .add_media(input("One"))
            .await
            .expect("add one");
        let two = media_service
            .add_media(input("Two"))
            .await
            .expect("add two");

        trash_service
            .delete_media(two.as_str())
            .await
            .expect("delete two");

        let items = media_service
            .list_media(MediaListInput::default())
            .await
            .expect("list");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "One");
    }
}
