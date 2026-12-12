pub use sea_orm_migration::prelude::*;

mod m20260101_000001_v2_initial;
mod m20261215_000002_library_routing;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260101_000001_v2_initial::Migration),
            Box::new(m20261215_000002_library_routing::Migration),
        ]
    }
}
