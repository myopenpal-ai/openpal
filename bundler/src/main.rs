//! OpenPal bundling & deployment CLI.
//!
//! This crate owns everything about *shipping* OpenPal and nothing about how
//! the app works: fetching the llama.cpp engine, staging it into the app's
//! resources, icons, release builds, code signing and notarization. It shells
//! out to standard macOS tooling (curl, unzip, codesign, xcrun) and the Tauri
//! CLI (via npx) instead of reimplementing them.
//!
//! Usage (from anywhere in the repo):
//!   cargo run -p openpal-bundler -- doctor
//!   cargo run -p openpal-bundler -- fetch-engine
//!   cargo run -p openpal-bundler -- icon
//!   cargo run -p openpal-bundler -- build [--debug]
//!   cargo run -p openpal-bundler -- sign --identity "Developer ID Application: ..."
//!   cargo run -p openpal-bundler -- notarize
//!   cargo run -p openpal-bundler -- release
//!   cargo run -p openpal-bundler -- manifest --tag v0.2.0 --portable-dir target/portable-artifacts
//!   cargo run -p openpal-bundler -- manifest --tag b1234 --kind nightly --portable-dir target/portable-artifacts
//!   cargo run -p openpal-bundler -- manifest --tag v0.2.0 --full-dir target/release/bundle   # macOS Full SKU (installed app) leg
//!   cargo run -p openpal-bundler -- engine-manifest --target macos-arm64
//!   cargo run -p openpal-bundler -- resolve-engine-tag
//!   cargo run -p openpal-bundler -- resolve-engine-tags --targets macos-arm64,macos-x64
//!   cargo run -p openpal-bundler -- engine-feed-plan --targets macos-arm64,macos-x64
//!   cargo run -p openpal-bundler -- smoke --target macos-arm64 --artifact target/portable/OpenPal-portable-macos-arm64.zip --manifest latest.json --tag v0.2.0
//!   cargo run -p openpal-bundler -- feed-check --feed-url https://github.com/myopenpal-ai/openpal/releases/latest/download/latest.json
//!   cargo run -p openpal-bundler -- feed-check --manifest target/latest.json

mod build;
mod doctor;
mod engine_feed;
mod engine_manifest;
mod engine_tags;
mod feed_check;
mod fetch;
mod icon;
mod licensing;
mod manifest;
mod model;
mod node;
mod paths;
mod portable;
mod pubkey;
mod python_runtime;
mod signing;
mod smoke;
mod stage_plugins;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::manifest::ManifestKind;

#[derive(Parser)]
#[command(name = "openpal-bundler", about, version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that every tool needed to build and ship OpenPal is available,
    /// and fetch/stage the engine automatically if it's missing (the usual
    /// reason a fresh checkout's AI won't load).
    Doctor,
    /// Download the llama.cpp engine (llama-server + dylibs) and stage it
    /// into crates/app/resources/llama/ for dev builds and bundling.
    FetchEngine {
        /// llama.cpp release tag, e.g. "b5600". Defaults to the latest release.
        #[arg(long, default_value = "latest")]
        tag: String,
        /// Target platform for the engine binaries.
        #[arg(long, default_value = "macos-arm64")]
        target: String,
        /// Re-download even if an engine is already staged.
        #[arg(long)]
        force: bool,
        /// Stage into this directory instead of the default
        /// `crates/app/resources/llama/` — handy for trying a different
        /// llama.cpp build (e.g. one with newer model-architecture support)
        /// without clobbering the shipped engine.
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Download the pinned `uv` (from crates/core/data/python-runtime.json)
    /// and stage it into crates/app/resources/python-runtime/ so the app can
    /// set plugins up without a system Python (run automatically by `build`).
    FetchPythonRuntime {
        /// Target platform for the tool, e.g. "macos-arm64".
        #[arg(long, default_value = "macos-arm64")]
        target: String,
        /// Re-download even if a matching runtime is already staged.
        #[arg(long)]
        force: bool,
        /// Stage into this directory instead of the default
        /// `crates/app/resources/python-runtime/`.
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Stage the repo's built-in plugin sources into
    /// crates/app/resources/plugins/ so packaged builds can discover them
    /// (run automatically by `build`; exposed for manual/debug use).
    StagePlugins,
    /// Generate the app icon set (procedural source PNG + `tauri icon`).
    Icon {
        /// Only regenerate the 1024px source PNG, skip `tauri icon`.
        #[arg(long)]
        source_only: bool,
    },
    /// Build the app bundle (.app + .dmg) via the Tauri CLI.
    Build {
        /// Build a debug bundle (much faster, for testing the pipeline).
        #[arg(long)]
        debug: bool,
    },
    /// Build the no-install Portable distribution for a target OS/arch
    /// (see docs/design/PORTABLE.md). macOS builds on a Mac; Windows/Linux need a
    /// matching runner.
    Portable {
        /// Engine target / OS-arch, e.g. "macos-arm64", "macos-x64",
        /// "win-vulkan-x64", "win-cpu-arm64", "ubuntu-vulkan-x64".
        #[arg(long, default_value = "macos-arm64")]
        target: String,
        /// llama.cpp release tag to build against, e.g. "b10621". Defaults to
        /// the latest release. CI resolves this per target in the workflow's
        /// `prepare` job (`resolve-engine-tags`) and passes the matrix entry's
        /// tag here so the bundle uses exactly what the cache was keyed on.
        #[arg(long, default_value = "latest")]
        engine_tag: String,
        /// Build a debug bundle (much faster, for testing the pipeline).
        #[arg(long)]
        debug: bool,
        /// Path to an extracted fixed-version WebView2 runtime (Windows only).
        #[arg(long)]
        webview2: Option<PathBuf>,
        /// Pre-stage a catalog model by id (e.g. "qwen3-4b-instruct-2507") into
        /// the bundle's read-only `models/` folder for offline use. Omit for the
        /// lighter "Portable Lite" build that downloads on first run.
        #[arg(long)]
        model: Option<String>,
        /// Required to embed a non-permissive (e.g. Llama/Gemma) model; confirms
        /// you will comply with that license's pass-through redistribution terms.
        #[arg(long)]
        accept_license: bool,
    },
    /// Download a catalog model's GGUF (and any vision projector) into a folder,
    /// verifying size and SHA-256. Use to pre-stage a model into a Portable
    /// build's `models/` folder; `portable --model` calls this internally.
    FetchModel {
        /// Catalog model id, e.g. "qwen3-4b-instruct-2507".
        #[arg(long)]
        id: String,
        /// Destination folder the GGUF is written into.
        #[arg(long)]
        dest: PathBuf,
        /// Required for non-permissive (Llama/Gemma) licenses.
        #[arg(long)]
        accept_license: bool,
    },
    /// Code-sign the built .app, including the nested engine binaries.
    Sign {
        /// e.g. "Developer ID Application: Your Name (TEAMID)". Defaults to
        /// the SIGNING_IDENTITY env var.
        #[arg(long)]
        identity: Option<String>,
    },
    /// Notarize and staple the .dmg. Reads APPLE_ID, APPLE_PASSWORD and
    /// APPLE_TEAM_ID from the environment.
    Notarize,
    /// Full pipeline: fetch-engine (if missing) -> icon (if missing) -> build
    /// -> sign + notarize (if credentials are configured).
    Release {
        #[arg(long)]
        identity: Option<String>,
    },
    /// Sign Portable artifacts and publish/merge `latest.json` — the
    /// manifest OpenPal's auto-updater checks — to a GitHub Release. Reads
    /// TAURI_SIGNING_PRIVATE_KEY / TAURI_SIGNING_PRIVATE_KEY_PASSWORD from
    /// the environment; requires `gh` (authenticated).
    Manifest {
        /// The release tag, e.g. "v0.2.0" (matches `github.ref_name` on a
        /// tag-push trigger).
        #[arg(long)]
        tag: String,
        /// Folder to scan for `OpenPal-portable-<target>.{zip,AppImage}`
        /// artifacts. Omit when publishing a Full-only update (nothing
        /// Portable to add this run) — any existing `portable` entries in
        /// the release's manifest are preserved either way.
        #[arg(long)]
        portable_dir: Option<PathBuf>,
        /// Tauri bundle output root of a local Full-SKU build (e.g.
        /// `target/release/bundle`, containing `macos/` + `dmg/`), to sign
        /// into the manifest's `platforms` block and upload: the `.app` is
        /// archived to `<name>.app.tar.gz`, signed with the updater key, and
        /// its download URL is derived from the actual file name (so it can
        /// never drift from what gets uploaded), while the `.dmg` fresh-
        /// install image is uploaded alongside. Omit when nothing Full was
        /// built this run — any existing `platforms` entries are preserved.
        #[arg(long)]
        full_dir: Option<PathBuf>,
        /// Release track (docs/RELEASING.md): `stable` (default) creates the
        /// draft-plus-human-promote release with manifest version `X.Y.Z`;
        /// `nightly` creates a **pre-release** whose manifest version is the
        /// workspace semver plus `+b{N}` build metadata (the rolling `b*`
        /// track — `/releases/latest` never resolves to a pre-release).
        #[arg(long, value_enum, default_value_t = ManifestKind::Stable)]
        kind: ManifestKind,
        /// Release notes shown in the update dialog. Omitted: keeps
        /// whatever the manifest already has.
        #[arg(long)]
        notes: Option<String>,
    },
    /// Resolve the concrete llama.cpp build tag for a release reference
    /// ("latest" or an explicit tag), following the nightly pointer release,
    /// and print just that tag. Used by `portable.yml`'s `prepare` job so the
    /// per-target engine cache key is the resolved tag, never the literal
    /// "latest".
    ResolveEngineTag {
        /// llama.cpp release reference to resolve, e.g. "latest" or "b10621".
        #[arg(long, default_value = "latest")]
        tag: String,
    },
    /// Resolve one concrete llama.cpp tag per requested target from a single
    /// upstream release snapshot. Under `latest`, a target with no upstream
    /// asset uses its checked-in fallback pin; an explicit tag stays strict.
    /// Prints machine-readable JSON for the release workflows.
    ResolveEngineTags {
        /// llama.cpp release reference to resolve, e.g. "latest" or "b10621".
        #[arg(long, default_value = "latest")]
        tag: String,
        /// Comma-separated Portable targets (or repeat the flag).
        #[arg(long, value_delimiter = ',', required = true)]
        targets: Vec<String>,
    },
    /// Resolve engine tags and compare them with the rolling `engine-latest`
    /// manifest. Prints a JSON plan whose actions tell the feed workflows
    /// which targets to publish and which pinned entries are already current.
    EngineFeedPlan {
        /// llama.cpp release reference to resolve, e.g. "latest" or "b10621".
        #[arg(long, default_value = "latest")]
        tag: String,
        /// Comma-separated Portable targets (or repeat the flag).
        #[arg(long, value_delimiter = ',', required = true)]
        targets: Vec<String>,
    },
    /// Smoke-test an assembled Portable bundle for one target: the cut's
    /// `latest.json` (from the draft release) must carry our target whose
    /// SHA-256 and minisign signature (verified against
    /// `TAURI_SIGNING_PUBLIC_KEY`) match the artifact, the bundle must report
    /// the cut's version from its own metadata, and the packaged engine must
    /// execute. Runs on the native runner matching the target.
    Smoke {
        /// Engine target / OS-arch, e.g. "macos-arm64" — must match a
        /// `portable` build this runner's OS can execute.
        #[arg(long)]
        target: String,
        /// The bundle artifact: `OpenPal-portable-<target>.{zip,AppImage}`.
        #[arg(long)]
        artifact: PathBuf,
        /// The release's `latest.json`, downloaded from the draft.
        #[arg(long)]
        manifest: PathBuf,
        /// The release tag, e.g. "v0.2.0" (`github.ref_name`).
        #[arg(long)]
        tag: String,
        /// Engine tag expected in the packaged `engine-version.json` (the
        /// per-target tag resolved before the build).
        #[arg(long)]
        engine_tag: Option<String>,
    },
    /// Fail unless the app update feed satisfies the Portable-only contract:
    /// a non-empty `portable` block of known targets, each with a URL, SHA-256,
    /// and minisign signature Portable can decode. With `--feed-url`, every
    /// advertised asset URL must resolve. With `--manifest --tag
    /// --release-assets`, every advertised URL must be attached to that draft
    /// release. A `platforms` block is ignored unless `--require-full` opts
    /// into the manual/future Full-SKU check.
    FeedCheck {
        /// Live feed to download and inspect (probes each advertised URL).
        #[arg(long, conflicts_with = "manifest")]
        feed_url: Option<String>,
        /// Local `latest.json` (e.g. a draft) to inspect without probing.
        #[arg(long, conflicts_with = "feed_url")]
        manifest: Option<PathBuf>,
        /// Also require a non-empty Full `platforms` block with a package for
        /// every `--target` (default: both macOS arches).
        #[arg(long)]
        require_full: bool,
        /// Full-SKU platform key the feed must carry; repeat or comma-separate.
        /// Requires `--require-full`; defaults to the two macOS arches.
        #[arg(long = "target", value_delimiter = ',', requires = "require_full")]
        targets: Vec<String>,
        /// Release tag whose attached assets must match the manifest URLs.
        /// Only for a local draft check; pass with `--release-assets`.
        #[arg(long)]
        tag: Option<String>,
        /// JSON from `gh release view <tag> --json assets`, used to prove each
        /// advertised manifest URL is attached to that draft release.
        #[arg(long)]
        release_assets: Option<PathBuf>,
        /// `tauri.conf.json` to read the compiled pubkey from. Defaults to the
        /// repo's `crates/app/tauri.conf.json`.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Package, sign, and publish the currently-staged llama.cpp engine
    /// (crates/app/resources/llama/) as an OpenPal-controlled, minisign-signed
    /// artifact on the rolling `engine-latest` GitHub Release — the channel the
    /// running app's in-app engine updater downloads from, independent of full
    /// OpenPal releases.
    EngineManifest {
        /// The engine tag being published, e.g. "b10516" (must match what's
        /// actually staged in engine_dir — read from engine-version.json there
        /// rather than trusting this blindly; use this flag as a sanity check /
        /// override).
        #[arg(long)]
        tag: Option<String>,
        /// Which per-platform target this staged engine is for (same vocabulary
        /// as `fetch-engine --target` / `openpal_core::update::portable_target_key`):
        /// macos-arm64, macos-x64, win-vulkan-x64, ubuntu-vulkan-x64, ubuntu-vulkan-arm64.
        #[arg(long, default_value = "macos-arm64")]
        target: String,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Doctor => doctor::run(),
        Command::FetchEngine {
            tag,
            target,
            force,
            dest,
        } => fetch::run(&tag, &target, force, dest.as_deref()),
        Command::FetchPythonRuntime {
            target,
            force,
            dest,
        } => python_runtime::run(&target, force, dest.as_deref()),
        Command::StagePlugins => stage_plugins::run(),
        Command::Icon { source_only } => icon::run(source_only),
        Command::Build { debug } => build::run(debug),
        Command::Portable {
            target,
            engine_tag,
            debug,
            webview2,
            model,
            accept_license,
        } => portable::run(
            &target,
            &engine_tag,
            debug,
            webview2.as_deref(),
            model.as_deref(),
            accept_license,
        ),
        Command::FetchModel {
            id,
            dest,
            accept_license,
        } => model::run(&id, &dest, accept_license),
        Command::Sign { identity } => signing::sign(identity.as_deref()),
        Command::Notarize => signing::notarize(),
        Command::Release { identity } => {
            // `doctor` now fetches/stages the engine itself when missing, so
            // by the time it returns Ok, `paths::engine_binary()` exists.
            doctor::run()?;
            if !paths::repo_root()
                .join("crates/app/icons/icon.icns")
                .exists()
            {
                icon::run(false)?;
            }
            build::run(false)?;
            signing::sign_and_notarize_if_configured(identity.as_deref())
        }
        Command::Manifest {
            tag,
            portable_dir,
            full_dir,
            kind,
            notes,
        } => manifest::run(
            &tag,
            kind,
            portable_dir.as_deref(),
            full_dir.as_deref(),
            notes.as_deref(),
        ),
        Command::EngineManifest { tag, target } => engine_manifest::run(tag.as_deref(), &target),
        Command::ResolveEngineTag { tag } => {
            let (resolved, _release) = fetch::resolve_tag(&tag, None, true)?;
            println!("{resolved}");
            Ok(())
        }
        Command::ResolveEngineTags { tag, targets } => {
            let (report, _resolved) = engine_tags::resolve_targets(&tag, &targets)?;
            engine_tags::print_report(&report)
        }
        Command::EngineFeedPlan { tag, targets } => engine_feed::run(&tag, &targets),
        Command::Smoke {
            target,
            artifact,
            manifest,
            tag,
            engine_tag,
        } => smoke::run(&target, &artifact, &manifest, &tag, engine_tag.as_deref()),
        Command::FeedCheck {
            feed_url,
            manifest,
            require_full,
            targets,
            tag,
            release_assets,
            config,
        } => feed_check::run(
            feed_url.as_deref(),
            manifest.as_deref(),
            require_full,
            &targets,
            tag.as_deref(),
            release_assets.as_deref(),
            config.as_deref(),
        ),
    }
}
