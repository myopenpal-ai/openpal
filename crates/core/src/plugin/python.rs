//! The Python runtime a plugin's venv is built from (issue #100).
//!
//! Setup used to shell out to `python3` from `PATH`, so an add-on could not be
//! set up on a machine without a healthy Python 3 at all, and a Homebrew/Python
//! upgrade left every venv pointing at a deleted interpreter. A plugin's
//! interpreter now comes from a **bundled, pinned [`uv`]**: on the first setup
//! that needs it, uv installs a pinned python-build-standalone CPython into app
//! data and builds the plugin venv from that copy. Nothing here reads the
//! host's `PATH`, and nothing Python-related is ever written inside the signed
//! bundle — which is what keeps macOS signing/notarization exactly as it is
//! (see `docs/design/PYTHON_RUNTIME.md`).
//!
//! [`PythonToolchain::from_env`] resolves, in order:
//! 1. `OPENPAL_PYTHON` — a dev escape hatch, never mentioned to users;
//! 2. the bundled uv, when the app has one staged (`bundler fetch-python-runtime`);
//! 3. `python3` from `PATH` — dev checkouts and CI, where `resources/` isn't
//!    staged. That path fails with an actionable message rather than the old
//!    misleading "check your internet connection".
//!
//! [`uv`]: https://docs.astral.sh/uv/
//!
//! The pins live in `crates/core/data/python-runtime.json` — one reviewable
//! file the bundler reads to know which uv release to stage, so the two can
//! never drift.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

/// Pinned runtime versions: the uv release that provisions the interpreter,
/// and the CPython minor it installs. Pinning the *uv release* is also what
/// pins the interpreter build, because uv embeds the python-build-standalone
/// artifact URLs and SHA-256 digests for the Python versions it knows.
#[derive(Debug, Clone, Deserialize)]
pub struct Pins {
    /// CPython minor, e.g. `"3.12"`. A minor pin (not a patch) keeps the file
    /// independent of uv's embedded build metadata; we never run
    /// `uv python upgrade`, so nothing moves under a built venv.
    pub python: String,
    /// uv release tag, e.g. `"0.13.5"`.
    pub uv: String,
}

static PINS_JSON: &str = include_str!("../../data/python-runtime.json");

/// The pinned versions ([`Pins`]), parsed once.
pub fn pins() -> &'static Pins {
    static PINS: LazyLock<Pins> = LazyLock::new(|| {
        serde_json::from_str(PINS_JSON)
            .expect("crates/core/data/python-runtime.json must be valid JSON with `python` + `uv`")
    });
    &PINS
}

/// Environment variable that overrides everything: a specific interpreter to
/// build plugin venvs from. Documented as a dev escape hatch only — the UI
/// never mentions it (see `plugins/PLUGINS.md` §3).
pub const OPENPAL_PYTHON: &str = "OPENPAL_PYTHON";

/// A setup step that failed, kept typed so callers can tell "the program isn't
/// there" (a missing or broken interpreter — a rebuild can fix it) from "it ran
/// and said no" (network, an incompatible wheel, a plugin-authored message).
#[derive(Debug)]
pub enum StepError {
    /// The program could not be launched at all (ENOENT, EACCES, …).
    Spawn(io::Error),
    /// It ran and exited unsuccessfully; its output is in the setup log.
    Exit(ExitStatus),
}

impl StepError {
    /// Whether nothing actually ran — the shape a wiped/partial venv produces,
    /// which is worth one automatic rebuild.
    pub fn is_spawn(&self) -> bool {
        matches!(self, StepError::Spawn(_))
    }

    /// One line for the log (never shown to the user as-is).
    pub fn detail(&self) -> String {
        match self {
            StepError::Spawn(e) => format!("could not start it: {e}"),
            StepError::Exit(s) => format!("exited with {s}"),
        }
    }
}

/// Where a plugin venv's interpreter comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PythonToolchain {
    /// Production: the bundled uv provisions a pinned interpreter into app data
    /// and builds every venv from it.
    Uv(UvRuntime),
    /// Dev/CI fallback: an interpreter that already exists on this machine.
    System(PathBuf),
}

/// The bundled-uv configuration: where uv lives, and where it may write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UvRuntime {
    /// The staged `uv` binary (inside the app's resources, or a dev tree).
    pub uv: PathBuf,
    /// `UV_PYTHON_INSTALL_DIR` — `<app-data>/plugin-data/.python`, so the
    /// interpreter lives next to the venvs it serves and never in the bundle
    /// (a bundle-path move would otherwise dangle every venv).
    pub python_install_dir: PathBuf,
    /// `UV_CACHE_DIR` — the app's own download cache, never the user's uv one.
    pub cache_dir: PathBuf,
    /// macOS only: a directory holding a no-op `install_name_tool`, put first on
    /// uv's `PATH`. uv calls it while unpacking the interpreter; without the
    /// stub macOS may pop the "install the command line developer tools"
    /// dialog on a machine that has none (measured: the interpreter still runs
    /// and imports native wheels with the stub, see `bundler/src/python_runtime.rs`).
    pub stub_bin: Option<PathBuf>,
    /// A `file://` mirror of python-build-standalone archives. `None` today (uv
    /// downloads the pinned build from its own metadata); wiring an offline
    /// mirror is a config change, not a refactor.
    pub mirror: Option<PathBuf>,
}

/// What a venv was built from, written to `<data>/<id>/venv.json` after a
/// successful build. [`super::venv_is_usable`] requires it to match the current
/// runtime, so bumping a pin — or moving from system Python to the bundled
/// runtime — makes every stale venv rebuild itself automatically instead of
/// failing later at service start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VenvId {
    /// `"uv"` or `"system"`.
    pub provisioner: String,
    /// Pinned uv release; empty for a system interpreter.
    #[serde(default)]
    pub uv: String,
    /// Pinned CPython minor; empty for a system interpreter.
    #[serde(default)]
    pub python: String,
}

impl PythonToolchain {
    /// Resolve the runtime: `OPENPAL_PYTHON`, else the bundled uv (when the app
    /// has one staged), else `python3` from `PATH`.
    pub fn from_env(uv: Option<UvRuntime>) -> Self {
        if let Some(raw) = std::env::var_os(OPENPAL_PYTHON) {
            let python = PathBuf::from(raw);
            if python.is_file() {
                tracing::info!(
                    python = %python.display(),
                    "{OPENPAL_PYTHON} overrides the plugin Python runtime"
                );
                return Self::System(python);
            }
            tracing::warn!(
                "{OPENPAL_PYTHON} is set but {} is not a file — ignoring it",
                python.display()
            );
        }
        match uv {
            Some(uv) => Self::Uv(uv),
            None => Self::System(PathBuf::from("python3")),
        }
    }

    /// What a venv built by this runtime is tagged with (see [`VenvId`]).
    pub fn venv_id(&self) -> VenvId {
        match self {
            Self::Uv(_) => VenvId {
                provisioner: "uv".to_string(),
                uv: pins().uv.clone(),
                python: pins().python.clone(),
            },
            Self::System(_) => VenvId {
                provisioner: "system".to_string(),
                uv: String::new(),
                python: String::new(),
            },
        }
    }

    /// One line describing this runtime, for the setup log.
    pub fn describe(&self) -> String {
        match self {
            Self::Uv(uv) => format!(
                "bundled uv {} ({}) installing CPython {}",
                pins().uv,
                uv.uv.display(),
                pins().python
            ),
            Self::System(python) => format!("system interpreter {}", python.display()),
        }
    }

    /// Create a venv at `venv`, replacing anything already there.
    pub async fn create_venv(&self, venv: &Path, log: &Path) -> Result<(), StepError> {
        match self {
            Self::Uv(uv) => {
                uv.ensure_interpreter(log).await?;
                clear_dir(venv);
                let mut cmd = uv.command();
                cmd.args(["venv", "--no-project", "--managed-python"])
                    .arg("--python")
                    .arg(&pins().python)
                    .arg(venv);
                run_logged(&mut cmd, log).await
            }
            Self::System(python) => {
                clear_dir(venv);
                let mut cmd = Command::new(python);
                cmd.args(["-m", "venv"]).arg(venv);
                run_logged(&mut cmd, log).await
            }
        }
    }

    /// Install a plugin's `requirements.txt` into its venv.
    pub async fn install_requirements(
        &self,
        venv_python: &Path,
        requirements: &Path,
        log: &Path,
    ) -> Result<(), StepError> {
        let mut cmd = match self {
            Self::Uv(uv) => {
                let mut cmd = uv.command();
                cmd.args(["pip", "install"])
                    .arg("--python")
                    .arg(venv_python);
                cmd
            }
            Self::System(_) => {
                let mut cmd = Command::new(venv_python);
                cmd.args(["-m", "pip", "install"]);
                cmd
            }
        };
        cmd.arg("-r").arg(requirements);
        run_logged(&mut cmd, log).await
    }
}

impl UvRuntime {
    /// Every uv invocation goes through here. It scrubs the child environment
    /// (an inherited `UV_*`/`PYTHON*`/`VIRTUAL_ENV` outranks every flag), drops
    /// the user's uv config, and points every uv directory inside the app's own
    /// tree so nothing lands in `~/.local/share` or on the user's `PATH`.
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.uv);
        cmd.arg("--no-config");
        cmd.env_clear();
        for key in PASS_THROUGH {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("UV_PYTHON_INSTALL_DIR", &self.python_install_dir)
            .env("UV_CACHE_DIR", &self.cache_dir)
            .env("UV_PYTHON_BIN_DIR", self.python_install_dir.join("bin"))
            .env("UV_TOOL_DIR", self.python_install_dir.join("tools"))
            .env("UV_TOOL_BIN_DIR", self.python_install_dir.join("tools-bin"))
            .env("UV_MANAGED_PYTHON", "1")
            .env("UV_NO_PROGRESS", "1")
            .env("NO_COLOR", "1")
            .env("PYTHONNOUSERSITE", "1")
            .env("PATH", self.search_path());
        cmd
    }

    /// uv's `PATH`: the macOS stub directory (when present) first, then the
    /// system essentials. Deliberately tiny so a shadowing conda/Homebrew
    /// toolchain can't leak in.
    fn search_path(&self) -> OsString {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(stub) = &self.stub_bin {
            dirs.push(stub.clone());
        }
        #[cfg(windows)]
        {
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
            dirs.push(PathBuf::from(root).join("System32"));
        }
        #[cfg(not(windows))]
        {
            for dir in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
                dirs.push(PathBuf::from(dir));
            }
        }
        std::env::join_paths(dirs).unwrap_or_else(|_| OsString::from("/usr/bin:/bin"))
    }

    /// Make sure the pinned interpreter is installed (`uv python install` is a
    /// ~0.1 s no-op once it is, and verifies the install every time).
    async fn ensure_interpreter(&self, log: &Path) -> Result<(), StepError> {
        let mut cmd = self.command();
        cmd.args(["python", "install", "--no-bin"]);
        if let Some(mirror) = &self.mirror {
            cmd.arg("--mirror").arg(mirror);
        }
        cmd.arg(&pins().python);
        run_logged(&mut cmd, log).await
    }
}

/// Variables a spawned uv may inherit. Everything else is dropped: uv's
/// configuration flags cannot disable `UV_*` environment variables (they
/// outrank config files), and an inherited `PYTHONHOME`/`VIRTUAL_ENV`/
/// `CONDA_*` would point the install at someone else's interpreter.
const PASS_THROUGH: &[&str] = &[
    // Identity and temp space.
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    // Locale.
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    // Windows needs these for side-by-side assemblies and user dirs.
    "SystemRoot",
    "SystemDrive",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "TEMP",
    "TMP",
    "PATHEXT",
    // Network: honour the user's proxy/TLS setup instead of failing behind it.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Remove `dir` and everything in it, ignoring "wasn't there".
fn clear_dir(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => tracing::warn!("could not clear {}: {e}", dir.display()),
    }
}

/// Run `cmd` to completion with its output appended to `log`, after recording
/// the command line itself (the fastest way to debug a failed setup).
async fn run_logged(cmd: &mut Command, log: &Path) -> Result<(), StepError> {
    use std::process::Stdio;
    append_command_line(cmd, log);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(StepError::Spawn)?;
    let err = out.try_clone().map_err(StepError::Spawn)?;
    let status = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .kill_on_drop(true)
        .status()
        .await
        .map_err(StepError::Spawn)?;
    if status.success() {
        Ok(())
    } else {
        Err(StepError::Exit(status))
    }
}

/// Append `$ <program> <args…>` to the log so `setup.log` explains itself.
fn append_command_line(cmd: &Command, log: &Path) {
    use std::io::Write;
    let std_cmd = cmd.as_std();
    let mut line = format!("$ {}", std_cmd.get_program().to_string_lossy());
    for arg in std_cmd.get_args() {
        line.push(' ');
        line.push_str(&arg.to_string_lossy());
    }
    line.push('\n');
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_parse_and_are_non_empty() {
        let pins = pins();
        assert!(!pins.python.is_empty(), "python pin must be set");
        assert!(!pins.uv.is_empty(), "uv pin must be set");
        assert!(
            pins.python.split('.').count() >= 2,
            "python pin should be a minor version like 3.12, got {:?}",
            pins.python
        );
    }

    /// The venv marker is what makes a pin bump rebuild stale venvs, so a
    /// system-vs-bundled switch must never look like a match either.
    #[test]
    fn venv_ids_distinguish_the_bundled_runtime_from_system_python() {
        let uv = PythonToolchain::Uv(UvRuntime {
            uv: PathBuf::from("/app/uv"),
            python_install_dir: PathBuf::from("/data/.python"),
            cache_dir: PathBuf::from("/data/cache"),
            stub_bin: None,
            mirror: None,
        });
        let system = PythonToolchain::System(PathBuf::from("/usr/bin/python3"));

        let uv_id = uv.venv_id();
        assert_eq!(uv_id.provisioner, "uv");
        assert_eq!(uv_id.uv, pins().uv);
        assert_eq!(uv_id.python, pins().python);
        assert_ne!(uv_id, system.venv_id());
    }

    #[test]
    fn step_error_reports_whether_anything_ran() {
        let spawn = StepError::Spawn(io::Error::from(io::ErrorKind::NotFound));
        assert!(spawn.is_spawn());
        assert!(spawn.detail().contains("could not start it"));
    }
}
