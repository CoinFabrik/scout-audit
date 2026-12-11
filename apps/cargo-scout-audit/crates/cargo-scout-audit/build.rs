use std::process::Command;

const TOOLCHAIN: [&str; 1] = ["nightly-2025-09-18"];
const COMPONENTS: [&str; 3] = ["rust-src", "llvm-tools", "rustc-dev"];
const TARGETS: [&str; 1] = ["wasm32v1-none"];

fn main() {
    for toolchain in TOOLCHAIN {
        if let Err(e) = ensure_toolchain(toolchain) {
            println!("cargo:warning={}", e);
            std::process::exit(1);
        }

        if let Err(e) = ensure_components(toolchain, &COMPONENTS) {
            println!("cargo:warning={}", e);
            std::process::exit(1);
        }

        if let Err(e) = ensure_targets(toolchain, &TARGETS) {
            println!("cargo:warning={}", e);
            std::process::exit(1);
        }

        if let Err(e) = ensure_dylint_link(toolchain) {
            println!("cargo:warning={}", e);
            std::process::exit(1);
        }
    }
}

fn ensure_targets(toolchain: &str, targets: &[&str]) -> Result<(), String> {
    let output = Command::new("rustup")
        .arg("target")
        .arg("list")
        .arg("--installed")
        .arg("--toolchain")
        .arg(toolchain)
        .output()
        .map_err(|e| format!("Failed to execute rustup: {}", e))?;

    if !output.status.success() {
        return Err(format!(
            "rustup target list failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let installed = String::from_utf8_lossy(&output.stdout);
    for target in targets {
        if !installed.lines().any(|line| line == *target) {
            println!("cargo:warning=Installing target '{}'...", target);
            let status = Command::new("rustup")
                .arg("target")
                .arg("add")
                .arg(target)
                .arg("--toolchain")
                .arg(toolchain)
                .status()
                .map_err(|e| format!("Failed to execute rustup target add: {}", e))?;

            if !status.success() {
                return Err(format!(
                    "Failed to install target '{}' for toolchain '{}'.",
                    target, toolchain
                ));
            }
        }
    }

    Ok(())
}

fn ensure_toolchain(toolchain: &str) -> Result<(), String> {
    let output = Command::new("rustup")
        .arg("toolchain")
        .arg("list")
        .output()
        .map_err(|e| format!("Failed to execute rustup: {}", e))?;

    if !output.status.success() {
        return Err(format!(
            "rustup command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let toolchain_list = String::from_utf8_lossy(&output.stdout);

    if !toolchain_list.contains(toolchain) {
        println!("cargo:warning=Installing toolchain '{}'...", toolchain);
        let status = Command::new("rustup")
            .arg("toolchain")
            .arg("install")
            .arg(toolchain)
            .status()
            .map_err(|e| format!("Failed to execute rustup toolchain install: {}", e))?;

        if !status.success() {
            return Err(format!(
                "Failed to install toolchain '{}'. Please install it manually.",
                toolchain
            ));
        }
    }

    Ok(())
}

fn ensure_components(toolchain: &str, components: &[&str]) -> Result<(), String> {
    let output = Command::new("rustup")
        .arg("component")
        .arg("list")
        .arg("--toolchain")
        .arg(toolchain)
        .output()
        .map_err(|e| format!("Failed to execute rustup: {}", e))?;

    if !output.status.success() {
        return Err(format!(
            "rustup command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let component_list = String::from_utf8_lossy(&output.stdout);

    for component in components {
        let is_installed = match *component {
            "rust-src" => component_list.contains("rust-src (installed)"),
            "llvm-tools" | "rustc-dev" => component_list
                .lines()
                .any(|line| line.starts_with(component) && line.ends_with("(installed)")),
            _ => false,
        };

        if !is_installed {
            println!("cargo:warning=Installing {} component...", component);
            let status = Command::new("rustup")
                .arg("component")
                .arg("add")
                .arg(component)
                .arg("--toolchain")
                .arg(toolchain)
                .status()
                .map_err(|e| format!("Failed to execute rustup component add: {}", e))?;

            if !status.success() {
                return Err(format!(
                    "Failed to install {} component. Please install it manually.",
                    component
                ));
            }
        }
    }

    Ok(())
}

fn ensure_dylint_link(toolchain: &str) -> Result<(), String> {
    let cargo_path = toolchain_bin(toolchain, "cargo")?;
    let rustc_path = toolchain_bin(toolchain, "rustc")?;

    let status = Command::new(cargo_path)
        // Keep custom linkers on the same explicitly selected toolchain too.
        .env("RUSTUP_TOOLCHAIN", toolchain)
        // A nested install must not wait on the parent Cargo build's target
        // lock when the caller supplies CARGO_TARGET_DIR (or a Cargo config).
        .env_remove("CARGO_TARGET_DIR")
        .env("RUSTC", rustc_path)
        .arg("install")
        .arg("--target-dir")
        .arg(
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"))
                .join("dylint-link-install"),
        )
        .arg("--force")
        .arg("dylint-link")
        .status()
        .map_err(|e| format!("Failed to execute cargo install dylint-link: {}", e))?;

    if !status.success() {
        return Err(format!(
            "Failed to install dylint-link for toolchain '{}'. Please install it manually.",
            toolchain
        ));
    }

    Ok(())
}

fn toolchain_bin(toolchain: &str, bin: &str) -> Result<String, String> {
    let output = Command::new("rustup")
        .arg("which")
        .arg(bin)
        .arg("--toolchain")
        .arg(toolchain)
        .output()
        .map_err(|e| format!("Failed to execute rustup which {}: {}", bin, e))?;

    if !output.status.success() {
        return Err(format!(
            "rustup which {} failed: {}",
            bin,
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        return Err(format!("rustup which {} returned empty path", bin));
    }

    Ok(path)
}
