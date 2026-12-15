//! `fetch-python-runtime`: download the pinned [`uv`] release for this target
//! and stage it into `crates/app/resources/python-runtime/` so the app can
//! provision plugin Pythons without asking the user for one (issue #100).
//!
//! Why uv and not a bundled interpreter: see `docs/design/PYTHON_RUNTIME.md`.
//! In short, plugin setup runs `pip install` at runtime, so the environment
//! must live *outside* the signed bundle and the interpreter must be one we
//! can replace. Bundling only this small, single-file tool keeps the macOS
//! signing surface to one extra binary (signed inside-out by
//! [`crate::signing`], exactly like `llama-server`) and leaves the interpreter
//! in app data, where wheels installed later can load it without an
//! entitlement.
//!
//! Behavior contract:
//! 1. Read the pins from `crates/core/data/python-runtime.json` — the same
//!    file `openpal_core::plugin::python` embeds, so the version the bundler
//!    stages and the version the app asks uv for can never drift.
//! 2. Resolve `https://github.com/astral-sh/uv/releases/download/<version>/`
//!    and the asset for `--target` (`macos-arm64` → `uv-aarch64-apple-darwin`,
//!    `win-*` → `uv-x86_64-pc-windows-msvc.zip`, …).
//! 3. Download the asset **and** its published `.sha256`, and refuse to stage
//!    anything whose digest doesn't match — a pinned tool we can't verify is
//!    not pinned.
//! 4. Extract, keep only the `uv` binary (not `uvx`), `chmod +x`, and stage it
//!    as `crates/app/resources/python-runtime/uv[.exe]` (wiping previous
//!    contents, preserving `.gitkeep`).
//! 5. Write `python-runtime.json` next to it: the uv version, target, asset and
//!    verified SHA-256, plus the interpreter pin — the same "provenance file"
//!    shape `fetch-engine` writes as `engine-version.json`.
//! 6. On macOS, stage a no-op `stub-bin/install_name_tool`. uv calls the real
//!    one while unpacking the interpreter, and on a Mac without the Command
//!    Line Tools that opens a modal "install developer tools" dialog that
//!    blocks setup forever. Measured with the stub in place: the interpreter
//!    still runs and imports native wheels (uv only rewrites the dylib id of a
//!    library PBS already builds relocatable).
//! 7. Smoke test `uv --version`; skip with a warning when the host can't run
//!    the target (fetching arm64 on an Intel build box).
//! 8. `--force` re-downloads; otherwise an already-staged matching version is
//!    reported and skipped.
//!
//! [`uv`]: https://docs.astral.sh/uv/

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context};
use serde_json::json;

use crate::{fetch, manifest, paths};

const RELEASE_BASE: &str = "https://github.com/astral-sh/uv/releases/download";
const USER_AGENT: &str = "openpal-bundler";

/// Filename of the staged tool (`.exe` on Windows) — mirrors
/// `paths::python_runtime_binary`.
#[cfg(windows)]
const UV_BINARY: &str = "uv.exe";
#[cfg(not(windows))]
const UV_BINARY: &str = "uv";

/// The uv release asset (stem, extension) for a bundler target string.
fn uv_asset(target: &str) -> (&'static str, &'static str) {
    if target.contains("macos") {
        if target.contains("arm64") {
            ("uv-aarch64-apple-darwin", "tar.gz")
        } else {
            ("uv-x86_64-apple-darwin", "tar.gz")
        }
    } else if target.contains("win") {
        if target.contains("arm64") {
            ("uv-aarch64-pc-windows-msvc", "zip")
        } else {
            ("uv-x86_64-pc-windows-msvc", "zip")
        }
    } else if target.contains("arm64") {
        ("uv-aarch64-unknown-linux-gnu", "tar.gz")
    } else {
        ("uv-x86_64-unknown-linux-gnu", "tar.gz")
    }
}

/// Where the runtime is staged for both dev runs and bundling.
pub fn run(target: &str, force: bool, dest: Option<&Path>) -> anyhow::Result<()> {
    let pins = core_pins()?;
    let uv_version = pins
        .get("uv")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("crates/core/data/python-runtime.json has no `uv` pin"))?;
    let python_pin = pins
        .get("python")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("crates/core/data/python-runtime.json has no `python` pin"))?;

    let runtime_dir = dest
        .map(Path::to_path_buf)
        .unwrap_or_else(paths::python_runtime_dir);
    let staged_manifest = runtime_dir.join("python-runtime.json");

    if !force {
        if let Some(staged) = read_staged_manifest(&staged_manifest) {
            if staged.get("uv").and_then(|v| v.as_str()) == Some(uv_version)
                && staged.get("target").and_then(|v| v.as_str()) == Some(target)
                && paths::python_runtime_binary_in(&runtime_dir).exists()
            {
                println!(
                    "uv {uv_version} for {target} is already staged in {} (use --force to re-download)",
                    runtime_dir.display()
                );
                return Ok(());
            }
        }
    }

    let (stem, ext) = uv_asset(target);
    let asset = format!("{stem}.{ext}");
    let url = format!("{RELEASE_BASE}/{uv_version}/{asset}");
    let sha_url = format!("{url}.sha256");

    let work = std::env::temp_dir().join("openpal-bundler-python");
    if work.exists() {
        fs::remove_dir_all(&work).with_context(|| format!("failed to clear {}", work.display()))?;
    }
    fs::create_dir_all(&work).with_context(|| format!("failed to create {}", work.display()))?;

    let archive = work.join(&asset);
    println!("Downloading {asset} ({uv_version})…");
    curl(&url, &archive)?;
    let sha_file = work.join(format!("{asset}.sha256"));
    curl(&sha_url, &sha_file)?;

    let expected = fs::read_to_string(&sha_file)
        .context("reading the published .sha256")?
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let actual = manifest::sha256_hex(&archive)?;
    if expected.is_empty() || actual != expected {
        bail!(
            "SHA-256 mismatch for {asset}: expected {expected:?}, got {actual}. \
             Refusing to stage an unverified tool."
        );
    }
    println!("Verified SHA-256 ({actual}).");

    let extract_dir = work.join("extract");
    fs::create_dir_all(&extract_dir)?;
    fetch::extract_archive(&archive, &extract_dir)?;
    let src = find_file_containing(&extract_dir, UV_BINARY)
        .ok_or_else(|| anyhow!("{UV_BINARY} not found inside the extracted {asset}"))?;

    fs::create_dir_all(&runtime_dir)
        .with_context(|| format!("failed to create {}", runtime_dir.display()))?;
    for entry in fs::read_dir(&runtime_dir)? {
        let entry = entry?;
        if entry.file_name() == ".gitkeep" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }

    let staged = paths::python_runtime_binary_in(&runtime_dir);
    fs::copy(&src, &staged)
        .with_context(|| format!("failed to copy {} to {}", src.display(), staged.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }

    if cfg!(target_os = "macos") {
        stage_install_name_tool_stub(&runtime_dir)?;
    }

    fs::write(runtime_dir.join("NOTICE.txt"), NOTICE)?;

    fs::write(
        &staged_manifest,
        serde_json::to_string_pretty(&json!({
            "uv": uv_version,
            "target": target,
            "asset": asset,
            "sha256": actual,
            "python": python_pin,
        }))?,
    )?;

    if fetch::host_can_run(target) {
        fetch::smoke_test(&staged)?;
    } else {
        println!("Skipping the smoke test — this host can't execute a {target} binary.");
    }

    println!(
        "Staged uv {uv_version} ({asset}) and its pin file into {}",
        runtime_dir.display()
    );
    Ok(())
}

/// The pins `openpal_core::plugin::python` embeds at compile time.
fn core_pins() -> anyhow::Result<serde_json::Value> {
    let path = paths::repo_root().join("crates/core/data/python-runtime.json");
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("{} is not valid JSON", path.display()))
}

fn read_staged_manifest(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn curl(url: &str, dest: &Path) -> anyhow::Result<()> {
    let status = Command::new("curl")
        .args(["-fsSL", "-A", USER_AGENT, "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .context("failed to run curl — is it installed and on PATH?")?;
    if !status.success() {
        bail!("download failed: {url} — check your network connection and retry");
    }
    Ok(())
}

/// Depth-limited search for `name` anywhere under `root` (the uv archives wrap
/// the binaries in a `<stem>/` directory; a future layout change should still
/// resolve).
fn find_file_containing(root: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                return Some(path);
            }
        }
    }
    None
}

/// A no-op `install_name_tool` for uv's `PATH` on macOS — see this module's
/// doc comment for why.
fn stage_install_name_tool_stub(runtime_dir: &Path) -> anyhow::Result<()> {
    let dir = runtime_dir.join("stub-bin");
    fs::create_dir_all(&dir)?;
    let stub = dir.join("install_name_tool");
    fs::write(&stub, "#!/bin/sh\nexit 0\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The uv release archive contains no license file, so the bundle ships this
/// notice itself. (CPython is downloaded to app data at first setup rather
/// than redistributed, so its notices stay with the python-build-standalone
/// build on the user's disk.)
const NOTICE: &str = "\
uv — https://github.com/astral-sh/uv
Copyright (c) Astral Software Inc.
Licensed under the MIT License OR the Apache License, Version 2.0.
Full license texts: https://github.com/astral-sh/uv/blob/main/LICENSE-MIT
                    https://github.com/astral-sh/uv/blob/main/LICENSE-APACHE

uv installs CPython builds from python-build-standalone
(https://github.com/astral-sh/python-build-standalone) into the user's data
directory on first add-on setup; those builds ship their own LICENSE files.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_follow_the_target_os_family() {
        assert_eq!(
            uv_asset("macos-arm64"),
            ("uv-aarch64-apple-darwin", "tar.gz")
        );
        assert_eq!(uv_asset("macos-x64"), ("uv-x86_64-apple-darwin", "tar.gz"));
        assert_eq!(
            uv_asset("win-vulkan-x64"),
            ("uv-x86_64-pc-windows-msvc", "zip")
        );
        assert_eq!(
            uv_asset("ubuntu-vulkan-arm64"),
            ("uv-aarch64-unknown-linux-gnu", "tar.gz")
        );
        assert_eq!(
            uv_asset("ubuntu-vulkan-x64"),
            ("uv-x86_64-unknown-linux-gnu", "tar.gz")
        );
    }

    /// The bundler and the app must read the same pins, from the one file the
    /// app embeds — otherwise a release could stage one uv version and ask for
    /// another.
    #[test]
    fn pins_name_both_versions_and_a_staged_runtime_agrees() {
        let pins = core_pins().unwrap();
        let uv = pins.get("uv").and_then(|v| v.as_str()).unwrap_or_default();
        let python = pins
            .get("python")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(!uv.is_empty(), "no uv pin");
        assert!(!python.is_empty(), "no python pin");

        let staged_path = paths::python_runtime_dir().join("python-runtime.json");
        if let Some(staged) = read_staged_manifest(&staged_path) {
            assert_eq!(
                staged.get("uv").and_then(|v| v.as_str()),
                Some(uv),
                "the staged runtime is older than the core pins — \
                 re-run: cargo run -p openpal-bundler -- fetch-python-runtime --force"
            );
            assert_eq!(
                staged.get("python").and_then(|v| v.as_str()),
                Some(python),
                "the staged interpreter pin drifted from the core pins"
            );
        }
    }
}
