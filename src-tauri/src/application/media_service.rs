//! Media application service (MISSION-038).
//!
//! Use-cases that orchestrate domain validation and persistence. Commands stay
//! thin; this module owns the flow: parse input → build the `Media` aggregate →
//! validate invariants → persist via the media repository.
//!
//! Timestamps and ids are minted here (repositories are clock-free by design):
//! ids are UUID-style, timestamps ISO 8601 UTC.

use std::collections::HashMap;
use std::str::FromStr;

use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::application::progress_service::{summary_dto, ProgressSummary};
use crate::domain::enums::{ContentType, MediaStatus};
use crate::domain::media::{Media, MediaRuntime};
use crate::domain::value_objects::{LanguageCode, MediaId};
use crate::error::AppError;
use crate::infrastructure::repositories::media as media_repo;
use crate::infrastructure::repositories::media::{
    facets as media_facets, list as list_rows, AltTitle, ExternalId, MediaFacets, MediaFilter,
    MediaRecord, MediaRelation, MediaSort, MediaSummary, TagLink,
};
use crate::infrastructure::repositories::tracking;

/// Command input for a manual add (MISSION-038).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AddMediaInput {
    pub title: String,
    pub content_type: String,
    pub format: Option<String>,
    pub pub_status: Option<String>,
    pub synopsis: Option<String>,
    pub release_year: Option<i64>,
    pub language: Option<String>,
    pub country: Option<String>,
    pub pages: Option<i64>,
    pub duration_min: Option<i64>,
    pub ep_count: Option<i64>,
    pub ch_count: Option<i64>,
    pub genres: Vec<String>,
}

/// The hand-editable, provider-owned fields of a media (MISSION-161).
///
/// The shape is total for the fields it accepts: the edit dialog always sends
/// the current values, so `None` means "cleared", not "unchanged".
#[derive(Debug, Clone, serde::Deserialize)]
pub struct UpdateMediaInput {
    pub id: String,
    pub title: String,
    pub pub_status: String,
    pub format: Option<String>,
    pub synopsis: Option<String>,
    pub release_year: Option<i64>,
    /// The full replacement genre set, by name.
    pub genres: Vec<String>,
    /// Fields to release back to the provider, so a later refresh wins again.
    #[serde(default)]
    pub unpin: Vec<String>,
}

/// Media use-cases.
pub struct MediaService {
    pool: SqlitePool,
}

/// Listing input (MISSION-041). All filters optional; empty input returns the
/// whole library ordered by title ascending.
#[derive(Debug, Default, Clone)]
pub struct MediaListInput {
    pub content_type: Option<String>,
    pub format: Option<String>,
    pub pub_status: Option<String>,
    pub genre: Option<String>,
    pub tag: Option<String>,
    pub year: Option<i64>,
    pub favorite: Option<bool>,
    pub search: Option<String>,
    pub sort: Option<String>,
    pub ascending: Option<bool>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// A serializable library row for the grid/list views.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MediaListItem {
    pub id: String,
    pub content_type: String,
    pub title: String,
    pub pub_status: String,
    pub release_year: Option<i64>,
    pub cover_asset_id: Option<String>,
    pub updated_at: String,
    /// User's favorite flag (MISSION-075), sourced from the `review` row.
    pub favorite: bool,
    /// Per-media progress summary driving the in-grid quick controls (MISSION-049).
    pub progress: ProgressSummary,
}

impl MediaService {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Total number of titles in the library (the status-bar count, MISSION-146).
    pub async fn total(&self) -> Result<i64, AppError> {
        media_repo::count_all(&self.pool).await
    }

    /// Provider-owned fields the user has pinned by editing them (MISSION-161).
    pub async fn field_overrides(&self, id: &str) -> Result<Vec<String>, AppError> {
        media_repo::field_overrides(&self.pool, id).await
    }

    /// Create a media entry from manual input; resolves with the new media id.
    pub async fn add_media(&self, input: AddMediaInput) -> Result<MediaId, AppError> {
        let now = Utc::now().to_rfc3339();
        let id = MediaId::new(format!("m-{}", Uuid::new_v4()))?;
        let content_type = ContentType::from_str(&input.content_type)?;
        let status = MediaStatus::from_str(input.pub_status.as_deref().unwrap_or("unknown"))?;
        let language = input
            .language
            .as_deref()
            .map(LanguageCode::new)
            .transpose()?;
        let release_year = input
            .release_year
            .map(u16::try_from)
            .transpose()
            .map_err(|_| AppError::validation("release year out of range"))?;

        // Resolve typed genre names to genre ids like the edit path does; a
        // raw name used as `genre_id` violated the FK and failed the add
        // (code-review #4).
        let mut genres = Vec::new();
        for name in &input.genres {
            let name = name.trim();
            if !name.is_empty() {
                genres.push(media_repo::resolve_genre(&self.pool, name).await?);
            }
        }
        genres.sort();
        genres.dedup();

        let media = Media {
            id,
            content_type,
            format: input.format,
            title: crate::domain::value_objects::Title::new(input.title, None, Vec::new())?,
            synopsis: input.synopsis,
            status,
            start_date: None,
            end_date: None,
            release_year,
            language,
            country: input.country,
            content_rating: None,
            runtime: MediaRuntime {
                pages: to_u32(input.pages)?,
                duration_min: to_u32(input.duration_min)?,
                ep_count: to_u32(input.ep_count)?,
                ch_count: to_u32(input.ch_count)?,
            },
            people: Vec::new(),
            genres,
            tags: Vec::new(),
            external_ids: Vec::new(),
            relations: Vec::new(),
            provider: None,
            provider_url: None,
            metadata_refreshed_at: None,
            created_at: now.clone(),
            updated_at: now,
        };

        media.validate()?;
        let record = to_record(&media);
        crate::infrastructure::repositories::media::create(&self.pool, &record).await?;
        crate::application::activity_service::log_added(&self.pool, media.id.as_str()).await;
        Ok(media.id)
    }

    /// Apply a hand edit to a media's user-visible metadata (MISSION-161).
    ///
    /// Every field the user actually changed is **pinned** to that value, so a
    /// provider refresh keeps it and reports that it did instead of silently
    /// replacing it; `unpin` releases the fields the user wants the provider to
    /// own again. Only the fields in this input are ever written — tracking,
    /// review, personal tags and assets are untouched (ADR-007).
    pub async fn update_media(&self, input: UpdateMediaInput) -> Result<MediaRecord, AppError> {
        let stored = media_repo::get(&self.pool, &input.id)
            .await?
            .ok_or_else(|| AppError::validation("media not found"))?;

        let title = input.title.trim();
        if title.is_empty() {
            return Err(AppError::validation("title must not be empty"));
        }
        let status = MediaStatus::from_str(input.pub_status.trim())?;

        let mut genres = Vec::new();
        for name in &input.genres {
            let name = name.trim();
            if !name.is_empty() {
                genres.push(media_repo::resolve_genre(&self.pool, name).await?);
            }
        }
        genres.sort();
        genres.dedup();

        let blank_to_none = |value: Option<String>| {
            value
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
        };

        let next = MediaRecord {
            title_main: title.to_string(),
            pub_status: status.as_str().to_string(),
            format: blank_to_none(input.format),
            synopsis: blank_to_none(input.synopsis),
            release_year: input
                .release_year
                .map(u16::try_from)
                .transpose()
                .map_err(|_| AppError::validation("release year out of range"))?
                .map(Into::into),
            genres,
            updated_at: Utc::now().to_rfc3339(),
            ..stored.clone()
        };
        media_repo::update(&self.pool, &next).await?;

        // Pin exactly what changed: re-pinning an untouched field would stop the
        // provider from ever refreshing it.
        let mut before_genres = stored.genres.clone();
        before_genres.sort();
        let mut pinned: Vec<String> = Vec::new();
        let mut pin_if = |field: &str, changed: bool| {
            if changed {
                pinned.push(field.to_string());
            }
        };
        pin_if("title_main", next.title_main != stored.title_main);
        pin_if("synopsis", next.synopsis != stored.synopsis);
        pin_if("release_year", next.release_year != stored.release_year);
        pin_if("pub_status", next.pub_status != stored.pub_status);
        pin_if("format", next.format != stored.format);
        pin_if("genres", next.genres != before_genres);

        media_repo::pin_field_overrides(&self.pool, &next.id, &pinned, &next.updated_at).await?;
        if !input.unpin.is_empty() {
            media_repo::clear_field_overrides(&self.pool, &next.id, &input.unpin).await?;
        }

        media_repo::get(&self.pool, &input.id)
            .await?
            .ok_or_else(|| AppError::internal("media vanished during update"))
    }

    /// List library entries with optional filters; title-ascending by default.
    pub async fn list_media(&self, input: MediaListInput) -> Result<Vec<MediaListItem>, AppError> {
        let sort = match input.sort.as_deref().unwrap_or("title") {
            "title" => MediaSort::Title,
            "created_at" => MediaSort::CreatedAt,
            "updated_at" => MediaSort::UpdatedAt,
            "release_year" => MediaSort::ReleaseYear,
            other => return Err(AppError::validation(format!("unknown sort: {other}"))),
        };
        let ascending = match (input.sort.as_deref(), input.ascending) {
            (None, _) => true,
            (_, Some(ascending)) => ascending,
            (Some(_), None) => false,
        };
        let filter = MediaFilter {
            content_type: input.content_type,
            format: input.format,
            pub_status: input.pub_status,
            genre: input.genre,
            tag: input.tag,
            year: input.year,
            favorite: input.favorite,
            search: input.search,
            sort,
            ascending,
            limit: input.limit,
            offset: input.offset,
        };

        let rows = list_rows(&self.pool, &filter).await?;
        self.to_list_items(rows).await
    }

    /// Distinct filter values present in the library (MISSION-041).
    pub async fn list_facets(&self) -> Result<MediaFacets, AppError> {
        media_facets(&self.pool).await
    }

    /// Read the full aggregate for one media (MISSION-042).
    pub async fn get_media(&self, id: &str) -> Result<Option<MediaRecord>, AppError> {
        crate::infrastructure::repositories::media::get(&self.pool, id).await
    }

    /// Local full-text search over titles/alt titles/people/genres/tags etc.
    /// (MISSION-043). Empty/whitespace queries resolve to no results.
    pub async fn search_media(
        &self,
        query: &str,
        content_type: Option<&str>,
    ) -> Result<Vec<MediaListItem>, AppError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let rows =
            crate::infrastructure::repositories::media::search(&self.pool, query, content_type)
                .await?;
        self.to_list_items(rows).await
    }

    /// The personal tags linked to one media (MISSION-074). Domain tags are
    /// provider metadata owned by enrichment and never surfaced here.
    pub async fn media_tags(&self, media_id: &str) -> Result<Vec<TagLink>, AppError> {
        media_repo::get(&self.pool, media_id).await?;
        media_repo::media_tags(&self.pool, media_id).await
    }

    /// Add a personal tag to one media (reused or created as needed) and
    /// resolve the updated personal-tag list (MISSION-074).
    pub async fn add_tag(&self, media_id: &str, tag: &str) -> Result<Vec<TagLink>, AppError> {
        if media_repo::get(&self.pool, media_id).await?.is_none() {
            return Err(AppError::validation(format!("media not found: {media_id}")));
        }
        let name = normalize_tag(tag)?;
        let tag_id = match media_repo::resolve_personal_tag(&self.pool, &name).await? {
            Some(id) => id,
            None => {
                let id = format!("tag-{}", Uuid::new_v4());
                media_repo::create_personal_tag(&self.pool, &id, &name).await?;
                id
            }
        };
        media_repo::add_tag_to_many(&self.pool, &tag_id, &[media_id.to_string()]).await?;
        media_repo::media_tags(&self.pool, media_id).await
    }

    /// Remove a personal tag from one media and resolve the updated personal-tag
    /// list (MISSION-074). The tag row itself is kept for other media.
    pub async fn remove_tag(&self, media_id: &str, tag_id: &str) -> Result<Vec<TagLink>, AppError> {
        if media_repo::get(&self.pool, media_id).await?.is_none() {
            return Err(AppError::validation(format!("media not found: {media_id}")));
        }
        media_repo::remove_tag_from_media(&self.pool, media_id, tag_id).await?;
        media_repo::media_tags(&self.pool, media_id).await
    }

    /// Map repo summary rows onto list items, attaching each media's progress
    /// summary in one batched pass (no per-row queries). Shared with the
    /// dashboard service (MISSION-050).
    pub(crate) async fn to_list_items(
        &self,
        rows: Vec<MediaSummary>,
    ) -> Result<Vec<MediaListItem>, AppError> {
        let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
        let summaries: HashMap<String, ProgressSummary> =
            tracking::progress_summaries(&self.pool, &ids)
                .await?
                .into_iter()
                .map(|row| (row.media_id.clone(), summary_dto(&row)))
                .collect();
        Ok(rows
            .into_iter()
            .map(|row| {
                let summary = summaries.get(&row.id);
                media_list_item(row, summary)
            })
            .collect())
    }
}

/// Trim and collapse internal whitespace on a tag name (display keeps casing).
/// Shared with the bulk action bar (MISSION-045).
pub(crate) fn normalize_tag(tag: &str) -> Result<String, AppError> {
    let collapsed = tag.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Err(AppError::validation("tag must not be empty"));
    }
    Ok(collapsed)
}

/// Map a repository summary row onto the serializable DTO.
fn media_list_item(row: MediaSummary, summary: Option<&ProgressSummary>) -> MediaListItem {
    MediaListItem {
        id: row.id,
        content_type: row.content_type,
        title: row.title_main,
        pub_status: row.pub_status,
        release_year: row.release_year,
        cover_asset_id: row.cover_asset_id,
        updated_at: row.updated_at,
        favorite: row.favorite,
        progress: summary.cloned().unwrap_or(ProgressSummary {
            percent: None,
            completed: 0,
            total: 0,
            next_label: None,
            next_node_id: None,
        }),
    }
}

fn to_u32(value: Option<i64>) -> Result<Option<u32>, AppError> {
    match value {
        None => Ok(None),
        Some(value) => u32::try_from(value)
            .map(Some)
            .map_err(|_| AppError::validation(format!("runtime value out of range: {value}"))),
    }
}

/// Map the validated domain aggregate onto the persistence record.
fn to_record(media: &Media) -> MediaRecord {
    MediaRecord {
        id: media.id.as_str().to_string(),
        content_type: media.content_type.as_str().to_string(),
        format: media.format.clone(),
        title_main: media.title.main().to_string(),
        title_original: media.title.original().map(str::to_string),
        synopsis: media.synopsis.clone(),
        pub_status: media.status.as_str().to_string(),
        start_date: media
            .start_date
            .as_ref()
            .map(|date| date.as_str().to_string()),
        end_date: media
            .end_date
            .as_ref()
            .map(|date| date.as_str().to_string()),
        release_year: media.release_year.map(Into::into),
        language: media
            .language
            .as_ref()
            .map(|lang| lang.as_str().to_string()),
        country: media.country.clone(),
        content_rating: media.content_rating.clone(),
        pages: media.runtime.pages.map(Into::into),
        duration_min: media.runtime.duration_min.map(Into::into),
        ep_count: media.runtime.ep_count.map(Into::into),
        ch_count: media.runtime.ch_count.map(Into::into),
        cover_asset_id: None,
        banner_asset_id: None,
        provider: media.provider.as_ref().map(|p| p.as_str().to_string()),
        provider_url: media.provider_url.clone(),
        metadata_refreshed_at: media.metadata_refreshed_at.clone(),
        created_at: media.created_at.clone(),
        updated_at: media.updated_at.clone(),
        alt_titles: media
            .title
            .alternatives()
            .iter()
            .map(|title| AltTitle {
                lang: String::new(),
                title: title.clone(),
            })
            .collect(),
        people: media
            .people
            .iter()
            .map(|person| person.name.clone())
            .collect(),
        genres: media.genres.clone(),
        tags: media.tags.clone(),
        external_ids: media
            .external_ids
            .iter()
            .map(|id| ExternalId {
                provider: id.provider().as_str().to_string(),
                ext_id: id.value().to_string(),
                url: id.url().map(str::to_string),
            })
            .collect(),
        relations: media
            .relations
            .iter()
            .map(|relation| MediaRelation {
                to_id: relation.to_id.as_str().to_string(),
                relation: relation.kind.as_str().to_string(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::repositories::media;
    use crate::infrastructure::test_support::migrated_pool;

    fn input() -> AddMediaInput {
        AddMediaInput {
            title: "Sword of the Dawn".into(),
            content_type: "novel".into(),
            format: Some("light_novel".into()),
            pub_status: Some("ongoing".into()),
            synopsis: Some("A blade that learns to dream.".into()),
            release_year: Some(2026),
            language: Some("ja".into()),
            country: Some("JP".into()),
            pages: Some(320),
            duration_min: None,
            ep_count: None,
            ch_count: None,
            genres: vec!["fantasy".into(), "fantasy".into()],
        }
    }

    #[tokio::test]
    async fn add_media_persists_and_returns_id() {
        let (pool, _path) = migrated_pool("media_service_add.db").await;
        let service = MediaService::new(pool.clone());

        let id = service.add_media(input()).await.expect("add media");
        assert!(id.as_str().starts_with("m-"));

        let stored = media::get(&pool, id.as_str())
            .await
            .expect("get")
            .expect("stored");
        assert_eq!(stored.title_main, "Sword of the Dawn");
        assert_eq!(stored.content_type, "novel");
        assert_eq!(stored.pub_status, "ongoing");
        assert_eq!(stored.release_year, Some(2026));
        assert_eq!(stored.pages, Some(320));
        assert_eq!(stored.genres, vec!["fantasy".to_string()]);
    }

    /// code-review #4: a hand-typed genre ("Fantasy") used to be saved as a
    /// genre_id and fail the FK; it must resolve to the seed row like the edit
    /// path does.
    #[tokio::test]
    async fn add_media_resolves_a_hand_typed_genre_name() {
        let (pool, _path) = migrated_pool("media_service_genre_name.db").await;
        let service = MediaService::new(pool.clone());

        let mut typed = input();
        typed.genres = vec!["Fantasy".into()];
        let id = service
            .add_media(typed)
            .await
            .expect("add media with a typed genre");

        let stored = media::get(&pool, id.as_str())
            .await
            .expect("get")
            .expect("stored");
        assert_eq!(stored.genres, vec!["fantasy".to_string()]);
    }

    /// code-review: the year-in-review recap counts `added` activity rows, but
    /// nothing ever wrote that kind. Creating a title must log one.
    #[tokio::test]
    async fn add_media_logs_an_added_activity() {
        let (pool, _path) = migrated_pool("media_service_added_activity.db").await;
        let service = MediaService::new(pool.clone());

        let id = service.add_media(input()).await.expect("add media");
        let entries =
            crate::infrastructure::repositories::activity::list_for_media(&pool, id.as_str(), 10)
                .await
                .expect("list activity");
        assert_eq!(entries.len(), 1, "an activity row was written");
        assert_eq!(entries[0].kind, "added");
        assert_eq!(entries[0].media_id.as_deref(), Some(id.as_str()));
    }

    #[tokio::test]
    async fn add_media_rejects_blank_title() {
        let (pool, _path) = migrated_pool("media_service_invalid.db").await;
        let service = MediaService::new(pool.clone());

        let mut bad = input();
        bad.title = "  ".into();
        let err = service
            .add_media(bad)
            .await
            .expect_err("blank title rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn add_media_rejects_unknown_content_type() {
        let (pool, _path) = migrated_pool("media_service_type.db").await;
        let service = MediaService::new(pool.clone());

        let mut bad = input();
        bad.content_type = "telepathy".into();
        let err = service
            .add_media(bad)
            .await
            .expect_err("unknown type rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn add_media_defaults_publication_status() {
        let (pool, _path) = migrated_pool("media_service_status.db").await;
        let service = MediaService::new(pool.clone());

        let mut minimal = input();
        minimal.pub_status = None;
        let id = service.add_media(minimal).await.expect("add media");
        let stored = media::get(&pool, id.as_str())
            .await
            .expect("get")
            .expect("stored");
        assert_eq!(stored.pub_status, "unknown");
    }

    #[tokio::test]
    async fn add_media_rejects_negative_runtime() {
        let (pool, _path) = migrated_pool("media_service_runtime.db").await;
        let service = MediaService::new(pool.clone());

        let mut bad = input();
        bad.pages = Some(-3);
        let err = service
            .add_media(bad)
            .await
            .expect_err("negative pages rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn list_media_returns_all_entries_title_ascending() {
        let (pool, _path) = migrated_pool("media_service_list.db").await;
        let service = MediaService::new(pool.clone());

        let mut first = input();
        first.title = "Anzu and the Paper Moon".into();
        let mut second = input();
        second.title = "Beneath the Iron Sky".into();
        service.add_media(first).await.expect("add first");
        service.add_media(second).await.expect("add second");

        let items = service
            .list_media(MediaListInput::default())
            .await
            .expect("list");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Anzu and the Paper Moon");
        assert_eq!(items[1].title, "Beneath the Iron Sky");
        assert!(items[0].id.starts_with("m-"));
        assert_eq!(items[0].content_type, "novel");
        assert_eq!(items[0].pub_status, "ongoing");
        assert_eq!(items[0].release_year, Some(2026));
    }

    #[tokio::test]
    async fn list_media_filters_by_content_type() {
        let (pool, _path) = migrated_pool("media_service_list_filter.db").await;
        let service = MediaService::new(pool.clone());

        let mut novel = input();
        novel.title = "The Clockwork Archive".into();
        let mut anime = input();
        anime.title = "Skyline Echoes".into();
        anime.content_type = "anime".into();
        service.add_media(novel).await.expect("add novel");
        service.add_media(anime).await.expect("add anime");

        let items = service
            .list_media(MediaListInput {
                content_type: Some("anime".into()),
                ..MediaListInput::default()
            })
            .await
            .expect("list anime");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Skyline Echoes");
    }

    #[tokio::test]
    async fn list_media_filters_by_format_and_year() {
        let (pool, _path) = migrated_pool("media_service_list_format_year.db").await;
        let service = MediaService::new(pool.clone());

        let mut light_novel = input();
        light_novel.title = "The Silent Witching Hour".into();
        light_novel.format = Some("light_novel".into());
        light_novel.release_year = Some(2025);
        let mut webtoon = input();
        webtoon.title = "Crimson Web".into();
        webtoon.format = Some("webtoon".into());
        webtoon.release_year = Some(2026);
        service.add_media(light_novel).await.expect("add first");
        service.add_media(webtoon).await.expect("add second");

        let by_format = service
            .list_media(MediaListInput {
                format: Some("webtoon".into()),
                ..MediaListInput::default()
            })
            .await
            .expect("list by format");
        assert_eq!(by_format.len(), 1);
        assert_eq!(by_format[0].title, "Crimson Web");

        let by_year = service
            .list_media(MediaListInput {
                year: Some(2025),
                ..MediaListInput::default()
            })
            .await
            .expect("list by year");
        assert_eq!(by_year.len(), 1);
        assert_eq!(by_year[0].title, "The Silent Witching Hour");
    }

    #[tokio::test]
    async fn get_media_returns_full_aggregate() {
        let (pool, _path) = migrated_pool("media_service_get.db").await;
        let service = MediaService::new(pool.clone());

        let mut media_input = input();
        media_input.genres = vec!["fantasy".into(), "science_fiction".into()];
        let id = service.add_media(media_input).await.expect("add media");

        let detail = service
            .get_media(id.as_str())
            .await
            .expect("get")
            .expect("stored");
        assert_eq!(detail.title_main, "Sword of the Dawn");
        assert_eq!(detail.title_original, None);
        assert_eq!(detail.content_type, "novel");
        assert_eq!(detail.format, Some("light_novel".to_string()));
        assert_eq!(detail.pub_status, "ongoing");
        assert_eq!(detail.release_year, Some(2026));
        assert_eq!(detail.language, Some("ja".to_string()));
        assert_eq!(detail.country, Some("JP".to_string()));
        assert_eq!(detail.pages, Some(320));
        assert_eq!(
            detail.synopsis.as_deref(),
            Some("A blade that learns to dream.")
        );
        assert_eq!(
            detail.genres,
            vec!["fantasy".to_string(), "science_fiction".to_string()]
        );
        assert!(detail.created_at <= detail.updated_at);
    }

    #[tokio::test]
    async fn get_media_returns_none_for_unknown_id() {
        let (pool, _path) = migrated_pool("media_service_get_missing.db").await;
        let service = MediaService::new(pool.clone());
        assert!(service
            .get_media("m-does-not-exist")
            .await
            .expect("get")
            .is_none());
    }

    #[tokio::test]
    async fn search_media_returns_matching_summaries() {
        let (pool, _path) = migrated_pool("media_service_search.db").await;
        let service = MediaService::new(pool.clone());

        let mut one = input();
        one.title = "Sword of the Dawn".into();
        service.add_media(one).await.expect("add one");

        let mut two = input();
        two.title = "Beneath the Iron Sky".into();
        service.add_media(two).await.expect("add two");

        let hits = service.search_media("sword", None).await.expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Sword of the Dawn");
    }

    #[tokio::test]
    async fn search_media_blank_query_resolves_empty() {
        let (pool, _path) = migrated_pool("media_service_search_blank.db").await;
        let service = MediaService::new(pool.clone());
        service.add_media(input()).await.expect("add media");

        assert!(service
            .search_media("   ", None)
            .await
            .expect("search")
            .is_empty());
    }

    #[tokio::test]
    async fn list_facets_returns_distinct_present_values() {
        let (pool, _path) = migrated_pool("media_service_facets.db").await;
        let service = MediaService::new(pool.clone());

        let mut one = input();
        one.title = "First Light".into();
        one.format = Some("light_novel".into());
        one.release_year = Some(2025);
        let mut two = input();
        two.title = "Second Wave".into();
        two.format = Some("webtoon".into());
        two.release_year = Some(2026);
        service.add_media(one).await.expect("add one");
        service.add_media(two).await.expect("add two");

        let facets = service.list_facets().await.expect("facets");
        assert_eq!(
            facets.formats,
            vec!["light_novel".to_string(), "webtoon".to_string()]
        );
        assert_eq!(facets.years, vec![2026, 2025]);
        assert!(!facets.genres.is_empty(), "seeded genres present");
        assert!(!facets.tags.is_empty(), "seeded domain tags present");
    }

    #[tokio::test]
    async fn list_media_rejects_unknown_sort() {
        let (pool, _path) = migrated_pool("media_service_list_sort.db").await;
        let service = MediaService::new(pool.clone());

        let err = service
            .list_media(MediaListInput {
                sort: Some("popularity".into()),
                ..MediaListInput::default()
            })
            .await
            .expect_err("unknown sort rejected");
        assert!(matches!(err, AppError::Validation(_)));
    }

    #[tokio::test]
    async fn tags_add_list_and_remove_roundtrip() {
        let (pool, _path) = migrated_pool("media_service_tags.db").await;
        let service = MediaService::new(pool.clone());
        let id = service.add_media(input()).await.expect("add media");
        let id = id.as_str().to_string();

        assert!(service
            .media_tags(&id)
            .await
            .expect("empty list")
            .is_empty());

        let after = service.add_tag(&id, "cozy").await.expect("add cozy");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].name, "cozy");
        assert_eq!(after[0].scope, "personal");

        let after = service
            .add_tag(&id, "  re-read  ")
            .await
            .expect("add re-read (whitespace collapsed)");
        assert_eq!(after.len(), 2);
        assert!(after.iter().any(|tag| tag.name == "cozy"));

        let after = service.remove_tag(&id, &after[0].id).await.expect("remove");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].name, "re-read");

        let fresh = service.media_tags(&id).await.expect("list");
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].name, "re-read");
    }

    #[tokio::test]
    async fn tags_reuse_existing_personal_tag_row() {
        let (pool, _path) = migrated_pool("media_service_tags_reuse.db").await;
        let service = MediaService::new(pool.clone());
        let first = service.add_media(input()).await.expect("first");
        let mut second = input();
        second.title = "Another Title".into();
        let second = service.add_media(second).await.expect("second");

        let a = service
            .add_tag(first.as_str(), "shelf")
            .await
            .expect("add to first");
        let b = service
            .add_tag(second.as_str(), "shelf")
            .await
            .expect("add to second");
        assert_eq!(a[0].id, b[0].id, "one shared tag row");

        let rows = media_repo::resolve_personal_tag(&pool, "shelf")
            .await
            .expect("resolve")
            .expect("tag exists");
        assert_eq!(rows, a[0].id);
    }

    #[tokio::test]
    async fn tags_only_surface_personal_scope() {
        let (pool, _path) = migrated_pool("media_service_tags_scope.db").await;
        let service = MediaService::new(pool.clone());
        let id = service.add_media(input()).await.expect("add media");

        // A domain (provider-owned) tag linked directly to the media must not
        // appear in the personal-tag list.
        sqlx::query("INSERT INTO media_tag (media_id, tag_id) VALUES (?, 'isekai')")
            .bind(id.as_str())
            .execute(&pool)
            .await
            .expect("link domain tag");

        let after = service
            .add_tag(id.as_str(), "cozy")
            .await
            .expect("add personal tag");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].name, "cozy");
        assert_eq!(after[0].scope, "personal");
    }

    #[tokio::test]
    async fn tags_reject_blank_name_and_unknown_media() {
        let (pool, _path) = migrated_pool("media_service_tags_invalid.db").await;
        let service = MediaService::new(pool.clone());

        let id = service.add_media(input()).await.expect("add media");
        assert!(matches!(
            service
                .add_tag(id.as_str(), "   ")
                .await
                .expect_err("blank"),
            AppError::Validation(_)
        ));
        assert!(matches!(
            service
                .add_tag("m-ghost", "cozy")
                .await
                .expect_err("unknown"),
            AppError::Validation(_)
        ));
        assert!(matches!(
            service
                .remove_tag("m-ghost", "tag-x")
                .await
                .expect_err("unknown"),
            AppError::Validation(_)
        ));
    }

    // ------------------------------------------------ MISSION-161: hand edits

    fn edit(id: &str) -> UpdateMediaInput {
        UpdateMediaInput {
            id: id.to_string(),
            title: "Sword of the Dawn".into(),
            pub_status: "ongoing".into(),
            format: Some("light_novel".into()),
            synopsis: Some("A blade that learns to dream.".into()),
            release_year: Some(2026),
            genres: vec!["fantasy".into()],
            unpin: Vec::new(),
        }
    }

    #[tokio::test]
    async fn update_media_writes_the_edit_and_pins_what_changed() {
        let (pool, _path) = migrated_pool("media_service_update.db").await;
        let service = MediaService::new(pool.clone());
        let id = service.add_media(input()).await.expect("add media");

        let updated = service
            .update_media(UpdateMediaInput {
                title: "  Sword of the Dusk  ".into(),
                pub_status: "completed".into(),
                format: Some("hardcover".into()),
                synopsis: Some("  Rewritten by hand.  ".into()),
                release_year: Some(2024),
                genres: vec!["fantasy".into(), "mystery".into()],
                ..edit(id.as_str())
            })
            .await
            .expect("update");

        assert_eq!(updated.title_main, "Sword of the Dusk", "trimmed");
        assert_eq!(updated.synopsis.as_deref(), Some("Rewritten by hand."));
        assert_eq!(updated.pub_status, "completed");
        assert_eq!(updated.format.as_deref(), Some("hardcover"));
        assert_eq!(updated.release_year, Some(2024));
        assert_eq!(updated.genres.len(), 2, "the genre set was replaced");
        // Fields the edit did not touch keep their values.
        assert_eq!(updated.language.as_deref(), Some("ja"));
        assert_eq!(updated.pages, Some(320));

        let expected: Vec<String> = [
            "format",
            "genres",
            "pub_status",
            "release_year",
            "synopsis",
            "title_main",
        ]
        .iter()
        .map(|field| field.to_string())
        .collect();
        assert_eq!(
            media::field_overrides(&pool, id.as_str()).await.unwrap(),
            expected,
            "every changed field is pinned, and only those"
        );
    }

    #[tokio::test]
    async fn update_media_releases_the_fields_the_user_unpins() {
        let (pool, _path) = migrated_pool("media_service_unpin.db").await;
        let service = MediaService::new(pool.clone());
        let id = service.add_media(input()).await.expect("add media");
        media::pin_field_overrides(
            &pool,
            id.as_str(),
            &["title_main".to_string(), "synopsis".to_string()],
            "2026-02-01",
        )
        .await
        .unwrap();

        // Re-sending the same values changes nothing, so only `unpin` acts.
        service
            .update_media(UpdateMediaInput {
                unpin: vec!["title_main".into(), "synopsis".into()],
                ..edit(id.as_str())
            })
            .await
            .expect("update");

        assert!(
            media::field_overrides(&pool, id.as_str())
                .await
                .unwrap()
                .is_empty(),
            "the released fields are the provider's again"
        );
    }

    #[tokio::test]
    async fn update_media_rejects_a_blank_title_and_unknown_media() {
        let (pool, _path) = migrated_pool("media_service_update_invalid.db").await;
        let service = MediaService::new(pool.clone());
        let id = service.add_media(input()).await.expect("add media");

        let blank = UpdateMediaInput {
            title: "   ".into(),
            ..edit(id.as_str())
        };
        assert!(matches!(
            service.update_media(blank).await.expect_err("blank"),
            AppError::Validation(_)
        ));

        let ghost = UpdateMediaInput {
            title: "X".into(),
            ..edit("m-ghost")
        };
        assert!(matches!(
            service.update_media(ghost).await.expect_err("unknown"),
            AppError::Validation(_)
        ));
    }
}
