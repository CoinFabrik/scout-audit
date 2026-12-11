//! End-to-end contract scans. Requires Stellar CLI 30+ on PATH; CI installs a
//! checksum-pinned release. Uses local Scout sources, never a published helper.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::TempDir;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|path| path.join("nightly").is_dir())
        .unwrap()
        .to_path_buf()
}

fn contract(directory: &Path, sdk: &str, assertion: bool) {
    fs::create_dir_all(directory.join("src")).unwrap();
    fs::write(
        directory.join("Cargo.toml"),
        format!(
            r#"
[package]
name = "scout-stellar-regression"
version = "0.1.0"
edition = "2021"
[lib]
crate-type = ["cdylib"]
[dependencies]
soroban-sdk = "={sdk}"
[features]
extra = []
[profile.release]
overflow-checks = true
[profile.release-with-logs]
inherits = "release"
debug-assertions = true
"#
        ),
    )
    .unwrap();
    fs::write(
        directory.join("src/lib.rs"),
        format!(
            r#"#![no_std]
use soroban_sdk::{{contract, contractimpl, Env}};
#[contract]
pub struct Contract;
#[contractimpl]
impl Contract {{
    pub fn ping(_env: Env, value: u32) -> u32 {{
        {}
        value
    }}
}}
"#,
            if assertion { "assert!(value > 0);" } else { "" }
        ),
    )
    .unwrap();
}

fn scan_command(directory: &Path, report: &Path, extra: &[&str]) -> Command {
    let repo = repository();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-scout-audit"));
    command
        .current_dir(directory)
        .env("SCOUT_OFFLINE", "1")
        .args([
            "scout-audit",
            "--filter",
            "assert-violation",
            "--output-format",
            "raw-json",
        ])
        .arg("--scout-source")
        .arg(&repo)
        .arg("--local-detectors")
        .arg(repo.join("nightly"))
        .arg("--output-path")
        .arg(report)
        .args(extra);
    command
}

fn scan(directory: &Path, report: &Path, extra: &[&str]) -> Output {
    eprintln!("Scanning contract with arguments {extra:?}");
    scan_command(directory, report, extra).output().unwrap()
}

#[cfg(unix)]
fn check_plugin_and_old_cli(root: &Path, report: &Path) {
    use std::os::unix::{fs::PermissionsExt, fs::symlink};
    let bin = root.join("plugin-bin");
    fs::create_dir(&bin).unwrap();
    symlink(
        env!("CARGO_BIN_EXE_cargo-scout-audit"),
        bin.join("stellar-scout"),
    )
    .unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let args = scan_command(root, report, &[])
        .get_args()
        .skip(1)
        .map(|a| a.to_owned())
        .collect::<Vec<_>>();
    check(
        Command::new("stellar")
            .arg("scout")
            .args(args)
            .current_dir(root)
            .env("PATH", &path)
            .env("SCOUT_OFFLINE", "1")
            .output()
            .unwrap(),
        true,
    );
    assert_eq!(assertions(report), 1);
    let fake = bin.join("stellar");
    fs::write(&fake, "#!/bin/sh\nprintf 'stellar 29.0.0\\n'\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    let failed_report = root.join("old-cli-report.json");
    let failed = check(
        scan_command(root, &failed_report, &[])
            .env("PATH", path)
            .output()
            .unwrap(),
        false,
    );
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(
        output.contains("requires Stellar CLI 30.0.0 or newer"),
        "{output}"
    );
    assert!(!failed_report.exists());
}

fn check(output: Output, success: bool) -> Output {
    assert_eq!(
        output.status.success(),
        success,
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn assertions(report: &Path) -> usize {
    fs::read_to_string(report)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["message"]["code"]["code"] == "assert_violation")
        .count()
}

#[test]
fn sdk30_reports_repeat_scans_controls_and_compiler_failures() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    contract(root, "30.0.0", true);
    let report = root.join("report.json");
    check(scan(root, &report, &[]), true);
    assert_eq!(assertions(&report), 1);
    #[cfg(unix)]
    check_plugin_and_old_cli(root, &report);
    // Reused dependencies must not suppress the contract's findings.
    eprintln!("Checking repeated scan");
    check(scan(root, &report, &[]), true);
    assert_eq!(assertions(&report), 1);
    check(
        scan(
            root,
            &report,
            &["--", "--features=extra", "--profile=release-with-logs"],
        ),
        true,
    );
    assert_eq!(assertions(&report), 1);
    let json = check(scan(root, &report, &["--", "--message-format=json"]), true);
    assert!(String::from_utf8_lossy(&json.stdout).contains("\"compiler-message\""));
    for line in String::from_utf8_lossy(&json.stdout).lines() {
        assert!(matches!(
            serde_json::from_str::<cargo_metadata::Message>(line).unwrap(),
            cargo_metadata::Message::CompilerMessage(_)
        ));
    }
    contract(root, "30.0.0", false);
    check(scan(root, &report, &[]), true);
    assert_eq!(assertions(&report), 0);
    fs::write(
        root.join("src/lib.rs"),
        "compile_error!(\"intentional regression failure\");",
    )
    .unwrap();
    let failed_report = root.join("failed.json");
    let failed = check(scan(root, &failed_report, &[]), false);
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("Stellar contract build failed")
            || String::from_utf8_lossy(&failed.stdout).contains("Stellar contract build failed")
    );
    assert!(
        !failed_report.exists(),
        "Compilation failure must not produce a clean report"
    );
}

#[test]
fn sdk27_keeps_legacy_analysis() {
    let directory = TempDir::new().unwrap();
    contract(directory.path(), "27.0.6", true);
    let report = directory.path().join("report.json");
    check(scan(directory.path(), &report, &[]), true);
    assert_eq!(assertions(&report), 1);
}
