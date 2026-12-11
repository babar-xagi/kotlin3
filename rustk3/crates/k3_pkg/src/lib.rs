#![forbid(unsafe_code)]

pub mod cache;
pub mod fs_util;
pub mod lockfile;
pub mod manifest;
pub mod maven;
pub mod pkg;
pub mod runtime_support;
pub mod sha256;
pub mod toolchain;

pub use cache::{build_fat_jar, JarCache};
pub use fs_util::{collect_kt_files, ensure_dir, get_k3_home, hash_sources_and_tag};
pub use lockfile::{K3Lockfile, LockedDependency};
pub use manifest::K3Manifest;
pub use pkg::{add_dependency, init_project, remove_dependency, sync_project};
pub use runtime_support::ensure_runtime_jar;
pub use toolchain::{install_toolchains, ToolchainInfo};
