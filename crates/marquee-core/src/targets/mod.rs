mod crud;
mod exclusions;
mod files;
mod monitoring;
mod relocation;
mod types;
mod validation;

pub use relocation::TargetMoveJobHandler;
pub use types::*;

use marquee_db::DbPools;

use crate::config_store::ConfigStore;
use crate::events::EventBus;
use crate::jobs::JobEngine;
use crate::quality::QualityService;
use crate::routing::RoutingService;

pub const JOB_TARGET_MOVE: &str = "target_move";

pub(super) const MAX_BATCH_INPUT: usize = 500;
pub(super) const CUTOFF_RECOMPUTE_CHUNK_SIZE: usize = 25;

#[derive(Clone)]
pub struct TargetService {
    pub(super) db: DbPools,
    pub(super) config_store: ConfigStore,
    pub(super) quality: QualityService,
    pub(super) events: EventBus,
    pub(super) routing: Option<RoutingService>,
    pub(super) jobs: Option<JobEngine>,
}

impl TargetService {
    pub fn new(
        db: DbPools,
        quality: QualityService,
        config_store: ConfigStore,
        events: EventBus,
    ) -> Self {
        Self {
            db,
            config_store,
            quality,
            events,
            routing: None,
            jobs: None,
        }
    }

    pub fn with_routing(mut self, routing: RoutingService) -> Self {
        self.routing = Some(routing);
        self
    }

    pub fn with_jobs(mut self, jobs: JobEngine) -> Self {
        self.jobs = Some(jobs);
        self
    }
}
