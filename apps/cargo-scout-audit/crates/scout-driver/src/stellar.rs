//! SDK 30 contracts must be built by Stellar, including its spec-shaking step.
//! Reuse this executable as Cargo's workspace compiler wrapper so diagnostics
//! reach Scout without impersonating Stellar or shipping a second compiler.
use anyhow::{bail, ensure, Context, Result};
use cargo_metadata::{Metadata, MetadataCommand};
use cargo_scout_audit::{cli_args::Scout, interop::scout::StellarBuild};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env,
    ffi::OsString,
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use tempfile::{tempdir, NamedTempFile};

pub const DRIVER_ENV: &str = "SCOUT_STELLAR_DYLINT_DRIVER";
const DIAGNOSTICS_ENV: &str = "SCOUT_STELLAR_DIAGNOSTICS";

#[derive(Default, Debug)]
struct BuildArgs {
    args: Vec<String>,
    offline: bool,
    target_dir: Option<PathBuf>,
}

// Stellar is not a cargo-check argument passthrough. Fail explicitly rather
// than silently dropping options and scanning a different build configuration.
fn build_args(opts: &Scout) -> Result<BuildArgs> {
    ensure!(!opts.debug, "SDK 30 analysis uses Stellar's release build; --debug is not supported. Use -- --profile <name> for a custom contract profile.");
    let mut result = BuildArgs::default();
    let mut args = opts.args.iter();
    while let Some(arg) = args.next() {
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v)));
        match key {
            "--release" if inline.is_none() => {}, // Stellar defaults to release.
            "--no-default-features" | "--all-features" | "--locked" if inline.is_none() => result.args.push(arg.clone()),
            "--offline" if inline.is_none() => result.offline = true,
            "--frozen" if inline.is_none() => {
                result.offline = true;
                result.args.push("--locked".into());
            }
            "--features" | "--package" | "-p" | "--profile" | "--target" | "--target-dir" | "--message-format" => {
                let value = inline.or_else(|| args.next().map(String::as_str))
                    .with_context(|| format!("Missing value for {key}"))?;
                ensure!(!value.is_empty() && !value.starts_with('-'), "Invalid value for {key}");
                match key {
                    "--target" => ensure!(value == "wasm32v1-none", "SDK 30 Stellar builds require --target=wasm32v1-none"),
                    "--target-dir" => result.target_dir = Some(PathBuf::from(value)),
                    "--message-format" => ensure!(matches!(value, "json" | "json-diagnostic-rendered-ansi"), "SDK 30 analysis supports JSON diagnostic formats only"),
                    _ => {
                        result.args.push(if key == "-p" { "--package" } else { key }.into());
                        result.args.push(value.into());
                    }
                }
            }
            _ => bail!("Argument '{arg}' is not supported by Scout's SDK 30 Stellar build. Supported options: --features, --all-features, --no-default-features, --package, --profile, --locked, --offline, --frozen, --target-dir."),
        }
    }
    Ok(result)
}

fn check_cli_version(stdout: &[u8], sdk_major: u64) -> Result<()> {
    let text = std::str::from_utf8(stdout)?;
    let mut words = text.lines().next().unwrap_or_default().split_whitespace();
    ensure!(
        words.next() == Some("stellar"),
        "Unexpected output from stellar --version"
    );
    let version = semver::Version::parse(words.next().unwrap_or_default())
        .context("Could not parse Stellar CLI version")?;
    ensure!(version.major >= sdk_major && version.pre.is_empty(),
        "Soroban SDK {sdk_major} requires Stellar CLI {sdk_major}.0.0 or newer; found {version}. Update stellar-cli.");
    Ok(())
}

fn full_toolchain(toolchain: &str) -> Result<String> {
    let output = Command::new("rustup")
        .args(["run", toolchain, "rustc", "-vV"])
        .output()?;
    ensure!(
        output.status.success(),
        "Could not inspect Rust toolchain {toolchain}"
    );
    let text = String::from_utf8(output.stdout)?;
    let host = text
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .context("rustc did not report its host triple")?;
    Ok(if toolchain.ends_with(host) {
        toolchain.into()
    } else {
        format!("{toolchain}-{host}")
    })
}

#[derive(Serialize, Deserialize, Debug)]
struct Invocation {
    manifest_dir: PathBuf,
    crate_name: String,
    primary: bool,
    contract: bool,
    success: bool,
    diagnostics: Vec<Value>,
}

fn flag_value(args: &[OsString], flag: &str) -> Option<String> {
    args.iter().enumerate().find_map(|(i, arg)| {
        let arg = arg.to_str()?;
        if arg == flag {
            args.get(i + 1)?.to_str().map(str::to_owned)
        } else {
            arg.strip_prefix(&format!("{flag}=")).map(str::to_owned)
        }
    })
}

fn diagnostics(stderr: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| value.get("$message_type").and_then(Value::as_str) == Some("diagnostic"))
        .collect()
}

/// Invoked by Cargo, not by the user. The first argument is the real rustc.
pub fn run_rustc_wrapper() -> Result<i32> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let contract = flag_value(&args, "--crate-type")
        .is_some_and(|k| k.split(',').any(|k| k == "cdylib"))
        && flag_value(&args, "--target").as_deref() == Some("wasm32v1-none");
    if contract {
        ensure!(
            flag_value(&args, "--error-format").as_deref() == Some("json"),
            "Cargo must request JSON compiler diagnostics for Scout's Stellar analysis"
        );
    }
    let driver = env::var_os(DRIVER_ENV).context("Missing Dylint driver")?;
    let directory = env::var_os(DIAGNOSTICS_ENV).context("Missing diagnostic directory")?;
    let output = Command::new(driver)
        .args(&args)
        .stdout(Stdio::inherit())
        .stderr(Stdio::piped())
        .output()
        .context("Could not execute Dylint compiler")?;
    std::io::stderr().write_all(&output.stderr)?;
    if let (Some(manifest_dir), Some(crate_name)) = (
        env::var_os("CARGO_MANIFEST_DIR"),
        flag_value(&args, "--crate-name"),
    ) {
        let invocation = Invocation {
            manifest_dir: manifest_dir.into(),
            crate_name,
            primary: env::var_os("CARGO_PRIMARY_PACKAGE").is_some(),
            contract,
            success: output.status.success(),
            diagnostics: diagnostics(&output.stderr),
        };
        let mut file = NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, &invocation)?;
        file.flush()?;
        // One file per compiler invocation: no concurrent appends or partial
        // records. The parent's TempDir owns cleanup after all children exit.
        file.keep()?;
    }
    Ok(output.status.code().unwrap_or(1))
}

fn cargo_messages(metadata: &Metadata, invocations: &[Invocation]) -> Result<Vec<Value>> {
    let mut messages = Vec::new();
    let mut contracts = 0;
    for invocation in invocations.iter().filter(|i| i.primary && i.contract) {
        ensure!(invocation.success, "A contract compiler invocation failed");
        let manifest = fs::canonicalize(invocation.manifest_dir.join("Cargo.toml"))?;
        let package = metadata
            .packages
            .iter()
            .find(|p| fs::canonicalize(&p.manifest_path).ok().as_ref() == Some(&manifest))
            .context("Could not associate Stellar compiler diagnostics with a workspace package")?;
        let target = package
            .targets
            .iter()
            .find(|t| {
                t.name.replace('-', "_") == invocation.crate_name
                    && t.crate_types.iter().any(|k| k == "cdylib")
            })
            .context("Could not associate Stellar compiler diagnostics with a contract target")?;
        for diagnostic in &invocation.diagnostics {
            ensure!(
                diagnostic.get("level").and_then(Value::as_str) != Some("error"),
                "Contract compilation reported an error"
            );
            messages.push(json!({"reason": "compiler-message", "package_id": package.id, "target": target, "message": diagnostic}));
        }
        messages.push(
            json!({"reason": "compiler-artifact", "package_id": package.id, "target": target}),
        );
        contracts += 1;
    }
    ensure!(contracts > 0, "Stellar did not compile any contract with Scout's detectors; refusing to report a clean scan ({} compiler records)", invocations.len());
    Ok(messages)
}

pub fn run(
    detectors: &[PathBuf],
    opts: &Scout,
    build: &StellarBuild,
) -> Result<(bool, NamedTempFile)> {
    let args = build_args(opts)?;
    let version = Command::new("stellar").arg("--version").output()
        .with_context(|| format!("Soroban SDK {} requires Stellar CLI {}.0.0 or newer on PATH. Install stellar-cli, then retry Scout.", build.sdk_major, build.sdk_major))?;
    ensure!(version.status.success(), "stellar --version failed");
    check_cli_version(&version.stdout, build.sdk_major)?;
    let mut command = MetadataCommand::new();
    command.no_deps();
    if let Some(manifest) = &opts.manifest_path {
        command.manifest_path(manifest);
    }
    let metadata = command.exec()?;
    let toolchain = full_toolchain(&build.toolchain)?;
    let driver = dylint::driver_builder::get(&dylint::opts::Dylint::default(), &toolchain)?;
    let libraries = detectors
        .iter()
        .map(fs::canonicalize)
        .collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        !libraries.is_empty(),
        "No detectors selected for the Stellar build"
    );
    let capture = tempdir()?;
    // Keep this invocation's compiler and diagnostic capture together.
    let wrapper = capture
        .path()
        .join(format!("scout-compiler{}", env::consts::EXE_SUFFIX));
    let executable = env::current_exe()?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&executable, &wrapper)?;
    #[cfg(not(unix))]
    fs::copy(&executable, &wrapper)?;
    // Dylint records DYLINT_LIBS in Cargo's dependency information. Per-scan
    // library aliases invalidate the analyzed crates even when Cargo would
    // otherwise replay cached warnings for a cdylib. Dependency crates that
    // do not use the workspace wrapper remain reusable. Preserve each library's
    // filename because Dylint uses it to identify the detector and toolchain.
    let libraries = libraries
        .iter()
        .enumerate()
        .map(|(index, library)| -> Result<PathBuf> {
            let directory = capture.path().join(format!("detector-{index}"));
            fs::create_dir(&directory)?;
            let alias = directory.join(library.file_name().context("Detector has no filename")?);
            #[cfg(unix)]
            std::os::unix::fs::symlink(library, &alias)?;
            #[cfg(not(unix))]
            fs::copy(library, &alias)?;
            Ok(alias)
        })
        .collect::<Result<Vec<_>>>()?;
    let records = capture.path().join("diagnostics");
    fs::create_dir(&records)?;
    let target_dir = args
        .target_dir
        .unwrap_or_else(|| metadata.target_directory.clone().into_std_path_buf())
        .join("scout-stellar");
    let mut stellar = Command::new("stellar");
    stellar
        .args(["contract", "build", "--optimize=false"])
        .args(args.args)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("RUSTUP_TOOLCHAIN", toolchain)
        .env("RUSTC_WORKSPACE_WRAPPER", wrapper)
        .env(DRIVER_ENV, driver)
        .env(DIAGNOSTICS_ENV, &records)
        .env("DYLINT_LIBS", serde_json::to_string(&libraries)?)
        .env("DYLINT_NO_DEPS", "1")
        .env("DYLINT_METADATA", "null")
        // Only the real CLI may establish the build-system context.
        .env_remove("STELLAR_CLI_VERSION")
        .env_remove("SOROBAN_SDK_BUILD_SYSTEM_SUPPORTS_SPEC_SHAKING_V2")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if args.offline {
        stellar.env("CARGO_NET_OFFLINE", "true");
    }
    if let Some(manifest) = &opts.manifest_path {
        stellar.arg("--manifest-path").arg(manifest);
    }
    let status = stellar
        .status()
        .context("Could not run stellar contract build")?;
    ensure!(
        status.success(),
        "Stellar contract build failed; no successful Scout report was generated"
    );
    let mut paths = fs::read_dir(&records)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    let invocations = paths
        .iter()
        .map(|path| -> Result<Invocation> { Ok(serde_json::from_reader(fs::File::open(path)?)?) })
        .collect::<Result<Vec<_>>>()?;
    let mut output = NamedTempFile::new()?;
    for message in cargo_messages(&metadata, &invocations)? {
        serde_json::to_writer(&mut output, &message)?;
        writeln!(output)?;
    }
    output.flush()?;
    Ok((true, output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Scout {
        Scout {
            args: args.iter().map(|a| (*a).into()).collect(),
            ..Default::default()
        }
    }

    fn fixture() -> (tempfile::TempDir, Metadata, Invocation) {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("Cargo.toml"), "[package]\nname='fixture-contract'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\ncrate-type=['cdylib']\n").unwrap();
        fs::write(directory.path().join("lib.rs"), "").unwrap();
        let metadata = MetadataCommand::new()
            .manifest_path(directory.path().join("Cargo.toml"))
            .no_deps()
            .exec()
            .unwrap();
        let invocation = Invocation {
            manifest_dir: directory.path().into(),
            crate_name: "fixture_contract".into(),
            primary: true,
            contract: true,
            success: true,
            diagnostics: vec![
                json!({"$message_type":"diagnostic", "level":"warning", "code":{"code":"assert_violation"}}),
            ],
        };
        (directory, metadata, invocation)
    }

    #[test]
    fn maps_findings_to_cargo_report_envelopes() {
        let (_directory, metadata, invocation) = fixture();
        let messages = cargo_messages(&metadata, &[invocation]).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["reason"], "compiler-message");
        assert_eq!(messages[0]["target"]["name"], "fixture_contract");
        assert_eq!(messages[0]["message"]["code"]["code"], "assert_violation");
        assert_eq!(messages[0]["package_id"], json!(metadata.packages[0].id));
        assert_eq!(messages[1]["reason"], "compiler-artifact");
    }

    #[test]
    fn accepts_analyzed_clean_contract_but_rejects_missing_coverage() {
        let (_directory, metadata, mut invocation) = fixture();
        assert!(cargo_messages(&metadata, &[]).is_err());
        invocation.diagnostics.clear();
        assert_eq!(cargo_messages(&metadata, &[invocation]).unwrap().len(), 1);
        let (_directory, metadata, mut invocation) = fixture();
        invocation.primary = false;
        assert!(cargo_messages(&metadata, &[invocation]).is_err());
    }

    #[test]
    fn compilation_errors_cannot_be_reported_as_clean() {
        let (_directory, metadata, mut invocation) = fixture();
        invocation.success = false;
        assert!(cargo_messages(&metadata, &[invocation]).is_err());
        let (_directory, metadata, mut invocation) = fixture();
        invocation.diagnostics[0]["level"] = json!("error");
        assert!(cargo_messages(&metadata, &[invocation]).is_err());
    }

    #[test]
    fn translates_cargo_options_without_losing_features() {
        let args = build_args(&options(&[
            "--target=wasm32v1-none",
            "--release",
            "--no-default-features",
            "--features=a,b",
            "-p",
            "contract",
            "--frozen",
            "--message-format=json",
        ]))
        .unwrap();
        assert!(args.offline);
        assert_eq!(
            args.args,
            [
                "--no-default-features",
                "--features",
                "a,b",
                "--package",
                "contract",
                "--locked"
            ]
        );
    }

    #[test]
    fn rejects_unsupported_or_missing_options() {
        for args in [
            &["--tests"][..],
            &["--features"],
            &["--target=wasm32-unknown-unknown"],
            &["--message-format=human"],
            &["--features", "--locked"],
        ] {
            assert!(build_args(&options(args)).is_err(), "{args:?}");
        }
        assert!(build_args(&Scout {
            debug: true,
            ..Default::default()
        })
        .is_err());
    }

    #[test]
    fn preserves_custom_profile_and_target_directory() {
        let args = build_args(&options(&[
            "--profile",
            "release-with-logs",
            "--target-dir=build",
        ]))
        .unwrap();
        assert_eq!(args.args, ["--profile", "release-with-logs"]);
        assert_eq!(args.target_dir, Some(PathBuf::from("build")));
    }

    #[test]
    fn requires_a_real_compatible_cli_version() {
        assert!(check_cli_version(b"stellar 30.0.1 (revision)\nstellar-xdr 30.0.0", 30).is_ok());
        for text in [
            "stellar 29.0.0",
            "stellar 30.0.0-rc.1",
            "cargo 30.0.0",
            "stellar broken",
        ] {
            assert!(check_cli_version(text.as_bytes(), 30).is_err());
        }
    }

    #[test]
    fn captures_only_rust_diagnostics() {
        let input = b"log line\n{\"$message_type\":\"diagnostic\",\"level\":\"warning\"}\n{\"$message_type\":\"artifact\"}\n";
        assert_eq!(
            diagnostics(input),
            vec![json!({"$message_type":"diagnostic", "level":"warning"})]
        );
    }

    #[test]
    fn parses_both_rustc_argument_forms() {
        let args = [
            "rustc",
            "--crate-name",
            "contract",
            "--target=wasm32v1-none",
        ]
        .map(OsString::from);
        assert_eq!(
            flag_value(&args, "--crate-name").as_deref(),
            Some("contract")
        );
        assert_eq!(
            flag_value(&args, "--target").as_deref(),
            Some("wasm32v1-none")
        );
        assert!(flag_value(&args, "--crate-type").is_none());
    }
}
