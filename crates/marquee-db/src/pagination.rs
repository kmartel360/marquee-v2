use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
pub struct PageRequest {
    pub page: Option<u64>,
    pub page_size: Option<u64>,
}

const MAX_PAGE_NUMBER: u64 = 10_000;

impl PageRequest {
    pub fn normalized(self) -> NormalizedPage {
        let page = self.page.unwrap_or(1).clamp(1, MAX_PAGE_NUMBER);
        let page_size = self.page_size.unwrap_or(50).clamp(1, 200);
        let offset = (page - 1)
            .saturating_mul(page_size)
            .min(i64::MAX as u64);
        NormalizedPage {
            page,
            page_size,
            offset,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NormalizedPage {
    pub page: u64,
    pub page_size: u64,
    pub offset: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Paginated<T> {
    pub items: Vec<T>,
    pub page: u64,
    pub page_size: u64,
    pub total: u64,
    pub has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl<T> Paginated<T> {
    pub fn new(items: Vec<T>, norm: NormalizedPage, total: u64) -> Self {
        let has_more = norm.offset.saturating_add(norm.page_size) < total;
        Self {
            items,
            page: norm.page,
            page_size: norm.page_size,
            total,
            has_more,
            next_cursor: None,
        }
    }
}
