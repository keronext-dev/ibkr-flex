mod cli;
pub mod collection_store;
mod config;
mod fetch;
mod inventory;
mod schema;
mod validate;
pub mod workspace_store;
pub mod yaml_store;

pub type Result<T> = std::result::Result<T, String>;

pub use cli::run;
pub use config::DEFAULT_ARCHIVE_ROOT;
pub use fetch::download_report;
pub use schema::{
    Schema, recommended_schema, report_end_from_filename, schema_for_report, schemas_for_query,
};
pub use validate::{
    SchemaMode, ValidationResult, validate_csv, validate_csv_bytes, validate_csv_bytes_with_mode,
    validate_csv_with_mode,
};
