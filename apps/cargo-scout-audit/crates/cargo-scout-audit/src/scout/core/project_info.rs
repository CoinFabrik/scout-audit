use crate::{scout::output::report::Package, util::logger::TracedError};
use anyhow::{Context, Result, anyhow, bail, ensure};
use cargo_metadata::{Metadata, MetadataCommand, PackageId, camino::Utf8PathBuf};
use lazy_static::lazy_static;
use regex::Regex;
use std::{collections::HashSet, fs, path::PathBuf};
use thiserror::Error;

#[derive(Debug)]
pub struct Project {
    pub name: String,
    pub date: String,
    pub workspace_root: PathBuf,
    pub packages: Vec<Package>,
}

lazy_static! {
    static ref NAME_REGEX: Regex = Regex::new(r"(^|\s)\w").expect("Invalid regex");
}

#[derive(Error, Debug)]
pub enum MetadataError {
    #[error("Invalid manifest path. Ensure scout is being run in a Rust project. (Path: {0})")]
    InvalidManifestPath(PathBuf),

    #[error("Failed to access Cargo.toml file. (Path: {0})")]
    CargoTomlAccessError(PathBuf),

    #[error(
        "Failed to execute metadata command, ensure this is a valid rust project or workspace directory."
    )]
    MetadataCommandFailed,
}

impl Project {
    pub fn get_metadata(manifest_path: &Option<PathBuf>) -> Result<Metadata> {
        let mut metadata_command = MetadataCommand::new();

        if let Some(manifest_path) = manifest_path {
            if !manifest_path.ends_with("Cargo.toml") {
                bail!(MetadataError::InvalidManifestPath(manifest_path.clone()));
            }

            fs::metadata(manifest_path)
                .map_err(MetadataError::CargoTomlAccessError(manifest_path.clone()).traced())?;

            metadata_command.manifest_path(manifest_path);
        }

        metadata_command
            .exec()
            .map_err(MetadataError::MetadataCommandFailed.traced())
    }

    #[tracing::instrument(name = "GET PROJECT INFO", skip_all)]
    pub fn get_info(metadata: &Metadata) -> Result<Self> {
        let packages = Self::collect_packages(metadata)?;
        let project_name = Self::format_project_name(&metadata.workspace_root)?;
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();

        let project_info = Project {
            name: project_name,
            date,
            workspace_root: metadata.workspace_root.clone().into_std_path_buf(),
            packages,
        };
        tracing::trace!(?project_info, "Project info");
        Ok(project_info)
    }

    fn collect_packages(metadata: &Metadata) -> Result<Vec<Package>> {
        let package_ids = if let Some(root_package) = metadata.root_package() {
            // Single package case
            vec![&root_package.id]
        } else if !metadata.workspace_default_members.is_empty() {
            // Multi-package case
            metadata.workspace_default_members.iter().collect()
        } else {
            bail!(
                "No packages found in the workspace. Ensure that workspace is configured properly and contains at least one package."
            );
        };

        Self::collect_selected_packages(metadata, package_ids, metadata.root_package().is_some())
    }

    /// Stellar's selected packages can differ from Cargo's default members.
    /// Report exactly the contracts whose compiler invocations were captured.
    pub fn set_analyzed_packages(
        &mut self,
        metadata: &Metadata,
        analyzed: &HashSet<String>,
    ) -> Result<()> {
        let ids = metadata
            .workspace_members
            .iter()
            .filter(|id| analyzed.contains(&id.to_string()))
            .collect::<Vec<_>>();
        ensure!(
            !ids.is_empty() && ids.len() == analyzed.len(),
            "Could not associate all analyzed contracts with workspace packages"
        );
        self.packages = Self::collect_selected_packages(metadata, ids, false)?;
        Ok(())
    }

    fn collect_selected_packages(
        metadata: &Metadata,
        package_ids: Vec<&PackageId>,
        is_single_package: bool,
    ) -> Result<Vec<Package>> {
        let mut packages = Vec::new();
        let workspace_root = &metadata.workspace_root;

        for package_id in package_ids {
            let package = metadata
                .packages
                .iter()
                .find(|p| &p.id == package_id)
                .with_context(|| format!("Package ID '{package_id}' not found in the workspace"))?;
            let manifest_path = &package.manifest_path;
            let absolute_path: PathBuf = manifest_path.clone().into();

            // Calculate relative path
            let relative_path = if is_single_package {
                // Single package case
                PathBuf::from("./Cargo.toml")
            } else {
                // Multi-package case
                manifest_path
                    .strip_prefix(workspace_root)
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| {
                        // Fallback: use the manifest filename if stripping prefix fails
                        PathBuf::from(manifest_path.file_name().unwrap_or("Cargo.toml"))
                    })
            };

            packages.push(Package {
                name: package.name.clone(),
                id: package_id.to_string(),
                absolute_path,
                relative_path,
            });
        }
        Ok(packages)
    }

    fn format_project_name(workspace_root: &Utf8PathBuf) -> Result<String> {
        workspace_root
            .file_name()
            .ok_or_else(|| anyhow!("Invalid workspace root"))
            .map(|name| {
                let project_name = name.replace('-', " ");
                NAME_REGEX
                    .replace_all(&project_name, |caps: &regex::Captures| {
                        caps.get(0).unwrap().as_str().to_uppercase()
                    })
                    .to_string()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_analyzed_nondefault_workspace_member() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("Cargo.toml"),
            "[workspace]\nmembers=['first', 'second']\ndefault-members=['first']\nresolver='2'\n",
        )
        .unwrap();
        for name in ["first", "second"] {
            let directory = root.path().join(name);
            fs::create_dir(&directory).unwrap();
            fs::write(directory.join("Cargo.toml"), format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\ncrate-type=['cdylib']\n")).unwrap();
            fs::write(directory.join("lib.rs"), "").unwrap();
        }
        let metadata = MetadataCommand::new()
            .manifest_path(root.path().join("Cargo.toml"))
            .no_deps()
            .exec()
            .unwrap();
        let mut project = Project::get_info(&metadata).unwrap();
        assert_eq!(project.packages[0].name, "first");
        let second = metadata
            .packages
            .iter()
            .find(|p| p.name == "second")
            .unwrap();
        project
            .set_analyzed_packages(&metadata, &HashSet::from([second.id.to_string()]))
            .unwrap();
        assert_eq!(project.packages.len(), 1);
        assert_eq!(project.packages[0].name, "second");
        assert_eq!(
            project.packages[0].relative_path,
            PathBuf::from("second/Cargo.toml")
        );
        assert!(
            project
                .set_analyzed_packages(&metadata, &HashSet::new())
                .is_err()
        );
    }
}
