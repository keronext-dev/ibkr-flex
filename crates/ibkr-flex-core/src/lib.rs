//! Public, storage-agnostic building blocks shared by the IBKR Flex downloader
//! and the private Keronext client.

mod collection_csv;

pub use collection_csv::{
    COLLECTION_CONFIGURATION_COLUMNS, CollectionConfiguration, FLEX_QUERY_TYPES,
    SynchronizationPreview, SynchronizationStrategy, export_collection_configurations,
    export_collection_configurations_with_flex_tokens, parse_collection_configurations,
    preview_synchronization,
};

pub type Result<T> = std::result::Result<T, String>;

pub const DEFAULT_ARCHIVE_ROOT: &str = "downloads";
