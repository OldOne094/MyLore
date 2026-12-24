//! Trash application service (MISSION-044).
//!
//! Soft-delete / restore orchestration over `media` and `trash` repositories.
//! Deleting writes a full JSON before-image of the aggregate to `trash` and
//! then removes the real row (cascades); restoring re-creates the aggregate
//! from that image; purging forgets it forever.

use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::AppError;
use crate::infrastructure::repositories::activity;
use crate::infrastructure::repositories::media;
use crate::infrastructure::repositories::node;
use crate::infrastructure::repositories::reading_log;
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
    #[serde(default)]
    pub side: SideRows,
}

/// Rows that point at a media but are not part of its own aggregate. They
/// cascade away with it too, so the undo image must carry them.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct SideRows {
    /// Other titles' relations to this one: (from_id, relation).
    pub incoming_relations: Vec<(String, String)>,
    pub activity: Vec<activity::ActivityRecord>,
    /// Fields the user pinned by hand: (field, updated_at).
    pub overrides: Vec<(String, String)>,
    pub sessions: Vec<reading_log::SessionRecord>,
    pub log: Option<reading_log::LogState>,
}

impl SideRows {
    pub(crate) async fn load(pool: &SqlitePool, media_id: &str) -> Result<Self, AppError> {
        let incoming_relations = sqlx::query_as(
            "SELECT from_id, relation FROM media_relation WHERE to_id = ? ORDER BY from_id",
        )
        .bind(media_id)
        .fetch_all(pool)
        .await?;
        let overrides = sqlx::query_as(
            "SELECT field, updated_at FROM media_field_override WHERE media_id = ? ORDER BY field",
        )
        .bind(media_id)
        .fetch_all(pool)
        .await?;
        Ok(Self {
            incoming_relations,
            activity: activity::list_for_media(pool, media_id, u32::MAX).await?,
            overrides,
            sessions: reading_log::sessions(pool, Some(media_id)).await?,
            log: reading_log::state(pool, media_id).await?,
        })
    }

    async fn insert(&self, tx: &mut Tx<'_>, media_id: &str) -> Result<(), AppError> {
        for (from_id, relation) in &self.incoming_relations {
            sqlx::query(
                "INSERT INTO media_relation (from_id, to_id, relation) \
                 SELECT id, ?, ? FROM media WHERE id = ? ON CONFLICT DO NOTHING",
            )
            .bind(media_id)
            .bind(relation)
            .bind(from_id)
            .execute(&mut **tx)
            .await?;
        }
        for (field, updated_at) in &self.overrides {
            sqlx::query(
                "INSERT INTO media_field_override (media_id, field, updated_at) \
                 VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
            )
            .bind(media_id)
            .bind(field)
            .bind(updated_at)
            .execute(&mut **tx)
            .await?;
        }
        for entry in &self.activity {
            activity::log_in_tx(tx, entry).await?;
        }
        reading_log::add_sessions(tx, media_id, &self.sessions).await?;
        if let Some(log) = &self.log {
            reading_log::set_state(tx, media_id, log).await?;
        }
        Ok(())
    }
}

type Tx<'e> = sqlx::Transaction<'e, sqlx::Sqlite>;

/// Forget links to rows that were deleted for good while the title sat in the
/// trash; they would otherwise make the restore fail for ever.
async fn drop_dead_links(tx: &mut Tx<'_>, media: &mut media::MediaRecord) -> Result<(), AppError> {
    drop_dead_relations(tx, media).await?;
    for asset in [&mut media.cover_asset_id, &mut media.banner_asset_id] {
        if let Some(id) = asset {
            if !exists(tx, "asset", id).await? {
                *asset = None;
            }
        }
    }
    let mut external_ids = Vec::new();
    for ext in media.external_ids.drain(..) {
        // Imported again since: the live title keeps the id.
        let (taken,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM media_external_id WHERE provider = ? AND ext_id = ?)",
        )
        .bind(&ext.provider)
        .bind(&ext.ext_id)
        .fetch_one(&mut **tx)
        .await?;
        if !taken {
            external_ids.push(ext);
        }
    }
    media.external_ids = external_ids;
    Ok(())
}

async fn drop_dead_relations(
    tx: &mut Tx<'_>,
    media: &mut media::MediaRecord,
) -> Result<(), AppError> {
    let mut relations = Vec::new();
    for relation in media.relations.drain(..) {
        if exists(tx, "media", &relation.to_id).await? {
            relations.push(relation);
        }
    }
    media.relations = relations;
    Ok(())
}

async fn exists(tx: &mut Tx<'_>, table: &str, id: &str) -> Result<bool, AppError> {
    // Table names are literals at the call sites, never input.
    let (found,): (bool,) = sqlx::query_as(&format!(
        "SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?)"
    ))
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(found)
}

/// Put a media back into a collection, unless that collection is gone.
async fn insert_member(
    tx: &mut Tx<'_>,
    media_id: &str,
    member: &CollectionMemberBackup,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO collection_member (collection_id, media_id, position, added_at) \
         SELECT id, ?, ?, ? FROM collection WHERE id = ? ON CONFLICT DO NOTHING",
    )
    .bind(media_id)
    .bind(member.position)
    .bind(&member.added_at)
    .bind(&member.collection_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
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
                side: SideRows::default(),
            },
        }
    }
}

/// Collection memberships of one media, with the fields needed to put them
/// back in the same order.
pub(crate) async fn collection_members_for(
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
            side: SideRows::load(&self.pool, id).await?,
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

        // Everything or nothing, the restored flag included: a half-restored
        // title, or a second restore over the first, must not be possible.
        let mut tx = self.pool.begin().await?;
        sqlx::query("PRAGMA defer_foreign_keys = ON")
            .execute(&mut *tx)
            .await?;
        match row.kind.as_str() {
            "media" => restore_plain(&mut tx, &row).await?,
            "merge" => restore_merge(&mut tx, &row).await?,
            other => {
                return Err(AppError::validation(format!(
                    "cannot restore kind `{other}`"
                )))
            }
        }
        sqlx::query("UPDATE trash SET restored = 1 WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Permanently forget a trash entry (the aggregate row is already gone).
    pub async fn purge(&self, id: &str) -> Result<(), AppError> {
        trash::purge(&self.pool, id).await
    }
}

async fn restore_plain(tx: &mut Tx<'_>, row: &trash::TrashRow) -> Result<(), AppError> {
    let mut payload = serde_json::from_str::<StoredMediaTrash>(&row.payload)?.into_payload();
    drop_dead_links(tx, &mut payload.media).await?;
    let media_id = payload.media.id.as_str();
    media::insert_in_tx(tx, &payload.media).await?;

    // Any order works: parent links are only checked when the tx commits.
    for node in &payload.nodes {
        node::insert_in_tx(tx, node).await?;
    }
    for progress in &payload.progress {
        tracking::set_progress_in_tx(tx, progress).await?;
    }
    if let Some(review) = &payload.review {
        review::upsert_in_tx(tx, review).await?;
    }
    if let Some(tracking) = &payload.tracking {
        restore_tracking(tx, tracking).await?;
    }
    for member in &payload.collections {
        insert_member(tx, media_id, member).await?;
    }
    payload.side.insert(tx, media_id).await
}

/// Write a saved tracking row back, letting go of a custom status that was
/// deleted in the meantime.
async fn restore_tracking(
    tx: &mut Tx<'_>,
    saved: &tracking::TrackingRecord,
) -> Result<(), AppError> {
    let mut row = saved.clone();
    if let Some(id) = &row.custom_status_id {
        if !exists(tx, "status", id).await? {
            row.custom_status_id = None;
        }
    }
    tracking::upsert_in_tx(tx, &row).await
}

async fn restore_merge(tx: &mut Tx<'_>, row: &trash::TrashRow) -> Result<(), AppError> {
    let mut payload: crate::application::merge_service::MergeTrashPayload =
        serde_json::from_str(&row.payload)?;
    let duplicate_id = payload.media.id.clone();
    if !exists(tx, "media", &payload.survivor_id).await? {
        return Err(AppError::validation(
            "the title this was merged into is gone; restore that one first",
        ));
    }

    // Undo the survivor's fold first: it releases the duplicate's provider
    // ids so re-creating the duplicate cannot collide on (provider, ext_id)
    // (code-review #9). Legacy rows without a snapshot keep the old path.
    if let Some(before) = &mut payload.survivor_before {
        // A relation to the duplicate itself comes back with its side rows.
        drop_dead_relations(tx, before).await?;
        media::update_in_tx(tx, before).await?;
    }

    // Re-create the duplicate exactly as it was before the merge.
    drop_dead_links(tx, &mut payload.media).await?;
    media::insert_in_tx(tx, &payload.media).await?;

    // Pull the merged nodes back — only those still sitting on the
    // survivor (a node deleted since cannot come back).
    for node_id in &payload.node_ids {
        sqlx::query("UPDATE content_node SET media_id = ? WHERE id = ? AND media_id = ?")
            .bind(&duplicate_id)
            .bind(node_id)
            .bind(&payload.survivor_id)
            .execute(&mut **tx)
            .await?;
    }

    // A review/tracking that was *moved* (not copied) goes home; the
    // duplicate was just re-created without one, so the move is exact.
    if payload.moved_review {
        sqlx::query("UPDATE review SET media_id = ? WHERE media_id = ?")
            .bind(&duplicate_id)
            .bind(&payload.survivor_id)
            .execute(&mut **tx)
            .await?;
    } else if let Some(review) = &payload.duplicate_review {
        // Both sides had one: the duplicate's own is recreated from the
        // undo image (it is not on the survivor to move back).
        review::upsert_in_tx(tx, review).await?;
    }
    if payload.moved_tracking {
        sqlx::query("UPDATE tracking SET media_id = ? WHERE media_id = ?")
            .bind(&duplicate_id)
            .bind(&payload.survivor_id)
            .execute(&mut **tx)
            .await?;
    } else if let Some(tracking) = &payload.duplicate_tracking {
        restore_tracking(tx, tracking).await?;
    }

    // Take back what the merge added to the survivor, and only that.
    for collection_id in &payload.added_collection_ids {
        sqlx::query("DELETE FROM collection_member WHERE collection_id = ? AND media_id = ?")
            .bind(collection_id)
            .bind(&payload.survivor_id)
            .execute(&mut **tx)
            .await?;
    }
    for (from_id, relation) in &payload.added_relations {
        sqlx::query("DELETE FROM media_relation WHERE from_id = ? AND to_id = ? AND relation = ?")
            .bind(from_id)
            .bind(&payload.survivor_id)
            .bind(relation)
            .execute(&mut **tx)
            .await?;
    }
    for entry in &payload.side.activity {
        sqlx::query("DELETE FROM activity WHERE id = ?")
            .bind(&entry.id)
            .execute(&mut **tx)
            .await?;
    }
    for session in &payload.side.sessions {
        sqlx::query("DELETE FROM reading_session WHERE media_id = ? AND started_at = ?")
            .bind(&payload.survivor_id)
            .bind(&session.started_at)
            .execute(&mut **tx)
            .await?;
    }
    payload.side.insert(tx, &duplicate_id).await?;

    if payload.collections.is_empty() {
        // Undo images written before positions were kept.
        payload.collections = payload
            .collection_ids
            .iter()
            .map(|collection_id| CollectionMemberBackup {
                collection_id: collection_id.clone(),
                added_at: Utc::now().to_rfc3339(),
                position: 0,
            })
            .collect();
    }
    for member in &payload.collections {
        insert_member(tx, &duplicate_id, member).await?;
    }
    Ok(())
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

    /// Links to a title, its history and its pinned fields hang off other
    /// tables; a collection deleted meanwhile must not block the restore.
    #[tokio::test]
    async fn restore_brings_back_side_rows_and_survives_a_deleted_collection() {
        let (pool, _path) = migrated_pool("trash_service_side_rows.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());
        let id = media_service.add_media(input("Target")).await.expect("add");
        let other = media_service
            .add_media(input("Prequel"))
            .await
            .expect("add");
        for sql in [
            "INSERT INTO media_relation (from_id, to_id, relation) VALUES (?2, ?1, 'sequel')",
            "INSERT INTO media_field_override (media_id, field, updated_at) \
             SELECT ?1, 'synopsis', '2026-01-01' WHERE ?2 <> ''",
            "INSERT INTO collection (id, name, created_at) \
             SELECT 'c-1', 'Later deleted', '2026-01-01' WHERE ?1 <> ?2",
            "INSERT INTO collection_member (collection_id, media_id, added_at) \
             SELECT 'c-1', ?1, '2026-01-01' WHERE ?2 <> ''",
        ] {
            sqlx::query(sql)
                .bind(id.as_str())
                .bind(other.as_str())
                .execute(&pool)
                .await
                .expect(sql);
        }

        let trash_id = trash_service.delete_media(id.as_str()).await.unwrap();
        sqlx::query("DELETE FROM collection")
            .execute(&pool)
            .await
            .unwrap();
        trash_service
            .restore_media(&trash_id)
            .await
            .expect("restore");

        for (sql, what) in [
            ("SELECT COUNT(*) FROM media_relation", "incoming relation"),
            ("SELECT COUNT(*) FROM media_field_override", "pinned field"),
            (
                "SELECT COUNT(*) FROM activity WHERE media_id <> '' AND kind = 'added'",
                "history",
            ),
        ] {
            let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
            assert_eq!(n, if what == "history" { 2 } else { 1 }, "{what}");
        }
    }

    /// The old undo deleted the row it collided with: a live title.
    #[tokio::test]
    async fn a_failed_restore_leaves_an_existing_title_alone() {
        let (pool, _path) = migrated_pool("trash_service_collision.db").await;
        let media_service = MediaService::new(pool.clone());
        let trash_service = TrashService::new(pool.clone());
        let id = media_service.add_media(input("Twice")).await.expect("add");
        let trash_id = trash_service.delete_media(id.as_str()).await.unwrap();
        sqlx::query(
            "INSERT INTO media (id, content_type, title_main, created_at, updated_at) \
             VALUES (?, 'novel', 'Live', 'x', 'x')",
        )
        .bind(id.as_str())
        .execute(&pool)
        .await
        .unwrap();

        assert!(trash_service.restore_media(&trash_id).await.is_err());

        let live = media_service.get_media(id.as_str()).await.unwrap().unwrap();
        assert_eq!(live.title_main, "Live");
        assert_eq!(trash_service.list_trash().await.unwrap().len(), 1);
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
