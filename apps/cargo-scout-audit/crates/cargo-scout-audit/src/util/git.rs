use anyhow::{Context, Result, ensure};
use cargo::{GlobalContext, core::Dependency, sources::GitSource, util::cache_lock::CacheLockMode};
use std::path::PathBuf;

/// Downloads a Git repository into Cargo's cache and returns the checkout path.
pub fn download_git_repo(dependency: &Dependency, config: &GlobalContext) -> Result<PathBuf> {
    let source_id = dependency.source_id();
    ensure!(
        source_id.is_git(),
        "Expected a Git source, got `{source_id}`"
    );
    let _lock = config.acquire_package_cache_lock(CacheLockMode::DownloadExclusive)?;
    let mut source = GitSource::new(source_id, config)?;
    let packages = source.read_packages()?;
    let package_root = packages
        .first()
        .with_context(|| format!("Found no packages in `{source_id}`"))?
        .root();

    let git_path = config.git_path();
    let git_path = config.assert_package_cache_locked(CacheLockMode::DownloadExclusive, &git_path);
    ensure!(
        package_root.starts_with(git_path.join("checkouts")),
        "Unexpected path: {}",
        package_root.display()
    );
    let checkout_depth = git_path.components().count() + 3;
    Ok(package_root.components().take(checkout_depth).collect())
}
