//! EasyDrop safe path validation, manifest collection, staging, disk-space checks, and BLAKE3 verification.

pub mod path_safety;
pub mod staging;

pub use path_safety::{
    MAX_MANIFEST_ITEMS, MAX_TRANSFER_BYTES, collect_sources, unique_destination_path,
    validate_manifest, validate_relative_path,
};
pub use staging::{
    CHUNK_SIZE, STAGING_SUFFIX, available_disk_bytes, blake3_file, blake3_hex, cleanup_staging_dir,
    finalize_verified_file, staging_dir_for, staging_path_for,
};
