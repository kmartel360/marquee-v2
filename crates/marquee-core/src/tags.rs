use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sea_orm::{ActiveModelTrait, EntityTrait, QueryOrder, Set};
use serde::Serialize;

use marquee_db::{
    DbPools,
    entities::{library_default_tags, tags},
};
use marquee_domain::TagId;

use crate::error::{CoreError, is_unique_violation};

#[derive(Debug, Clone, Serialize)]
pub struct TagSummary {
    pub id: TagId,
    pub name: String,
    pub libraries: u64,
    pub total_usages: u64,
    pub created_at: DateTime<Utc>,
}

pub fn normalize_tag_name(raw: &str) -> Result<String, CoreError> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.is_empty()
        || clean.len() > 64
        || !clean
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
    {
        return Err(CoreError::validation(
            "Tag name must be 1..64 characters using only a-z, 0-9, '-', '_', or '.'",
            Some("name"),
        ));
    }
    Ok(clean)
}

#[derive(Clone)]
pub struct TagService {
    db: DbPools,
}

impl TagService {
    pub fn new(db: DbPools) -> Self {
        Self { db }
    }

    pub async fn list(&self) -> Result<Vec<TagSummary>, CoreError> {
        let rows = tags::Entity::find()
            .order_by_asc(tags::Column::Name)
            .all(self.db.read().conn())
            .await?;

        let lib_links = library_default_tags::Entity::find()
            .all(self.db.read().conn())
            .await?;
        let mut lib_counts: HashMap<i64, u64> = HashMap::new();
        for link in lib_links {
            *lib_counts.entry(link.tag_id).or_default() += 1;
        }

        Ok(rows
            .into_iter()
            .map(|r| {
                let libraries = lib_counts.get(&r.id).copied().unwrap_or(0);
                TagSummary {
                    id: TagId::new(r.id),
                    name: r.name,
                    libraries,
                    total_usages: libraries,
                    created_at: r.created_at.with_timezone(&Utc),
                }
            })
            .collect())
    }

    pub async fn create(&self, raw_name: &str) -> Result<TagSummary, CoreError> {
        let clean = normalize_tag_name(raw_name)?;
        let now = Utc::now().fixed_offset();

        let inserted = self
            .db
            .write_tx(|tx| {
                let name = clean.clone();
                Box::pin(async move {
                    tags::ActiveModel {
                        name: Set(name),
                        created_at: Set(now),
                        ..Default::default()
                    }
                    .insert(tx)
                    .await
                    .map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!("Tag '{clean}' already exists"))
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        Ok(TagSummary {
            id: TagId::new(inserted.id),
            name: inserted.name,
            libraries: 0,
            total_usages: 0,
            created_at: inserted.created_at.with_timezone(&Utc),
        })
    }

    /// Renames a tag in a single UPDATE statement; all join tables reference `tags.id`.
    pub async fn rename(&self, id: TagId, raw_name: &str) -> Result<TagSummary, CoreError> {
        let clean = normalize_tag_name(raw_name)?;

        let updated = self
            .db
            .write_tx(|tx| {
                let name = clean.clone();
                Box::pin(async move {
                    let Some(existing) = tags::Entity::find_by_id(id.as_i64()).one(tx).await?
                    else {
                        return Err(CoreError::NotFound(format!("Tag {} not found", id.as_i64())));
                    };
                    if existing.name == name {
                        return Ok(existing);
                    }
                    let mut active: tags::ActiveModel = existing.into();
                    active.name = Set(name.clone());
                    active.update(tx).await.map_err(|e| {
                        if is_unique_violation(&e) {
                            CoreError::Conflict(format!("Tag '{name}' already exists"))
                        } else {
                            CoreError::from(e)
                        }
                    })
                })
            })
            .await?;

        let list = self.list().await?;
        Ok(list
            .into_iter()
            .find(|t| t.id == id)
            .unwrap_or(TagSummary {
                id,
                name: updated.name,
                libraries: 0,
                total_usages: 0,
                created_at: updated.created_at.with_timezone(&Utc),
            }))
    }

    pub async fn delete(&self, id: TagId) -> Result<(), CoreError> {
        self.db
            .write_tx(|tx| {
                Box::pin(async move {
                    let res = tags::Entity::delete_by_id(id.as_i64()).exec(tx).await?;
                    if res.rows_affected == 0 {
                        return Err(CoreError::NotFound(format!("Tag {} not found", id.as_i64())));
                    }
                    Ok(())
                })
            })
            .await
    }
}
