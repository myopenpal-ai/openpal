//! A small, runtime plugin framework.
//!
//! A **plugin** is a directory with a `plugin.json` manifest. It can be
//! enabled/disabled, may need a one-time **setup** (create a Python venv,
//! install deps, run a setup script), may run a long-lived **service** (a
//! managed sidecar, like the engine), and may handle a **chat** turn. The full
//! contract — manifest shape, the setup/service/chat process protocols, and the
//! TypeScript mirror — lives in `plugins/PLUGINS.md`.
//!
//! This module is GUI-free: the app layer discovers plugin directories (built-in
//! resources + user folder), hands them to [`PluginManager::new`], and exposes
//! the manager through Tauri commands. Mutable state (venv, downloads, logs)
//! lives under a per-plugin **data dir**, never in the (possibly read-only)
//! plugin directory.
//!
//! The Python runtime those venvs are built from lives in [`python`] — a
//! bundled, pinned `uv` that provisions its own interpreter, so setup never
//! depends on a system `python3` (issue #100).

mod python;

pub use python::{PythonToolchain, StepError, UvRuntime, VenvId};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::Instant;

const GENERIC: &str = "Something went wrong with that add-on. Please try again.";
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(120);

// User-facing setup failures. Every one of these is shown verbatim in
// Add-ons, so each names a real cause and a next step — the bug this replaces
// told people with no Python 3 at all to "check your internet connection".

/// No usable interpreter to build a venv from (the system-Python fallback
/// only: production builds carry a bundled uv and never reach this).
const PYTHON_MISSING: &str = "OpenPal needs Python 3 to set up this add-on and couldn't find one \
                               it can use. Install Python 3 from python.org, then try again.";
/// The bundled runtime couldn't install its pinned interpreter — the one path
/// here that really is usually the network.
const PYTHON_PREPARE_FAILED: &str = "Couldn't prepare the add-on's Python. Check your internet \
                                     connection and try again.";
/// The staged uv binary vanished from the app bundle.
const RUNTIME_DAMAGED: &str = "OpenPal is missing a file it needs for add-ons. Reinstalling \
                               OpenPal will fix it.";
/// `python -m venv` exists but its `pip` support was stripped (some Linux
/// distros ship `python3` without `python3-venv`).
const PYTHON_NO_PIP: &str = "This computer's Python 3 is missing a part OpenPal needs. Reinstall \
                             Python 3 (with pip) from python.org, then try again.";
const PIP_NETWORK: &str = "Couldn't install the add-on's parts. Check your internet connection \
                           and try again.";
/// Anything else pip can fail with — most often a package with no wheel for
/// this computer, which the old message blamed on the internet.
const PIP_OTHER: &str = "Couldn't install the add-on's parts. Please try again — if it keeps \
                         happening, this add-on may not work on this computer.";
/// A venv we rebuilt from scratch still couldn't be used.
const VENV_DAMAGED: &str = "OpenPal couldn't set up this add-on's Python environment. Open \
                            Add-ons and try again.";

/// Plugin ids that were renamed, as `(old, new)`. A persisted record under
/// the old id is carried over to the new one on load (see
/// [`migrate_renamed_ids`]), so an add-on the user had enabled stays enabled
/// across the rename, and a stale copy of the old plugin (e.g. one dropped
/// into `<data>/plugins/` by hand) is never discovered next to its successor.
const RENAMED_PLUGIN_IDS: &[(&str, &str)] = &[("model-router", "smart-model-router")];

// ---------------------------------------------------------------------------
// Manifest (mirrors plugin.json)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Present for python-runtime plugins (all of them, for now).
    #[serde(default)]
    pub python: Option<PythonRuntime>,
    /// Marks this plugin as core app infrastructure rather than an optional
    /// add-on: it's always treated as enabled (no `plugins.json` record, no
    /// Add-ons toggle), never appears in `list()`/`list_plugins` (there is
    /// nothing for the user to enable), and self-provisions on first actual
    /// use via [`PluginManager::ensure_capability_service`] instead of
    /// waiting for [`PluginManager::set_enabled`]. For a built-in capability
    /// that shouldn't need an enable step but still needs the same one-time
    /// Python setup + managed-service machinery every plugin gets. No shipped
    /// plugin is core today (`web-search` was, until it became an
    /// experimental add-on).
    #[serde(default)]
    pub core: bool,
    /// Puts this plugin behind the Settings → Advanced "Experimental
    /// features" switch: while that's off the plugin behaves as disabled
    /// whatever its record says (see [`PluginManager::experimental`]). A
    /// plugin that graduates drops the flag and keeps its users' choice.
    /// Independent of [`Self::core`]: a core plugin marked experimental is
    /// on exactly while the switch is.
    #[serde(default)]
    pub experimental: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PythonRuntime {
    /// `pip install -r <this>` during setup.
    #[serde(default)]
    pub requirements: Option<String>,
    /// First-run setup script (streams NDJSON progress).
    #[serde(default)]
    pub setup: Option<String>,
    /// Long-lived service launcher (gets `--port`).
    #[serde(default)]
    pub service: Option<String>,
    /// GET path that returns 2xx/3xx once the service is up.
    #[serde(default = "default_health_path")]
    pub service_health_path: String,
    /// Per-turn chat handler.
    #[serde(default)]
    pub chat: Option<String>,
}

fn default_health_path() -> String {
    "/".to_string()
}

// ---------------------------------------------------------------------------
// Status types sent to the UI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SetupState {
    NotSetup,
    SettingUp {
        message: String,
        fraction: Option<f32>,
    },
    Ready,
    /// `message` is safe to show to a non-technical user.
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServiceState {
    Stopped,
    Starting,
    Running {
        port: u16,
    },
    Failed {
        message: String,
    },
    /// The plugin declares no service.
    NotApplicable,
}

/// Flat view of one plugin for the UI (`list_plugins`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub capabilities: Vec<String>,
    pub enabled: bool,
    pub setup: SetupState,
    pub service: ServiceState,
    pub has_chat: bool,
    /// [`PluginManifest::experimental`]. Only ever `true` while experimental
    /// features are on, since an experimental plugin isn't listed otherwise.
    pub experimental: bool,
}

/// Streamed by `set_plugin_enabled` while enabling.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PluginEvent {
    Setup {
        message: String,
        fraction: Option<f32>,
    },
    Ready,
    /// `message` is safe to show to a non-technical user.
    Failed {
        message: String,
    },
}

impl PluginEvent {
    /// Translate this into the chat-turn event the UI understands, when
    /// there's something worth surfacing mid-turn — only `Setup`'s progress
    /// messages; `Ready`/`Failed` are already reflected by the caller's own
    /// success/error handling around `ensure_capability_service`, so
    /// forwarding them again here would be redundant. Shared by both call
    /// sites (plain-chat web search and the `spawn_subagent` "web-research"
    /// kind) that turn the search service's setup/start progress into a
    /// `ChatEvent::SearchSetupProgress` the chat UI already knows how to show
    /// as a status line.
    pub fn as_search_setup_chat_event(&self) -> Option<crate::types::ChatEvent> {
        match self {
            PluginEvent::Setup { message, .. } => {
                Some(crate::types::ChatEvent::SearchSetupProgress {
                    message: message.clone(),
                })
            }
            _ => None,
        }
    }
}

/// Everything the app needs to drive an enabled chat plugin's per-turn handler.
/// Internal (not serialized).
#[derive(Debug, Clone)]
pub struct ChatPlugin {
    pub id: String,
    /// The plugin venv's python.
    pub python: PathBuf,
    /// Absolute path to the chat script.
    pub script: PathBuf,
    /// Working directory (the plugin dir).
    pub cwd: PathBuf,
    pub data_dir: PathBuf,
    pub setup_ready: bool,
    pub has_service: bool,
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginRecord {
    #[serde(default)]
    enabled: bool,
    /// The `manifest.version` setup last completed for; `None` = never set up.
    #[serde(default)]
    setup_version: Option<String>,
}

struct Runtime {
    setup: SetupState,
    service: ServiceState,
    /// The running service child, if any.
    child: Option<tokio::process::Child>,
}

struct Inner {
    records: HashMap<String, PluginRecord>,
    runtime: HashMap<String, Runtime>,
}

pub struct PluginManager {
    plugins: Vec<DiscoveredPlugin>,
    /// `<app-data>/plugin-data` — per-plugin mutable state lives in `<root>/<id>`.
    data_root: PathBuf,
    /// The app-wide database — persisted enable/setup records live in its
    /// `plugin_records` singleton-row table (`crate::app_db`).
    db: Arc<Mutex<Connection>>,
    inner: tokio::sync::Mutex<Inner>,
    client: reqwest::Client,
    /// Serializes the whole check-then-act sequence in
    /// [`Self::ensure_capability_service`] (is it set up? run setup; is it
    /// running? start it) across concurrent callers — unlike `inner`, which
    /// is only ever held across one short step at a time. Without this, two
    /// turns racing to self-provision the same never-yet-set-up core
    /// service could both see "not ready" and run `setup_plugin.py`/venv
    /// creation concurrently into the same data dir.
    core_provision_lock: tokio::sync::Mutex<()>,
    /// The Settings → Advanced "Experimental features" switch
    /// (`Settings.experimental_features`). While it's off, every plugin
    /// marked [experimental](PluginManifest::experimental) behaves as
    /// disabled whatever its persisted record says: absent from
    /// [`Self::list`], never active, never enableable. Other plugins don't
    /// depend on it. The records themselves are left untouched, so turning
    /// it back on restores each plugin as it was. Off until the app layer
    /// calls [`Self::set_experimental_features`].
    experimental: AtomicBool,
    /// Where plugin venvs' Python comes from: the app's bundled `uv`
    /// ([`PythonToolchain::Uv`]) in a packaged build, or an existing interpreter
    /// ([`PythonToolchain::System`]) in dev/CI. Resolved once at construction so
    /// every setup step and venv check agrees on it.
    python: PythonToolchain,
}

impl PluginManager {
    /// Discover plugins from `plugin_dirs` (first id wins) and load persisted
    /// enable/setup records. No processes are started here. Venvs are built
    /// with a system `python3` — the app passes its bundled runtime through
    /// [`Self::with_python`] instead.
    pub fn new(plugin_dirs: Vec<PathBuf>, data_root: PathBuf, db: Arc<Mutex<Connection>>) -> Self {
        Self::with_python(plugin_dirs, data_root, db, PythonToolchain::from_env(None))
    }

    /// [`Self::new`] with an explicit Python runtime. A packaged app passes the
    /// bundled uv (see [`PythonToolchain::from_env`]), so plugin setup needs no
    /// Python on the host at all.
    pub fn with_python(
        plugin_dirs: Vec<PathBuf>,
        data_root: PathBuf,
        db: Arc<Mutex<Connection>>,
        python: PythonToolchain,
    ) -> Self {
        let mut plugins = discover(&plugin_dirs);
        plugins.retain(|p| {
            !RENAMED_PLUGIN_IDS
                .iter()
                .any(|(old, _)| *old == p.manifest.id)
        });
        let mut records = load_records(&db.lock().unwrap());
        if migrate_renamed_ids(&mut records) {
            save_records(&db.lock().unwrap(), &records);
        }
        let mut runtime = HashMap::new();
        for p in &plugins {
            let setup = if is_set_up(&records, &data_root, p, &python) {
                SetupState::Ready
            } else {
                SetupState::NotSetup
            };
            let service = if has_service(p) {
                ServiceState::Stopped
            } else {
                ServiceState::NotApplicable
            };
            runtime.insert(
                p.manifest.id.clone(),
                Runtime {
                    setup,
                    service,
                    child: None,
                },
            );
        }
        Self {
            plugins,
            data_root,
            db,
            inner: tokio::sync::Mutex::new(Inner { records, runtime }),
            client: reqwest::Client::new(),
            core_provision_lock: tokio::sync::Mutex::new(()),
            experimental: AtomicBool::new(false),
            python,
        }
    }

    /// Apply the Settings → Advanced "Experimental features" switch (see
    /// [`Self::experimental`]). Turning it off doesn't stop anything already
    /// running by itself — follow it with [`Self::stop_experimental_services`].
    pub fn set_experimental_features(&self, on: bool) {
        self.experimental.store(on, Ordering::Relaxed);
    }

    /// Whether `p` is experimental while experimental features are off, so
    /// it must behave as disabled.
    fn gated_off(&self, p: &DiscoveredPlugin) -> bool {
        p.manifest.experimental && !self.experimental.load(Ordering::Relaxed)
    }

    /// Stop every experimental plugin's running service, leaving other
    /// services and every persisted record alone — what turning
    /// "Experimental features" off does to plugins already running.
    pub async fn stop_experimental_services(&self) {
        let ids: Vec<String> = self
            .plugins
            .iter()
            .filter(|p| p.manifest.experimental)
            .map(|p| p.manifest.id.clone())
            .collect();
        for id in ids {
            self.stop_service(&id).await;
        }
    }

    /// Whether `p` is active right now: never while it's
    /// [gated off](Self::gated_off); otherwise a core plugin always is, and
    /// an add-on once the user enabled it.
    fn is_active(&self, records: &HashMap<String, PluginRecord>, p: &DiscoveredPlugin) -> bool {
        if self.gated_off(p) {
            return false;
        }
        p.manifest.core
            || records
                .get(&p.manifest.id)
                .map(|r| r.enabled)
                .unwrap_or(false)
    }

    /// Snapshot of every discovered plugin for the UI. Core plugins (see
    /// [`PluginManifest::core`]) are omitted — there's nothing for the user
    /// to enable/disable, so the Add-ons screen has nothing to show for them.
    /// Experimental plugins are omitted too while experimental features are
    /// off, so no UI surface gated on one (Browse, the Voice mic, …) can
    /// appear either.
    pub async fn list(&self) -> Vec<PluginInfo> {
        let inner = self.inner.lock().await;
        self.plugins
            .iter()
            .filter(|p| !p.manifest.core && !self.gated_off(p))
            .map(|p| {
                let rec = inner.records.get(&p.manifest.id);
                let rt = inner.runtime.get(&p.manifest.id);
                PluginInfo {
                    id: p.manifest.id.clone(),
                    name: p.manifest.name.clone(),
                    description: p.manifest.description.clone(),
                    version: p.manifest.version.clone(),
                    author: p.manifest.author.clone(),
                    capabilities: p.manifest.capabilities.clone(),
                    enabled: rec.map(|r| r.enabled).unwrap_or(false),
                    setup: rt.map(|r| r.setup.clone()).unwrap_or(SetupState::NotSetup),
                    service: rt
                        .map(|r| r.service.clone())
                        .unwrap_or(ServiceState::NotApplicable),
                    has_chat: has_chat(p),
                    experimental: p.manifest.experimental,
                }
            })
            .collect()
    }

    /// Enable or disable a plugin. Enabling runs setup (streaming progress) if
    /// needed, then starts the service; re-calling with `true` on a failed or
    /// half-set-up plugin retries. Disabling stops the service. Failures are
    /// emitted as `PluginEvent::Failed` *and* returned as `Err`. Enabling an
    /// experimental plugin is refused while experimental features are off.
    pub async fn set_enabled(
        &self,
        id: &str,
        enabled: bool,
        mut on_event: impl FnMut(PluginEvent) + Send,
    ) -> Result<(), String> {
        let plugin = self
            .find(id)
            .cloned()
            .ok_or_else(|| "That add-on isn't installed.".to_string())?;

        if enabled && self.gated_off(&plugin) {
            let message =
                "Turn on experimental features in Settings to use this add-on.".to_string();
            on_event(PluginEvent::Failed {
                message: message.clone(),
            });
            return Err(message);
        }

        {
            let mut inner = self.inner.lock().await;
            inner.records.entry(id.to_string()).or_default().enabled = enabled;
            save_records(&self.db.lock().unwrap(), &inner.records);
        }

        if !enabled {
            self.stop_service(id).await;
            return Ok(());
        }

        // Setup, if not already done for this version.
        if !self.is_ready(&plugin).await {
            self.set_setup(
                id,
                SetupState::SettingUp {
                    message: "Preparing…".to_string(),
                    fraction: Some(0.0),
                },
            )
            .await;
            if let Err(e) = self.run_setup(&plugin, &mut on_event).await {
                self.set_setup(id, SetupState::Failed { message: e.clone() })
                    .await;
                on_event(PluginEvent::Failed { message: e.clone() });
                return Err(e);
            }
            self.set_setup(id, SetupState::Ready).await;
            let mut inner = self.inner.lock().await;
            inner
                .records
                .entry(id.to_string())
                .or_default()
                .setup_version = Some(plugin.manifest.version.clone());
            save_records(&self.db.lock().unwrap(), &inner.records);
        }

        // Start the service, if the plugin has one.
        if has_service(&plugin) {
            on_event(PluginEvent::Setup {
                message: "Starting…".to_string(),
                fraction: None,
            });
            match self.start_service(&plugin).await {
                Ok(_) => {
                    on_event(PluginEvent::Ready);
                    Ok(())
                }
                Err(e) => {
                    on_event(PluginEvent::Failed { message: e.clone() });
                    Err(e)
                }
            }
        } else {
            on_event(PluginEvent::Ready);
            Ok(())
        }
    }

    /// The enabled, chat-capable plugin (if any). The caller checks
    /// `setup_ready` and calls [`ensure_service`] before driving it.
    pub async fn active_chat_plugin(&self) -> Option<ChatPlugin> {
        let inner = self.inner.lock().await;
        for p in &self.plugins {
            if !has_chat(p) {
                continue;
            }
            if !self.is_active(&inner.records, p) {
                continue;
            }
            let chat = p.manifest.python.as_ref().and_then(|py| py.chat.clone())?;
            let data_dir = self.data_root.join(&p.manifest.id);
            return Some(ChatPlugin {
                id: p.manifest.id.clone(),
                python: venv_python(&self.data_root, &p.manifest.id),
                script: p.dir.join(chat),
                cwd: p.dir.clone(),
                data_dir,
                setup_ready: is_set_up(&inner.records, &self.data_root, p, &self.python),
                has_service: has_service(p),
            });
        }
        None
    }

    /// The id of the enabled, set-up plugin that advertises `capability`
    /// (e.g. "tts", "stt") and backs it with a service, if any. The caller
    /// drives it directly over its loopback service: get the running port with
    /// [`ensure_service`], then call its HTTP endpoints. This is the
    /// service-capability analogue of [`active_chat_plugin`] (chat plugins are
    /// driven per-turn as a subprocess; service plugins are called over HTTP).
    pub async fn active_service_plugin(&self, capability: &str) -> Option<String> {
        let inner = self.inner.lock().await;
        for p in &self.plugins {
            if !provides(p, capability) {
                continue;
            }
            if !self.is_active(&inner.records, p)
                || !is_set_up(&inner.records, &self.data_root, p, &self.python)
            {
                continue;
            }
            return Some(p.manifest.id.clone());
        }
        None
    }

    /// Whether any enabled plugin advertises `capability`, regardless of
    /// whether it backs it with a service — the UI-only capability-flag
    /// pattern (`plugins/PLUGINS.md` §8), usable from Rust call sites too
    /// (not just the TS mirror, e.g. `modelBrowserAvailable`/
    /// `smartModelRouterAvailable` in `store.ts`), unlike [`Self::active_service_plugin`]
    /// which requires `has_service`/`is_set_up`. Used e.g. by
    /// `commands::classify_message` to decide whether the `smart-model-router`
    /// plugin being enabled should keep classification running even when
    /// `Settings.auto_pick_sampling` is off.
    pub async fn capability_enabled(&self, capability: &str) -> bool {
        let inner = self.inner.lock().await;
        self.plugins.iter().any(|p| {
            p.manifest.capabilities.iter().any(|c| c == capability)
                && self.is_active(&inner.records, p)
        })
    }

    /// Make sure the [active](Self::is_active) plugin backing the service
    /// `capability` (e.g. `"search"`) is running, and return its port.
    /// Callers pass the capability rather than an id, so they needn't know
    /// which plugin backs it. An add-on counts once the user enabled it and
    /// its setup finished — [`Self::set_enabled`] runs that setup, and this
    /// never races it with a second one. A [core](PluginManifest::core)
    /// plugin has no enable step, so this self-provisions it instead: runs
    /// its one-time setup first if needed. Either way the service is then
    /// started if it isn't running. `on_event` receives the same
    /// setup-progress events the Add-ons screen would have shown, so a
    /// caller mid-chat-turn can surface "Setting up…" instead of silently
    /// blocking — but only while setup/start is actually happening; an
    /// already-running service returns its port with no events at all, so a
    /// steady-state turn doesn't flash a "Starting…" status it would be
    /// misleading to show.
    ///
    /// Serialized by [`Self::core_provision_lock`] for the whole call, unlike
    /// [`Self::set_enabled`]'s per-step locking: two turns racing to
    /// self-provision the same never-yet-set-up core service is a real
    /// scenario here (there's no "enable" button forcing that to happen at
    /// most once), whereas `set_enabled` is only ever one explicit user
    /// click at a time.
    pub async fn ensure_capability_service(
        &self,
        capability: &str,
        mut on_event: impl FnMut(PluginEvent) + Send,
    ) -> Result<u16, String> {
        let _guard = self.core_provision_lock.lock().await;

        let plugin = {
            let inner = self.inner.lock().await;
            self.plugins
                .iter()
                .find(|p| provides(p, capability) && self.is_active(&inner.records, p))
                .cloned()
        }
        .ok_or_else(|| "Turn this add-on on in Plugins first.".to_string())?;
        let id = plugin.manifest.id.clone();

        if !self.is_ready(&plugin).await {
            if !plugin.manifest.core {
                return Err("This add-on is still setting up. Try again in a moment.".to_string());
            }
            self.set_setup(
                &id,
                SetupState::SettingUp {
                    message: "Preparing…".to_string(),
                    fraction: Some(0.0),
                },
            )
            .await;
            if let Err(e) = self.run_setup(&plugin, &mut on_event).await {
                self.set_setup(&id, SetupState::Failed { message: e.clone() })
                    .await;
                on_event(PluginEvent::Failed { message: e.clone() });
                return Err(e);
            }
            self.set_setup(&id, SetupState::Ready).await;
            let mut inner = self.inner.lock().await;
            let rec = inner.records.entry(id.clone()).or_default();
            rec.setup_version = Some(plugin.manifest.version.clone());
            rec.enabled = true;
            save_records(&self.db.lock().unwrap(), &inner.records);
            drop(inner);
        }

        let already_running = matches!(
            self.inner
                .lock()
                .await
                .runtime
                .get(&id)
                .map(|r| r.service.clone()),
            Some(ServiceState::Running { .. })
        );
        if !already_running {
            on_event(PluginEvent::Setup {
                message: "Starting…".to_string(),
                fraction: None,
            });
        }
        match self.ensure_service(&id).await {
            Ok(Some(port)) => {
                if !already_running {
                    on_event(PluginEvent::Ready);
                }
                Ok(port)
            }
            // `provides` above already required `has_service`, so a
            // service-capability plugin always has one.
            Ok(None) => Err(GENERIC.to_string()),
            Err(e) => {
                on_event(PluginEvent::Failed { message: e.clone() });
                Err(e)
            }
        }
    }

    /// Make sure the plugin's service is running, starting it if needed.
    /// `Ok(None)` means the plugin has no service.
    pub async fn ensure_service(&self, id: &str) -> Result<Option<u16>, String> {
        let plugin = self.find(id).cloned().ok_or_else(|| GENERIC.to_string())?;
        if !has_service(&plugin) {
            return Ok(None);
        }
        if let Some(ServiceState::Running { port }) = self
            .inner
            .lock()
            .await
            .runtime
            .get(id)
            .map(|r| r.service.clone())
        {
            return Ok(Some(port));
        }
        Ok(Some(self.start_service(&plugin).await?))
    }

    /// Stop every running service (call on app exit).
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.plugins.iter().map(|p| p.manifest.id.clone()).collect();
        for id in ids {
            self.stop_service(&id).await;
        }
    }

    /// Re-read the persisted records after something other than this
    /// manager rewrote them (a data import, see [`import_records_json`]) —
    /// otherwise the next enable/disable would save the stale in-memory copy
    /// over the import. Re-derives each idle plugin's setup state from the
    /// new records (one mid-setup or failed is left alone) and stops the
    /// service of any plugin the import turned off.
    pub async fn reload_records(&self) {
        let records = load_records(&self.db.lock().unwrap());
        let to_stop: Vec<String> = {
            let mut inner = self.inner.lock().await;
            for p in &self.plugins {
                if let Some(rt) = inner.runtime.get_mut(&p.manifest.id) {
                    if matches!(rt.setup, SetupState::Ready | SetupState::NotSetup) {
                        rt.setup = if is_set_up(&records, &self.data_root, p, &self.python) {
                            SetupState::Ready
                        } else {
                            SetupState::NotSetup
                        };
                    }
                }
            }
            inner.records = records;
            self.plugins
                .iter()
                .filter(|p| !self.is_active(&inner.records, p))
                .map(|p| p.manifest.id.clone())
                .collect()
        };
        for id in to_stop {
            self.stop_service(&id).await;
        }
    }

    // -- internals ---------------------------------------------------------

    fn find(&self, id: &str) -> Option<&DiscoveredPlugin> {
        self.plugins.iter().find(|p| p.manifest.id == id)
    }

    async fn is_ready(&self, p: &DiscoveredPlugin) -> bool {
        let inner = self.inner.lock().await;
        is_set_up(&inner.records, &self.data_root, p, &self.python)
    }

    async fn set_setup(&self, id: &str, state: SetupState) {
        let mut inner = self.inner.lock().await;
        if let Some(rt) = inner.runtime.get_mut(id) {
            rt.setup = state;
        }
    }

    async fn set_service(&self, id: &str, state: ServiceState) {
        let mut inner = self.inner.lock().await;
        if let Some(rt) = inner.runtime.get_mut(id) {
            rt.service = state;
        }
    }

    /// One-time install for a plugin: venv → requirements → setup script.
    ///
    /// A setup can fail because its venv is broken rather than because
    /// anything is missing on the machine — a partial venv from an interrupted
    /// run, or one left dangling by a Python upgrade. That failure is
    /// repaired here: the venv is thrown away and the whole setup runs once
    /// more, so a stale environment never hard-fails the add-on
    /// (`plugins/PLUGINS.md` §3).
    async fn run_setup(
        &self,
        p: &DiscoveredPlugin,
        on_event: &mut (impl FnMut(PluginEvent) + Send),
    ) -> Result<(), String> {
        match self.run_setup_steps(p, on_event, false).await {
            Ok(()) => Ok(()),
            Err(SetupFailure::Message(message)) => Err(message),
            Err(SetupFailure::DamagedVenv) => {
                tracing::warn!(
                    plugin = %p.manifest.id,
                    "its Python environment was unusable — rebuilding it once"
                );
                progress(on_event, "Repairing its Python environment…", Some(0.05));
                self.set_setup(
                    &p.manifest.id,
                    SetupState::SettingUp {
                        message: "Repairing its Python environment…".to_string(),
                        fraction: Some(0.05),
                    },
                )
                .await;
                match self.run_setup_steps(p, on_event, true).await {
                    Ok(()) => Ok(()),
                    Err(SetupFailure::Message(message)) => Err(message),
                    Err(SetupFailure::DamagedVenv) => {
                        tracing::error!(
                            plugin = %p.manifest.id,
                            "still unusable after rebuilding its venv; see {}",
                            self.data_root.join(&p.manifest.id).join("setup.log").display()
                        );
                        Err(VENV_DAMAGED.to_string())
                    }
                }
            }
        }
    }

    /// The ordered setup steps. `rebuild` forces a fresh venv even when the
    /// current one looks usable ([`Self::run_setup`]'s repair pass).
    async fn run_setup_steps(
        &self,
        p: &DiscoveredPlugin,
        on_event: &mut (impl FnMut(PluginEvent) + Send),
        rebuild: bool,
    ) -> Result<(), SetupFailure> {
        let id = &p.manifest.id;
        let Some(py) = p.manifest.python.as_ref() else {
            return Ok(()); // nothing to install
        };
        let data_dir = self.data_root.join(id);
        std::fs::create_dir_all(&data_dir).map_err(|e| {
            tracing::error!("plugin {id}: could not create data dir: {e}");
            SetupFailure::Message(GENERIC.to_string())
        })?;
        let setup_log = data_dir.join("setup.log");
        if !rebuild {
            let _ = std::fs::File::create(&setup_log); // truncate per setup run
        }
        let venv = venv_dir(&self.data_root, id);
        let venv_py = venv_python(&self.data_root, id);

        // 0. Record which runtime this run uses, so `setup.log` explains itself
        //    (a bug report about "no Python" is diagnosable from it).
        append_log_line(
            &setup_log,
            &format!("# python runtime: {}", self.python.describe()),
        );

        // 1. Python venv.
        if rebuild || !venv_is_usable(&self.data_root, id, &self.python) {
            progress(on_event, "Creating its private Python space…", Some(0.1));
            self.set_setup(
                id,
                SetupState::SettingUp {
                    message: "Creating its private Python space…".to_string(),
                    fraction: Some(0.1),
                },
            )
            .await;
            if let Err(e) = self.python.create_venv(&venv, &setup_log).await {
                tracing::error!("plugin {id}: venv creation failed: {}", e.detail());
                // Not repairable: we just built this one.
                return Err(SetupFailure::Message(venv_step_message(&self.python, &e)));
            }
            // Tag the venv so a later pin bump (or a switch from system Python
            // to the bundled runtime) reads as "needs setting up" and rebuilds
            // it here, rather than failing at service start.
            let marker = serde_json::to_string_pretty(&self.python.venv_id())
                .unwrap_or_else(|_| "{}".to_string());
            std::fs::write(venv_marker(&self.data_root, id), marker).map_err(|e| {
                tracing::error!("plugin {id}: could not write the venv marker: {e}");
                SetupFailure::Message(VENV_DAMAGED.to_string())
            })?;
        }

        // 2. pip requirements.
        if let Some(req) = py.requirements.as_deref() {
            progress(on_event, "Installing its building blocks…", Some(0.25));
            self.set_setup(
                id,
                SetupState::SettingUp {
                    message: "Installing its building blocks…".to_string(),
                    fraction: Some(0.25),
                },
            )
            .await;
            if let Err(e) = self
                .python
                .install_requirements(&venv_py, &p.dir.join(req), &setup_log)
                .await
            {
                tracing::error!(
                    "plugin {id}: installing requirements failed: {}",
                    e.detail()
                );
                return Err(if e.is_spawn() {
                    // Nothing ran: the venv's interpreter is gone or not
                    // executable, which a rebuild fixes.
                    SetupFailure::DamagedVenv
                } else {
                    let tail = read_log_tail(&setup_log, 200_000);
                    SetupFailure::Message(classify_install_failure(&tail).to_string())
                });
            }
        }

        // 3. plugin-specific setup script (streams its own progress).
        if let Some(setup) = py.setup.as_deref() {
            self.run_setup_script(
                &venv_py,
                &p.dir.join(setup),
                &p.dir,
                &data_dir,
                &setup_log,
                on_event,
                id,
            )
            .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // internal helper; every arg is already a distinct required input, not a candidate for bundling.
    async fn run_setup_script(
        &self,
        python: &Path,
        script: &Path,
        cwd: &Path,
        data_dir: &Path,
        log: &Path,
        on_event: &mut (impl FnMut(PluginEvent) + Send),
        id: &str,
    ) -> Result<(), SetupFailure> {
        let err = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .map_err(|e| {
                tracing::error!("plugin {id}: open setup log: {e}");
                SetupFailure::Message(GENERIC.to_string())
            })?;
        let mut child = Command::new(python)
            .arg(script)
            .arg("--data-dir")
            .arg(data_dir)
            .current_dir(cwd)
            .env("PYTHONUNBUFFERED", "1")
            .env("OPENPAL_PLUGIN_DATA", data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(err))
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                tracing::error!("plugin {id}: spawn setup script: {e}");
                if e.kind() == std::io::ErrorKind::NotFound {
                    // The venv's interpreter is gone or not executable.
                    SetupFailure::DamagedVenv
                } else {
                    SetupFailure::Message(GENERIC.to_string())
                }
            })?;

        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill().await;
            return Err(SetupFailure::Message(GENERIC.to_string()));
        };
        let mut lines = BufReader::new(stdout).lines();
        let mut terminal_error: Option<String> = None;
        let mut done = false;

        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                tracing::debug!("plugin {id} setup: non-json line: {line}");
                continue;
            };
            match v.get("type").and_then(Value::as_str) {
                Some("progress") => {
                    let message = v
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Setting up…")
                        .to_string();
                    let fraction = v.get("fraction").and_then(Value::as_f64).map(|f| f as f32);
                    on_event(PluginEvent::Setup {
                        message: message.clone(),
                        fraction,
                    });
                    self.set_setup(id, SetupState::SettingUp { message, fraction })
                        .await;
                }
                Some("log") => {
                    let msg = v.get("message").and_then(|m| m.as_str()).unwrap_or("");
                    tracing::debug!("plugin {id} setup: {msg}");
                }
                Some("done") => done = true,
                Some("error") => {
                    terminal_error = Some(
                        v.get("message")
                            .and_then(Value::as_str)
                            .unwrap_or(GENERIC)
                            .to_string(),
                    );
                }
                _ => {}
            }
        }

        let status = child.wait().await;
        if let Some(message) = terminal_error {
            return Err(SetupFailure::Message(message));
        }
        match status {
            Ok(s) if s.success() || done => Ok(()),
            _ => Err(SetupFailure::Message(
                "The add-on's setup didn't finish. Please try again.".to_string(),
            )),
        }
    }

    /// Spawn the plugin's service on a free loopback port and wait until it's
    /// healthy. Mirrors the engine's start/health-poll lifecycle.
    async fn start_service(&self, p: &DiscoveredPlugin) -> Result<u16, String> {
        let id = &p.manifest.id;
        let py = p
            .manifest
            .python
            .as_ref()
            .ok_or_else(|| GENERIC.to_string())?;
        let service = py.service.as_deref().ok_or_else(|| GENERIC.to_string())?;

        let data_dir = self.data_root.join(id);
        let venv_py = venv_python(&self.data_root, id);
        let log = data_dir.join("service.log");
        let _ = std::fs::File::create(&log); // truncate per start
        let port = free_port().map_err(|e| {
            tracing::error!("plugin {id}: could not pick a port: {e}");
            GENERIC.to_string()
        })?;
        let logf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| {
                tracing::error!("plugin {id}: open service log: {e}");
                GENERIC.to_string()
            })?;
        let logf2 = logf.try_clone().map_err(|e| e.to_string())?;

        let child = Command::new(&venv_py)
            .arg(p.dir.join(service))
            .arg("--port")
            .arg(port.to_string())
            .arg("--data-dir")
            .arg(&data_dir)
            .current_dir(&p.dir)
            .env("PYTHONUNBUFFERED", "1")
            .env("OPENPAL_PLUGIN_DATA", &data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(logf))
            .stderr(Stdio::from(logf2))
            .kill_on_drop(true)
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(e) => {
                tracing::error!("plugin {id}: spawn service failed: {e}");
                // A missing/un-runnable interpreter means the venv went stale
                // (a Python upgrade, a half-deleted directory). Report setup as
                // not done so Add-ons offers to rebuild it, instead of leaving
                // a "ready" add-on that silently can't start.
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) {
                    self.set_setup(id, SetupState::NotSetup).await;
                    return Err(
                        "The add-on's Python environment is damaged. Open Add-ons and \
                                turn it on again to repair it."
                            .to_string(),
                    );
                }
                return Err("Couldn't start the add-on's background service.".to_string());
            }
        };
        tracing::info!(plugin = %id, port, "plugin service: starting");

        {
            let mut inner = self.inner.lock().await;
            if let Some(rt) = inner.runtime.get_mut(id) {
                rt.child = Some(child);
                rt.service = ServiceState::Starting;
            }
        }

        let health_url = format!("http://127.0.0.1:{port}{}", py.service_health_path);
        let deadline = Instant::now() + SERVICE_START_TIMEOUT;
        loop {
            // Did the child exit while starting?
            {
                let mut inner = self.inner.lock().await;
                match inner.runtime.get_mut(id).and_then(|rt| rt.child.as_mut()) {
                    Some(child) => {
                        if let Ok(Some(_)) = child.try_wait() {
                            if let Some(rt) = inner.runtime.get_mut(id) {
                                rt.child = None;
                                rt.service = ServiceState::Failed {
                                    message: "It stopped while starting.".to_string(),
                                };
                            }
                            drop(inner);
                            tracing::error!(
                                "plugin {id}: service exited during startup; see {}",
                                log.display()
                            );
                            return Err("The add-on's service stopped while starting. \
                                        Open Add-ons to try again."
                                .to_string());
                        }
                    }
                    None => return Err(GENERIC.to_string()),
                }
            }

            let healthy = matches!(
                self.client.get(&health_url).timeout(Duration::from_secs(3)).send().await,
                Ok(r) if r.status().is_success() || r.status().is_redirection()
            );
            if healthy {
                break;
            }
            if Instant::now() >= deadline {
                self.stop_service(id).await;
                self.set_service(
                    id,
                    ServiceState::Failed {
                        message: "It took too long to start.".to_string(),
                    },
                )
                .await;
                tracing::error!(
                    "plugin {id}: service health timed out; see {}",
                    log.display()
                );
                return Err(
                    "The add-on's service took too long to start. Open Add-ons to \
                            try again."
                        .to_string(),
                );
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }

        self.set_service(id, ServiceState::Running { port }).await;
        tracing::info!(plugin = %id, port, "plugin service: ready");
        Ok(port)
    }

    pub async fn stop_service(&self, id: &str) {
        let child = {
            let mut inner = self.inner.lock().await;
            inner.runtime.get_mut(id).and_then(|rt| rt.child.take())
        };
        if let Some(mut child) = child {
            if let Err(e) = child.kill().await {
                tracing::warn!("plugin {id}: stopping service failed (already gone?): {e}");
            }
            tracing::info!(plugin = %id, "plugin service: stopped");
        }
        let mut inner = self.inner.lock().await;
        if let Some(rt) = inner.runtime.get_mut(id) {
            if !matches!(rt.service, ServiceState::NotApplicable) {
                rt.service = ServiceState::Stopped;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Free functions
// ---------------------------------------------------------------------------

fn has_service(p: &DiscoveredPlugin) -> bool {
    p.manifest
        .python
        .as_ref()
        .and_then(|py| py.service.as_deref())
        .is_some()
}

fn has_chat(p: &DiscoveredPlugin) -> bool {
    p.manifest.capabilities.iter().any(|c| c == "chat")
        && p.manifest
            .python
            .as_ref()
            .and_then(|py| py.chat.as_deref())
            .is_some()
}

/// Whether the plugin advertises `capability` (e.g. "tts", "stt") and backs it
/// with a service the app can call over loopback HTTP (the Voice plugin).
fn provides(p: &DiscoveredPlugin, capability: &str) -> bool {
    p.manifest.capabilities.iter().any(|c| c == capability) && has_service(p)
}

fn venv_dir(data_root: &Path, id: &str) -> PathBuf {
    data_root.join(id).join("venv")
}

/// The interpreter inside a plugin's venv. The layout differs by platform:
/// `bin/python` on Unix, `Scripts/python.exe` on Windows (the hardcoded
/// `bin/python` this used to be is why plugin setup could never have worked on
/// Windows, whatever Python was installed).
fn venv_python(data_root: &Path, id: &str) -> PathBuf {
    let venv = venv_dir(data_root, id);
    #[cfg(windows)]
    {
        venv.join("Scripts").join("python.exe")
    }
    #[cfg(not(windows))]
    {
        venv.join("bin").join("python")
    }
}

/// Where a venv records what built it (see [`VenvId`]).
fn venv_marker(data_root: &Path, id: &str) -> PathBuf {
    data_root.join(id).join("venv.json")
}

/// Whether a venv can actually be used: its interpreter is there and runnable,
/// and it was built by the runtime we're using now.
///
/// This replaces a bare `exists()`, which was wrong in both directions: a
/// dangling symlink left by a Homebrew Python upgrade passes `exists()` only
/// until it doesn't, and a venv built from the *old* system Python kept looking
/// valid after we switched to the bundled runtime. Anything that fails these
/// checks is rebuilt by [`PluginManager::run_setup`] instead of failing later at
/// service start.
fn venv_is_usable(data_root: &Path, id: &str, runtime: &PythonToolchain) -> bool {
    let venv = venv_dir(data_root, id);
    let python = venv_python(data_root, id);
    // `is_file` follows symlinks, so a dangling one reads as absent.
    if !python.is_file() || !venv.join("pyvenv.cfg").is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(&python) {
            Ok(meta) if meta.permissions().mode() & 0o111 != 0 => {}
            _ => return false,
        }
    }
    match std::fs::read_to_string(venv_marker(data_root, id)) {
        Ok(raw) => {
            matches!(serde_json::from_str::<VenvId>(&raw), Ok(built) if built == runtime.venv_id())
        }
        Err(_) => false,
    }
}

/// A plugin is "set up" when its recorded setup version matches the manifest and
/// its venv is still usable on this machine (see [`venv_is_usable`]).
/// Python-less plugins need no setup.
fn is_set_up(
    records: &HashMap<String, PluginRecord>,
    data_root: &Path,
    p: &DiscoveredPlugin,
    runtime: &PythonToolchain,
) -> bool {
    if p.manifest.python.is_none() {
        return true;
    }
    let version_matches = records
        .get(&p.manifest.id)
        .and_then(|r| r.setup_version.as_deref())
        == Some(p.manifest.version.as_str());
    version_matches && venv_is_usable(data_root, &p.manifest.id, runtime)
}

fn progress(on_event: &mut (impl FnMut(PluginEvent) + Send), message: &str, fraction: Option<f32>) {
    on_event(PluginEvent::Setup {
        message: message.to_string(),
        fraction,
    });
}

/// How a setup run ended when it didn't succeed. Only [`DamagedVenv`] is worth
/// retrying — and only once, with a fresh venv.
enum SetupFailure {
    /// Nothing could be launched from the venv: its interpreter is missing or
    /// not executable, so a rebuild may fix it.
    DamagedVenv,
    /// Final, already user-safe.
    Message(String),
}

/// The message for a failed *venv creation* step. A rebuild can't help here
/// (that step is the rebuild), so every case is final.
fn venv_step_message(runtime: &PythonToolchain, error: &StepError) -> String {
    match (runtime, error) {
        // The system fallback: nothing to launch, or a `python3` that can't
        // make a venv (a Homebrew formula that went away, a stripped
        // `python3-venv`, macOS's Command Line Tools stub). All of them mean
        // "this machine has no usable Python 3".
        (PythonToolchain::System(_), _) => PYTHON_MISSING.to_string(),
        // Bundled uv: provisioning the pinned interpreter is the step that
        // needs the network. A spawn failure means the bundled binary itself
        // is gone, which is not the user's fault to fix.
        (PythonToolchain::Uv(_), StepError::Exit(_)) => PYTHON_PREPARE_FAILED.to_string(),
        (PythonToolchain::Uv(_), StepError::Spawn(_)) => RUNTIME_DAMAGED.to_string(),
    }
}

/// Pick the user-facing message for a failed `pip`/`uv pip install` from the
/// setup log. The old code blamed the internet unconditionally, which is wrong
/// for a Python install without `pip` and wrong for a package that simply has
/// no wheel for this computer (see `plugins/speech/requirements.txt`).
fn classify_install_failure(log: &str) -> &'static str {
    let text = log.to_ascii_lowercase();
    const MISSING_PIP: &[&str] = &[
        "no module named pip",
        "no module named ensurepip",
        "ensurepip is not available",
    ];
    const NETWORK: &[&str] = &[
        "temporary failure in name resolution",
        "could not resolve host",
        "name or service not known",
        "network is unreachable",
        "connection refused",
        "connection reset",
        "connection timed out",
        "read timed out",
        "failed to fetch",
        "failed to download",
        "certificate verify failed",
        "proxy",
    ];
    if MISSING_PIP.iter().any(|needle| text.contains(needle)) {
        PYTHON_NO_PIP
    } else if NETWORK.iter().any(|needle| text.contains(needle)) {
        PIP_NETWORK
    } else {
        PIP_OTHER
    }
}

/// The last `max` bytes of a log file, lossily decoded — enough to classify a
/// failure without loading a huge build log.
fn read_log_tail(path: &Path, max: usize) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(max);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// Append one line to a log, ignoring failures (a log is diagnostics, never a
/// reason for setup to fail).
fn append_log_line(path: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

fn discover(dirs: &[PathBuf]) -> Vec<DiscoveredPlugin> {
    let mut found: Vec<DiscoveredPlugin> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for base in dirs {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let manifest_path = dir.join("plugin.json");
            if !manifest_path.exists() {
                continue;
            }
            let raw = match std::fs::read_to_string(&manifest_path) {
                Ok(raw) => raw,
                Err(e) => {
                    tracing::warn!("could not read {}: {e}", manifest_path.display());
                    continue;
                }
            };
            match serde_json::from_str::<PluginManifest>(&raw) {
                Ok(manifest) => {
                    if seen.insert(manifest.id.clone()) {
                        found.push(DiscoveredPlugin { manifest, dir });
                    }
                }
                Err(e) => tracing::warn!("bad plugin.json in {}: {e}", dir.display()),
            }
        }
    }
    found.sort_by_key(|a| a.manifest.name.to_lowercase());
    found
}

/// Carry each renamed plugin's persisted record over to its new id (see
/// [`RENAMED_PLUGIN_IDS`]); a record already under the new id wins. Returns
/// whether anything changed, i.e. whether the records need saving.
fn migrate_renamed_ids(records: &mut HashMap<String, PluginRecord>) -> bool {
    let mut changed = false;
    for (old, new) in RENAMED_PLUGIN_IDS {
        if let Some(rec) = records.remove(*old) {
            records.entry((*new).to_string()).or_insert(rec);
            changed = true;
        }
    }
    changed
}

fn load_records(conn: &Connection) -> HashMap<String, PluginRecord> {
    conn.query_row(
        "SELECT json FROM plugin_records WHERE key = 'current'",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|s| serde_json::from_str(&s).ok())
    .unwrap_or_default()
}

fn save_records(conn: &Connection, records: &HashMap<String, PluginRecord>) {
    let Ok(json) = serde_json::to_string_pretty(records) else {
        return;
    };
    let _ = conn.execute(
        "INSERT INTO plugin_records (key, json) VALUES ('current', ?1)
         ON CONFLICT(key) DO UPDATE SET json = excluded.json",
        params![json],
    );
}

/// Every persisted enable/setup record, as the pretty JSON object (`id` →
/// `{enabled, setupVersion}`) a full data export writes to `plugins.json`
/// (`crate::export`), with how many records it holds.
pub fn export_records_json(conn: &Connection) -> Result<(String, usize), serde_json::Error> {
    let records = load_records(conn);
    Ok((serde_json::to_string_pretty(&records)?, records.len()))
}

/// How many plugins the persisted records say are turned on — what the
/// data export's Plugins checkbox reports it would carry.
pub fn enabled_record_count(conn: &Connection) -> usize {
    load_records(conn).values().filter(|r| r.enabled).count()
}

/// Merge a `plugins.json` written by [`export_records_json`] (on this device
/// or another) into the persisted records, returning how many it carried.
/// Each imported plugin takes the imported `enabled`; plugins absent from
/// it keep theirs. `setupVersion` always stays this device's own: it
/// describes a venv on *this* disk, so a plugin set up elsewhere but never
/// here still reads as not set up and offers setup when turned on. A running
/// [`PluginManager`] keeps its own copy of the records — follow this with
/// [`PluginManager::reload_records`].
pub fn import_records_json(conn: &Connection, json: &str) -> Result<usize, serde_json::Error> {
    let imported: HashMap<String, PluginRecord> = serde_json::from_str(json)?;
    let mut records = load_records(conn);
    for (id, rec) in &imported {
        records.entry(id.clone()).or_default().enabled = rec.enabled;
    }
    migrate_renamed_ids(&mut records);
    save_records(conn, &records);
    Ok(imported.len())
}

fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// See `crate::store::tests::test_conn`'s own doc comment for why
    /// `.keep()` is used here.
    fn test_conn() -> Arc<Mutex<Connection>> {
        let dir = tempfile::tempdir().unwrap().keep();
        Arc::new(Mutex::new(
            crate::app_db::open(
                &dir.join("app.sqlite"),
                Some(&crate::crypto::key::DataKey::from_bytes([0x42; 32])),
            )
            .unwrap()
            .0,
        ))
    }

    fn system_python(path: impl Into<PathBuf>) -> PythonToolchain {
        PythonToolchain::System(path.into())
    }

    fn uv_runtime(uv: impl Into<PathBuf>, data_root: &Path) -> PythonToolchain {
        PythonToolchain::Uv(UvRuntime {
            uv: uv.into(),
            python_install_dir: data_root.join(".python"),
            cache_dir: data_root.join(".cache"),
            stub_bin: None,
            mirror: None,
        })
    }

    /// The venv layout [`venv_is_usable`] accepts, with an interpreter that
    /// does whatever `body` says (a shell script, so tests stay offline-free).
    fn write_venv(data_root: &Path, id: &str, runtime: &PythonToolchain, body: &str) -> PathBuf {
        let venv = venv_dir(data_root, id);
        let python = venv_python(data_root, id);
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&python); // a dangling symlink would make `write` fail
        std::fs::write(&python, body).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = /fake\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(
            venv_marker(data_root, id),
            serde_json::to_string(&runtime.venv_id()).unwrap(),
        )
        .unwrap();
        python
    }

    /// Write an executable shell fixture (a stand-in for uv / python3).
    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// One plugin directory with a manifest plus an optional setup script.
    fn write_plugin(root: &Path, id: &str, manifest_python: &str, script: Option<&str>) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"1.0.0","capabilities":["tts"],
                    "python":{manifest_python}}}"#
            ),
        )
        .unwrap();
        if let Some(script) = script {
            std::fs::write(dir.join("setup.py"), script).unwrap();
        }
        std::fs::write(dir.join("requirements.txt"), "does-not-matter\n").unwrap();
    }

    #[test]
    fn venv_interpreter_follows_the_platform_layout() {
        let data = PathBuf::from("/data");
        let python = venv_python(&data, "speech");
        let name = python.file_name().unwrap().to_string_lossy().into_owned();
        #[cfg(windows)]
        {
            assert_eq!(name, "python.exe");
            assert!(
                python.ends_with("speech/Scripts/python.exe")
                    || python.ends_with("speech\\Scripts\\python.exe")
            );
        }
        #[cfg(unix)]
        {
            assert_eq!(name, "python");
            assert!(python.ends_with("speech/venv/bin/python"));
        }
    }

    /// The bug this guards: a venv that merely *exists* used to count as set
    /// up, so a dangling interpreter (a Python upgrade) or a venv from the old
    /// system interpreter was never rebuilt.
    #[test]
    fn venv_is_usable_requires_an_interpreter_and_a_matching_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let runtime = system_python("python3");

        assert!(!venv_is_usable(data, "p", &runtime), "no venv at all");

        let python = write_venv(data, "p", &runtime, "#!/bin/sh\nexit 0\n");
        assert!(venv_is_usable(data, "p", &runtime));

        // A venv built by a *different* runtime (the old system Python) must
        // read as stale, so it rebuilds from the bundled one.
        assert!(!venv_is_usable(data, "p", &uv_runtime("/uv", data)));

        // A dangling interpreter (or one without the execute bit) is stale.
        std::fs::remove_file(&python).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/nonexistent/python", &python).unwrap();
        #[cfg(windows)]
        std::fs::write(&python, "").unwrap();
        assert!(!venv_is_usable(data, "p", &runtime), "dangling interpreter");

        write_venv(data, "p", &runtime, "#!/bin/sh\nexit 0\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(
                !venv_is_usable(data, "p", &runtime),
                "an interpreter without +x cannot run"
            );
        }
    }

    /// Every pip failure used to be reported as a network problem. The three
    /// real shapes get three different, actionable messages.
    #[test]
    fn install_failures_are_classified_by_what_actually_failed() {
        assert_eq!(
            classify_install_failure("/venv/bin/python: No module named pip"),
            PYTHON_NO_PIP
        );
        assert_eq!(
            classify_install_failure(
                "error: Failed to fetch: DNS error: Temporary failure in name resolution"
            ),
            PIP_NETWORK
        );
        assert_eq!(
            classify_install_failure(
                "ERROR: Could not find a version that satisfies the requirement av==19.0.2"
            ),
            PIP_OTHER
        );
        assert_eq!(classify_install_failure(""), PIP_OTHER, "unknown output");
    }

    /// The end-to-end fast path with the bundled runtime: no system Python is
    /// involved at all, requirements install through uv, the setup script's
    /// NDJSON progress reaches the caller, and the venv is tagged with the
    /// runtime that built it.
    #[cfg(unix)]
    #[tokio::test]
    async fn setup_builds_the_venv_from_the_bundled_uv() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("plugin-data");
        let calls = tmp.path().join("uv-calls");

        // A stand-in uv: `python install`, `venv`, and `pip install` all
        // "succeed", recording what they were asked to do.
        let uv = tmp.path().join("bin/uv");
        write_script(
            &uv,
            &format!(
                r#"echo "$@" >> "{calls}"
if [ "$1" = "--no-config" ]; then shift; fi
case "$1" in
  venv)
    dir=""
    for arg in "$@"; do dir="$arg"; done
    mkdir -p "$dir/bin"
    printf '#!/bin/sh\ncat "$1"\n' > "$dir/bin/python"; chmod +x "$dir/bin/python"
    printf 'home = /fake\n' > "$dir/pyvenv.cfg"
    ;;
esac
exit 0
"#,
                calls = calls.display()
            ),
        );

        let plugins = tmp.path().join("plugins");
        write_plugin(
            &plugins,
            "speech",
            r#"{"requirements":"requirements.txt","setup":"setup.py"}"#,
            Some("{\"type\":\"progress\",\"message\":\"Downloading a voice\",\"fraction\":0.5}\n{\"type\":\"done\"}\n"),
        );

        let runtime = uv_runtime(&uv, &data);
        let manager =
            PluginManager::with_python(vec![plugins], data.clone(), test_conn(), runtime.clone());
        manager.set_experimental_features(true);

        let mut events: Vec<String> = Vec::new();
        manager
            .set_enabled("speech", true, |event| {
                if let PluginEvent::Setup { message, .. } = event {
                    events.push(message);
                }
            })
            .await
            .expect("setup succeeds with the bundled uv");

        let recorded = std::fs::read_to_string(&calls).unwrap();
        assert!(
            recorded.contains("python install --no-bin"),
            "uv must provision the pinned interpreter, got:\n{recorded}"
        );
        assert!(
            recorded.contains("venv --no-project --managed-python --python"),
            "uv must build the venv, got:\n{recorded}"
        );
        assert!(
            recorded.contains("pip install"),
            "uv must install the requirements, got:\n{recorded}"
        );
        assert!(
            events.iter().any(|m| m == "Downloading a voice"),
            "the plugin's own progress reaches the UI, got {events:?}"
        );

        let marker = std::fs::read_to_string(venv_marker(&data, "speech")).unwrap();
        assert!(
            marker.contains("\"provisioner\": \"uv\""),
            "the venv is tagged with its runtime, got {marker}"
        );
        assert!(
            venv_is_usable(&data, "speech", &runtime),
            "the venv uv built must read as usable"
        );
    }

    /// A venv whose interpreter vanished mid-setup is rebuilt once instead of
    /// hard-failing — the "stale venv" half of issue #100.
    #[cfg(unix)]
    #[tokio::test]
    async fn setup_rebuilds_a_venv_whose_interpreter_disappeared() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("plugin-data");
        let runtime = system_python("python3");

        // Looks usable (interpreter present, +x, right marker) but its shebang
        // points nowhere, so spawning it fails with ENOENT exactly like a venv
        // left behind by a removed Python install.
        write_venv(&data, "speech", &runtime, "#!/nonexistent/interpreter\n");

        // The stand-in python3 rebuilds a working venv when asked.
        let python = tmp.path().join("bin/python3");
        write_script(
            &python,
            r#"if [ "$1" = "-m" ] && [ "$2" = "venv" ]; then
  dir="$3"; mkdir -p "$dir/bin"
  printf '#!/bin/sh\nexit 0\n' > "$dir/bin/python"; chmod +x "$dir/bin/python"
  printf 'home = /fake\n' > "$dir/pyvenv.cfg"
fi
exit 0
"#,
        );
        let runtime = system_python(&python);

        let plugins = tmp.path().join("plugins");
        write_plugin(
            &plugins,
            "speech",
            r#"{"requirements":"requirements.txt"}"#,
            None,
        );

        let manager =
            PluginManager::with_python(vec![plugins], data.clone(), test_conn(), runtime.clone());
        manager.set_experimental_features(true);

        manager
            .set_enabled("speech", true, |_| {})
            .await
            .expect("the broken venv is rebuilt rather than reported as a failure");

        assert!(
            venv_is_usable(&data, "speech", &runtime),
            "the rebuilt venv must be usable"
        );
        let log = std::fs::read_to_string(data.join("speech/setup.log")).unwrap();
        assert!(
            log.contains("# python runtime:"),
            "the log names the runtime that ran setup, got:\n{log}"
        );
    }

    /// The repair is bounded: a venv that stays broken fails with a message
    /// that says so, after exactly one rebuild.
    #[cfg(unix)]
    #[tokio::test]
    async fn setup_repairs_once_then_reports_a_damaged_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("plugin-data");
        // A python3 that always builds the same broken venv.
        let python = tmp.path().join("bin/python3");
        let creations = tmp.path().join("creations");
        write_script(
            &python,
            &format!(
                r#"if [ "$1" = "-m" ] && [ "$2" = "venv" ]; then
  echo x >> "{creations}"
  dir="$3"; mkdir -p "$dir/bin"
  printf '#!/nonexistent/interpreter\n' > "$dir/bin/python"; chmod +x "$dir/bin/python"
  printf 'home = /fake\n' > "$dir/pyvenv.cfg"
fi
exit 0
"#,
                creations = creations.display()
            ),
        );
        let runtime = system_python(&python);

        let plugins = tmp.path().join("plugins");
        write_plugin(
            &plugins,
            "speech",
            r#"{"requirements":"requirements.txt"}"#,
            None,
        );

        let manager = PluginManager::with_python(vec![plugins], data, test_conn(), runtime);
        manager.set_experimental_features(true);

        let err = manager
            .set_enabled("speech", true, |_| {})
            .await
            .expect_err("a permanently broken venv must fail");
        assert_eq!(err, VENV_DAMAGED);
        let attempts = std::fs::read_to_string(&creations).unwrap_or_default();
        assert_eq!(
            attempts.lines().count(),
            2,
            "the venv is rebuilt exactly once, got {attempts:?}"
        );
    }

    /// No usable system Python at all: the message names the real fix and never
    /// mentions the internet (the reported bug's exact complaint).
    #[tokio::test]
    async fn setup_without_python_says_so_instead_of_blaming_the_network() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("plugin-data");
        let plugins = tmp.path().join("plugins");
        write_plugin(
            &plugins,
            "speech",
            r#"{"requirements":"requirements.txt"}"#,
            None,
        );

        let missing = tmp.path().join("does-not-exist/python3");
        let manager =
            PluginManager::with_python(vec![plugins], data, test_conn(), system_python(&missing));
        manager.set_experimental_features(true);

        let err = manager
            .set_enabled("speech", true, |_| {})
            .await
            .expect_err("no interpreter means no setup");
        assert_eq!(err, PYTHON_MISSING);
        assert!(!err.to_lowercase().contains("internet"));
    }

    /// The shipped web-search manifest must always deserialize into what the
    /// framework expects — this guards the Rust ↔ plugin.json contract.
    #[test]
    fn parses_the_web_search_manifest() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/web-search/plugin.json"
        );
        let raw = std::fs::read_to_string(path).expect("web-search plugin.json present");
        let m: PluginManifest = serde_json::from_str(&raw).expect("manifest parses");
        assert_eq!(m.id, "web-search");
        assert!(m.capabilities.iter().any(|c| c == "search"));
        let py = m.python.as_ref().expect("has a python runtime");
        // No `chat` handler: web search runs through the native Rust
        // `web_search`/`fetch_url` tools now, not a Python sidecar — this
        // plugin only still launches the local SearXNG service they query.
        assert_eq!(py.chat, None);
        assert_eq!(py.setup.as_deref(), Some("setup_plugin.py"));
        assert_eq!(py.service.as_deref(), Some("service.py"));
        assert_eq!(py.service_health_path, "/healthz");
        assert!(!m.core, "web-search is an add-on the user turns on");
        assert!(m.experimental);

        // The discovered, shipped plugin advertises a service but no chat.
        let p = DiscoveredPlugin {
            manifest: m,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!has_chat(&p));
        assert!(has_service(&p));
    }

    /// The shipped speech manifest must deserialize into a service-only plugin
    /// advertising the `tts` + `stt` capabilities (it has no chat handler).
    #[test]
    fn parses_the_speech_manifest() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/speech/plugin.json"
        );
        let raw = std::fs::read_to_string(path).expect("speech plugin.json present");
        let m: PluginManifest = serde_json::from_str(&raw).expect("manifest parses");
        assert_eq!(m.id, "speech");
        assert!(m.capabilities.iter().any(|c| c == "tts"));
        assert!(m.capabilities.iter().any(|c| c == "stt"));
        let py = m.python.as_ref().expect("has a python runtime");
        assert_eq!(py.service.as_deref(), Some("service.py"));
        assert_eq!(py.service_health_path, "/healthz");
        assert_eq!(py.chat.as_deref(), None);

        let p = DiscoveredPlugin {
            manifest: m,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!has_chat(&p), "speech is not a chat plugin");
        assert!(has_service(&p));
        assert!(provides(&p, "tts"));
        assert!(provides(&p, "stt"));
        assert!(!provides(&p, "chat"), "it doesn't advertise chat");
    }

    /// The shipped hf-browser manifest is python-less (see PLUGINS.md §8): a
    /// pure UI-capability flag with no setup/service/chat of its own.
    #[test]
    fn parses_the_hf_browser_manifest() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/hf-browser/plugin.json"
        );
        let raw = std::fs::read_to_string(path).expect("hf-browser plugin.json present");
        let m: PluginManifest = serde_json::from_str(&raw).expect("manifest parses");
        assert_eq!(m.id, "hf-browser");
        assert!(m.capabilities.iter().any(|c| c == "model-browser"));
        assert!(
            m.python.is_none(),
            "hf-browser is python-less — pure Rust + UI"
        );

        let p = DiscoveredPlugin {
            manifest: m,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!has_chat(&p));
        assert!(!has_service(&p));
        // provides() requires a service (§7); a python-less plugin never has
        // one — the UI must gate on capability + enabled directly (§8), not provides().
        assert!(!provides(&p, "model-browser"));
    }

    /// The shipped smart-model-router manifest is also python-less (see
    /// PLUGINS.md §8): a pure UI+Rust capability flag with no setup/service/
    /// chat of its own — same shape as hf-browser, but its capability also
    /// gates a backend decision (`commands::classify_message`) via
    /// `capability_enabled`, not just a UI reveal.
    #[test]
    fn parses_the_smart_model_router_manifest() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/smart-model-router/plugin.json"
        );
        let raw = std::fs::read_to_string(path).expect("smart-model-router plugin.json present");
        let m: PluginManifest = serde_json::from_str(&raw).expect("manifest parses");
        assert_eq!(m.id, "smart-model-router");
        assert!(m.capabilities.iter().any(|c| c == "smart-model-router"));
        assert!(
            m.python.is_none(),
            "smart-model-router is python-less — pure Rust + UI"
        );

        let p = DiscoveredPlugin {
            manifest: m,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!has_chat(&p));
        assert!(!has_service(&p));
        assert!(!provides(&p, "smart-model-router"));
    }

    /// The shipped remote-inference manifest is also python-less (see
    /// PLUGINS.md §8): a pure UI+Rust capability flag with no setup/service/
    /// chat of its own. Its capability gates a backend decision through
    /// `capability_enabled` — not just a UI reveal — like
    /// smart-model-router's: the remote-inference Settings section is
    /// revealed by the UI-side check, while `crates/app`'s
    /// `remote_inference_*` commands route `state.engine` to the paired
    /// device's engine. No network activity at all while the plugin is off.
    #[test]
    fn parses_the_remote_inference_manifest() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/remote-inference/plugin.json"
        );
        let raw = std::fs::read_to_string(path).expect("remote-inference plugin.json present");
        let m: PluginManifest = serde_json::from_str(&raw).expect("manifest parses");
        assert_eq!(m.id, "remote-inference");
        assert!(m.capabilities.iter().any(|c| c == "remote-inference"));
        assert!(
            m.python.is_none(),
            "remote-inference is python-less — pure Rust + UI"
        );

        let p = DiscoveredPlugin {
            manifest: m,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!has_chat(&p));
        assert!(!has_service(&p));
        assert!(!provides(&p, "remote-inference"));
    }

    #[test]
    fn provides_requires_capability_and_service() {
        // Advertises tts but has no service -> not consumable as a service cap.
        let no_service: PluginManifest =
            serde_json::from_str(r#"{"id":"x","name":"X","capabilities":["tts"]}"#).unwrap();
        let p = DiscoveredPlugin {
            manifest: no_service,
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(!provides(&p, "tts"));

        // Has a service but doesn't advertise the capability.
        let other: PluginManifest = serde_json::from_str(
            r#"{"id":"y","name":"Y","capabilities":["chat"],"python":{"service":"s.py"}}"#,
        )
        .unwrap();
        let p = DiscoveredPlugin {
            manifest: other,
            dir: PathBuf::from("/tmp/y"),
        };
        assert!(!provides(&p, "tts"));
        assert!(provides(&p, "chat"));
    }

    #[test]
    fn service_health_path_defaults_to_root() {
        let m: PluginManifest =
            serde_json::from_str(r#"{"id":"x","name":"X","python":{}}"#).unwrap();
        assert_eq!(m.python.unwrap().service_health_path, "/");
    }

    /// End-to-end proxy for what a real `npm run dev` session sees: point a
    /// real `PluginManager` at the repo's actual `plugins/` directory (the
    /// exact dev-mode fallback `resolve_plugin_dirs` uses,
    /// crates/app/src/state.rs:307) with no `plugins.json` yet, and confirm
    /// `list_plugins()` would show all five built-ins (hf-browser,
    /// smart-model-router, and remote-inference disabled-but-ready by default;
    /// speech and web-search disabled and not set up). Exercising
    /// this in-process stands in for a GUI check of the Plugins screen, as
    /// it looks once experimental features are on (every add-on shipped today
    /// is experimental, so the list is empty otherwise).
    #[tokio::test]
    async fn discovers_the_real_repo_plugins_including_hf_browser() {
        let repo_plugins_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"));
        let tmp = tempfile::tempdir().unwrap();
        let manager = PluginManager::new(
            vec![repo_plugins_dir],
            tmp.path().join("plugin-data"),
            test_conn(),
        );
        manager.set_experimental_features(true);
        let plugins = manager.list().await;
        let mut ids: Vec<&str> = plugins.iter().map(|p| p.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            [
                "hf-browser",
                "remote-inference",
                "smart-model-router",
                "speech",
                "web-search"
            ]
        );
        assert!(plugins.iter().all(|p| p.experimental));

        let web_search = plugins
            .iter()
            .find(|p| p.id == "web-search")
            .expect("web-search discovered");
        // Never enabled by default: nothing leaves the machine until the
        // user turns it on, which is also what installs its SearXNG.
        assert!(!web_search.enabled);
        assert!(
            matches!(web_search.setup, SetupState::NotSetup),
            "expected NotSetup, got {:?}",
            web_search.setup
        );

        let hf = plugins
            .iter()
            .find(|p| p.id == "hf-browser")
            .expect("hf-browser discovered");
        assert_eq!(hf.name, "Model Browser");
        assert!(hf.capabilities.iter().any(|c| c == "model-browser"));
        // Never enabled by default — the Browse entry stays hidden until the
        // user opts in from Add-ons (docs/design/HF_BROWSER.md design decision 1).
        assert!(!hf.enabled);
        // Python-less: "ready" immediately, no venv/setup ever runs, and the
        // service is permanently notApplicable — matches the UI gate in
        // ui/src/state/store.ts (modelBrowserAvailable checks capability +
        // enabled only, never service).
        assert!(
            matches!(hf.setup, SetupState::Ready),
            "expected Ready, got {:?}",
            hf.setup
        );
        assert!(
            matches!(hf.service, ServiceState::NotApplicable),
            "expected NotApplicable, got {:?}",
            hf.service
        );
        assert!(!hf.has_chat);

        let router = plugins
            .iter()
            .find(|p| p.id == "smart-model-router")
            .expect("smart-model-router discovered");
        assert_eq!(router.name, "Smart Model Router");
        assert!(router
            .capabilities
            .iter()
            .any(|c| c == "smart-model-router"));
        // Never enabled by default — multi-model auto-pick is opt-in.
        assert!(!router.enabled);
        assert!(
            matches!(router.setup, SetupState::Ready),
            "expected Ready, got {:?}",
            router.setup
        );
        assert!(
            matches!(router.service, ServiceState::NotApplicable),
            "expected NotApplicable, got {:?}",
            router.service
        );
        assert!(!router.has_chat);
    }

    /// `capability_enabled` is the backend-side analogue of
    /// `smartModelRouterAvailable`/`modelBrowserAvailable` in `store.ts` —
    /// capability + enabled only, no service/setup requirement, since a
    /// python-less plugin has neither.
    #[tokio::test]
    async fn capability_enabled_reflects_enable_state() {
        let repo_plugins_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"));
        let tmp = tempfile::tempdir().unwrap();
        let manager = PluginManager::new(
            vec![repo_plugins_dir],
            tmp.path().join("plugin-data"),
            test_conn(),
        );
        manager.set_experimental_features(true);

        assert!(!manager.capability_enabled("smart-model-router").await);

        manager
            .set_enabled("smart-model-router", true, |_| {})
            .await
            .expect("smart-model-router is python-less, enabling can't fail");
        assert!(manager.capability_enabled("smart-model-router").await);
        // Unrelated capability, still false.
        assert!(!manager.capability_enabled("model-browser").await);

        manager
            .set_enabled("smart-model-router", false, |_| {})
            .await
            .unwrap();
        assert!(!manager.capability_enabled("smart-model-router").await);
    }

    /// The "Experimental features" switch gates an experimental add-on:
    /// while it's off an enabled one is hidden from the Add-ons list, its
    /// capability reads as off, and it can't be enabled — but its persisted
    /// record is untouched, so turning the switch back on restores it as it
    /// was.
    #[tokio::test]
    async fn experimental_features_gate_experimental_plugins() {
        let repo_plugins_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"));
        let tmp = tempfile::tempdir().unwrap();
        let manager = PluginManager::new(
            vec![repo_plugins_dir],
            tmp.path().join("plugin-data"),
            test_conn(),
        );

        // Off by default: nothing listed, and enabling is refused.
        assert!(manager.list().await.is_empty());
        let mut failed = false;
        let refused = manager
            .set_enabled("hf-browser", true, |e| {
                failed |= matches!(e, PluginEvent::Failed { .. });
            })
            .await;
        assert!(refused.is_err());
        assert!(failed, "a refusal is also emitted as PluginEvent::Failed");

        manager.set_experimental_features(true);
        manager
            .set_enabled("hf-browser", true, |_| {})
            .await
            .expect("hf-browser is python-less, enabling can't fail");
        assert!(manager.capability_enabled("model-browser").await);

        manager.set_experimental_features(false);
        manager.stop_experimental_services().await;
        assert!(manager.list().await.is_empty());
        assert!(!manager.capability_enabled("model-browser").await);

        manager.set_experimental_features(true);
        assert!(manager.capability_enabled("model-browser").await);
        let hf = manager
            .list()
            .await
            .into_iter()
            .find(|p| p.id == "hf-browser")
            .expect("hf-browser listed again");
        assert!(hf.enabled, "the per-plugin choice survives");
    }

    /// Only plugins whose manifest says `"experimental": true` depend on the
    /// switch: an add-on without the flag stays listed and enableable while
    /// it's off, and a core plugin with it is on exactly while it's on.
    #[tokio::test]
    async fn only_plugins_marked_experimental_are_gated() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        for (id, manifest) in [
            (
                "stable",
                r#"{"id":"stable","name":"Stable","capabilities":["stablecap"]}"#,
            ),
            (
                "trialcore",
                r#"{"id":"trialcore","name":"Trial Core","capabilities":["trialcap"],
                    "core":true,"experimental":true}"#,
            ),
        ] {
            std::fs::create_dir_all(plugins.join(id)).unwrap();
            std::fs::write(plugins.join(id).join("plugin.json"), manifest).unwrap();
        }
        let manager =
            PluginManager::new(vec![plugins], tmp.path().join("plugin-data"), test_conn());

        let listed = manager.list().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "stable");
        assert!(!listed[0].experimental);
        manager
            .set_enabled("stable", true, |_| {})
            .await
            .expect("a non-experimental add-on is enableable with the switch off");
        assert!(manager.capability_enabled("stablecap").await);
        assert!(!manager.capability_enabled("trialcap").await);

        manager.set_experimental_features(true);
        assert!(manager.capability_enabled("trialcap").await);
        assert!(manager.capability_enabled("stablecap").await);

        manager.set_experimental_features(false);
        manager.stop_experimental_services().await;
        assert!(!manager.capability_enabled("trialcap").await);
        assert!(manager.capability_enabled("stablecap").await);
    }

    /// An add-on's service is only ever provided once the user enabled it
    /// and its setup finished: a disabled one is refused, and so is an
    /// enabled one still setting up (the Plugins screen's `set_enabled` owns
    /// that setup, so this never starts a second one next to it).
    #[tokio::test]
    async fn ensure_capability_service_needs_an_enabled_set_up_addon() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("plugins/addon");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"addon","name":"Addon","version":"0.1.0","capabilities":["cap"],
                "python":{"setup":"setup_plugin.py","service":"service.py"}}"#,
        )
        .unwrap();
        let manager = PluginManager::new(
            vec![tmp.path().join("plugins")],
            tmp.path().join("plugin-data"),
            test_conn(),
        );
        let off = manager.ensure_capability_service("cap", |_| {}).await;
        assert_eq!(off.unwrap_err(), "Turn this add-on on in Plugins first.");

        // Enabled, but its setup never finished (no setup version, no venv).
        let db = test_conn();
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO plugin_records (key, json) VALUES ('current', ?1)",
                params![r#"{"addon":{"enabled":true}}"#],
            )
            .unwrap();
        let manager = PluginManager::new(
            vec![tmp.path().join("plugins")],
            tmp.path().join("plugin-data"),
            db,
        );
        let mut events = 0;
        let setting_up = manager
            .ensure_capability_service("cap", |_| events += 1)
            .await;
        assert_eq!(
            setting_up.unwrap_err(),
            "This add-on is still setting up. Try again in a moment."
        );
        assert_eq!(events, 0, "no setup was started");
        assert!(matches!(
            manager.list().await[0].setup,
            SetupState::NotSetup
        ));
    }

    /// A data import from a device where the add-on was enabled and set up
    /// turns it on here, but — never set up on this device — it still
    /// offers setup rather than claiming to be ready, and a running manager
    /// sees the import without a restart.
    #[tokio::test]
    async fn an_imported_set_up_record_still_offers_setup_on_a_new_device() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("plugins/addon");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"addon","name":"Addon","version":"0.1.0","capabilities":["cap"],
                "python":{"setup":"setup_plugin.py","service":"service.py"}}"#,
        )
        .unwrap();
        let db = test_conn();
        let manager = PluginManager::new(
            vec![tmp.path().join("plugins")],
            tmp.path().join("plugin-data"),
            db.clone(),
        );
        assert!(!manager.list().await[0].enabled);

        let count = import_records_json(
            &db.lock().unwrap(),
            r#"{"addon":{"enabled":true,"setupVersion":"0.1.0"}}"#,
        )
        .unwrap();
        assert_eq!(count, 1);
        manager.reload_records().await;

        let addon = &manager.list().await[0];
        assert!(addon.enabled);
        assert!(matches!(addon.setup, SetupState::NotSetup));
        assert!(!manager.is_ready(&manager.plugins[0]).await);
        assert_eq!(
            manager
                .ensure_capability_service("cap", |_| {})
                .await
                .unwrap_err(),
            "This add-on is still setting up. Try again in a moment.",
            "never tries to start a service from a venv that isn't here"
        );
    }

    /// A user who had the plugin enabled under its old `model-router` id
    /// keeps it enabled as `smart-model-router`, and the carried-over record
    /// is persisted so the old key is gone from the database.
    #[tokio::test]
    async fn renamed_plugin_keeps_its_enabled_record() {
        let repo_plugins_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins"));
        let tmp = tempfile::tempdir().unwrap();
        let db = test_conn();
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO plugin_records (key, json) VALUES ('current', ?1)",
                params![r#"{"model-router":{"enabled":true}}"#],
            )
            .unwrap();

        let manager = PluginManager::new(
            vec![repo_plugins_dir],
            tmp.path().join("plugin-data"),
            db.clone(),
        );
        manager.set_experimental_features(true);

        assert!(manager.capability_enabled("smart-model-router").await);
        let saved = load_records(&db.lock().unwrap());
        assert!(!saved.contains_key("model-router"));
        assert!(saved["smart-model-router"].enabled);
    }

    /// A record already under the new id wins over a leftover old one.
    #[test]
    fn migrate_renamed_ids_keeps_an_existing_new_record() {
        let mut records = HashMap::new();
        records.insert(
            "model-router".to_string(),
            PluginRecord {
                enabled: true,
                setup_version: None,
            },
        );
        records.insert(
            "smart-model-router".to_string(),
            PluginRecord {
                enabled: false,
                setup_version: None,
            },
        );
        assert!(migrate_renamed_ids(&mut records));
        assert!(!records.contains_key("model-router"));
        assert!(!records["smart-model-router"].enabled);
        assert!(
            !migrate_renamed_ids(&mut records),
            "nothing left to carry over"
        );
    }

    /// A stale copy of a renamed plugin (e.g. dropped into `<data>/plugins/`
    /// by hand) is never discovered next to its successor.
    #[tokio::test]
    async fn stale_renamed_plugin_is_not_discovered() {
        let tmp = tempfile::tempdir().unwrap();
        let stale = tmp.path().join("plugins/model-router");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(
            stale.join("plugin.json"),
            r#"{"id":"model-router","name":"Model Router","capabilities":["model-router"]}"#,
        )
        .unwrap();

        let manager = PluginManager::new(
            vec![tmp.path().join("plugins")],
            tmp.path().join("plugin-data"),
            test_conn(),
        );
        manager.set_experimental_features(true);
        assert!(manager.list().await.is_empty());
    }

    /// The deleted `writing-tools` plugin's leftover `plugins.json` record
    /// (issue #177) is inert: discovery drives the list, so an upgraded
    /// install whose records still name it never sees it again and nothing
    /// errors when a capability check looks for it.
    #[tokio::test]
    async fn stale_writing_tools_record_is_inert() {
        let tmp = tempfile::tempdir().unwrap();
        let db = test_conn();
        import_records_json(
            &db.lock().unwrap(),
            r#"{"writing-tools":{"enabled":true,"setupVersion":"0.7.0"}}"#,
        )
        .unwrap();

        let manager = PluginManager::new(
            vec![tmp.path().join("plugins")],
            tmp.path().join("plugin-data"),
            db,
        );
        manager.set_experimental_features(true);

        assert!(manager.list().await.is_empty());
        assert!(!manager.capability_enabled("writing-tools").await);
    }

    /// A `"core": true` plugin is never shown as an
    /// Add-on and is treated as enabled unconditionally — even with a
    /// persisted record explicitly saying `enabled: false` (simulating a
    /// stale/irrelevant record; a core plugin has no Add-ons toggle to write
    /// one) — because there's no user-facing enable step for it to depend
    /// on. `is_set_up`/venv presence is faked here (a marker file, not a
    /// real venv) so this stays a fast unit test; the real
    /// setup-then-start flow (`ensure_capability_service`) needs a live Python
    /// subprocess and is exercised by `plugins/web-search/README.md`'s
    /// manual verification recipe instead.
    #[tokio::test]
    async fn core_plugin_is_hidden_and_always_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let plugin_dir = tmp.path().join("plugins/testcore");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("plugin.json"),
            r#"{"id":"testcore","name":"Test Core","version":"0.1.0",
                "capabilities":["testcap"],"core":true,
                "python":{"service":"service.py"}}"#,
        )
        .unwrap();

        let data_root = tmp.path().join("plugin-data");
        let runtime = system_python("python3");
        write_venv(&data_root, "testcore", &runtime, "#!/bin/sh\nexit 0\n");
        let db = test_conn();
        // Explicitly disabled in the persisted record — a core plugin must
        // ignore this, since nothing in the UI ever writes one for it.
        db.lock()
            .unwrap()
            .execute(
                "INSERT INTO plugin_records (key, json) VALUES ('current', ?1)",
                params![r#"{"testcore":{"enabled":false,"setupVersion":"0.1.0"}}"#],
            )
            .unwrap();

        let manager =
            PluginManager::with_python(vec![tmp.path().join("plugins")], data_root, db, runtime);

        assert!(
            manager.list().await.is_empty(),
            "a core plugin must not appear in the Add-ons list"
        );
        // Experimental features are off (the default) — this plugin isn't
        // marked experimental, so it doesn't depend on that switch.
        assert!(manager.capability_enabled("testcap").await);
        assert_eq!(
            manager.active_service_plugin("testcap").await.as_deref(),
            Some("testcore"),
            "a core plugin must be active regardless of its stored enabled flag"
        );
    }

    #[test]
    fn discover_reads_manifests_and_first_dir_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("builtin/web-search");
        let b = tmp.path().join("user/web-search");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            a.join("plugin.json"),
            r#"{"id":"web-search","name":"Built-in"}"#,
        )
        .unwrap();
        std::fs::write(
            b.join("plugin.json"),
            r#"{"id":"web-search","name":"User"}"#,
        )
        .unwrap();
        // A directory without a manifest is ignored.
        std::fs::create_dir_all(tmp.path().join("builtin/not-a-plugin")).unwrap();

        let found = discover(&[tmp.path().join("builtin"), tmp.path().join("user")]);
        assert_eq!(found.len(), 1, "the same id is not listed twice");
        assert_eq!(found[0].manifest.name, "Built-in", "earlier dir wins on id");
    }

    #[test]
    fn python_less_plugins_need_no_setup() {
        let records = HashMap::new();
        let p = DiscoveredPlugin {
            manifest: serde_json::from_str(r#"{"id":"x","name":"X"}"#).unwrap(),
            dir: PathBuf::from("/tmp/x"),
        };
        assert!(is_set_up(
            &records,
            &PathBuf::from("/tmp/data"),
            &p,
            &system_python("python3")
        ));
    }
}
