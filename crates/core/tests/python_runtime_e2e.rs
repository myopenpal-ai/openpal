//! End-to-end check of the real plugin Python runtime: the pinned `uv`
//! staged by `bundler fetch-python-runtime` provisions its own interpreter,
//! builds a plugin venv from it, and that interpreter runs native modules —
//! with no system Python involved.
//!
//! Ignored by default (it downloads ~24 MB of interpreter on a cold cache);
//! run explicitly with:
//!
//! ```sh
//! cargo run -p openpal-bundler -- fetch-python-runtime   # once per checkout
//! cargo test -p openpal-core --test python_runtime_e2e -- --ignored --nocapture
//! ```
//!
//! This is the half the unit tests can't cover (they use shell stand-ins for
//! uv). In particular it proves the macOS `install_name_tool` stub the bundler
//! stages leaves a *working* interpreter — the failure it prevents is a
//! blocking "install the command line developer tools" dialog on a Mac without
//! them, which no CI job can reproduce.

use std::path::PathBuf;
use std::process::Command;

use openpal_core::plugin::{PythonToolchain, UvRuntime};

fn staged_uv() -> PathBuf {
    let uv = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../app/resources/python-runtime")
        .join(if cfg!(windows) { "uv.exe" } else { "uv" });
    assert!(
        uv.exists(),
        "the plugin Python runtime isn't staged — run: cargo run -p openpal-bundler -- \
         fetch-python-runtime"
    );
    uv
}

#[tokio::test]
#[ignore]
async fn provisioned_interpreter_builds_a_working_venv() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let runtime_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../app/resources/python-runtime");
    let stub_bin = runtime_dir.join("stub-bin");
    let runtime = PythonToolchain::Uv(UvRuntime {
        uv: staged_uv(),
        python_install_dir: data.join(".python"),
        cache_dir: data.join("cache"),
        stub_bin: stub_bin.is_dir().then_some(stub_bin),
        mirror: None,
    });

    let log = data.join("setup.log");
    let venv = data.join("venv");
    runtime
        .create_venv(&venv, &log)
        .await
        .unwrap_or_else(|e| panic!("venv creation failed ({}): {e:?}", e.detail()));

    let python = venv.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    });
    assert!(python.is_file(), "{} was not created", python.display());

    // The interpreter must be ours (the pinned minor), not the host's.
    let out = Command::new(&python)
        .arg("-c")
        .arg("import sys, ctypes, sqlite3; print('%d.%d' % sys.version_info[:2])")
        .output()
        .expect("the venv interpreter must run");
    assert!(
        out.status.success(),
        "native modules must import (stderr: {})",
        String::from_utf8_lossy(&out.stderr)
    );
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(
        version.starts_with("3.12"),
        "expected the pinned interpreter, got {version}"
    );

    // `pyvenv.cfg` must point into app data, never into the app bundle — that
    // is what keeps a venv alive across app moves and updates.
    let cfg = std::fs::read_to_string(venv.join("pyvenv.cfg")).unwrap();
    assert!(
        cfg.contains(&data.display().to_string()),
        "the venv must be built from the app-data interpreter, got:\n{cfg}"
    );

    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(
        log_text.contains("python install"),
        "the setup log should record the uv commands, got:\n{log_text}"
    );
}

/// The whole add-on path through the real `PluginManager`: enable a plugin
/// whose setup script needs an importable third-party-free environment, and
/// confirm it is driven by the provisioned interpreter rather than the host's.
#[tokio::test]
#[ignore]
async fn addon_setup_runs_on_the_provisioned_interpreter() {
    use openpal_core::plugin::PluginManager;
    use std::sync::{Arc, Mutex};

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let plugin_dir = data.join("plugins/e2e");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("plugin.json"),
        r#"{"id":"e2e","name":"E2E","version":"1.0.0","experimental":true,
            "python":{"setup":"setup.py"}}"#,
    )
    .unwrap();
    // Fails unless it runs on an interpreter we built (no system Python has a
    // reason to expose this; the venv path is what makes it true).
    std::fs::write(
        plugin_dir.join("setup.py"),
        r#"
import json, os, sys
venv = os.path.dirname(os.path.dirname(sys.executable))
assert os.path.basename(venv) == "venv", sys.executable
print(json.dumps({"type": "progress", "message": "ran on " + sys.version.split()[0]}), flush=True)
print(json.dumps({"type": "done"}), flush=True)
"#,
    )
    .unwrap();

    let runtime_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../app/resources/python-runtime");
    let stub_bin = runtime_dir.join("stub-bin");
    let toolchain = PythonToolchain::Uv(UvRuntime {
        uv: staged_uv(),
        python_install_dir: data.join("plugin-data/.python"),
        cache_dir: data.join("uv-cache"),
        stub_bin: stub_bin.is_dir().then_some(stub_bin),
        mirror: None,
    });

    let (conn, _encrypted, _version) = openpal_core::app_db::open(
        &data.join("app.sqlite"),
        Some(&openpal_core::crypto::key::DataKey::from_bytes([0x42; 32])),
    )
    .unwrap();
    let db = Arc::new(Mutex::new(conn));

    let manager = PluginManager::with_python(
        vec![data.join("plugins")],
        data.join("plugin-data"),
        db,
        toolchain,
    );
    manager.set_experimental_features(true);

    let mut messages: Vec<String> = Vec::new();
    manager
        .set_enabled("e2e", true, |event| {
            if let openpal_core::plugin::PluginEvent::Setup { message, .. } = event {
                messages.push(message);
            }
        })
        .await
        .expect("add-on setup succeeds with no system Python involved");

    assert!(
        messages.iter().any(|m| m.starts_with("ran on 3.12")),
        "the setup script must run on the pinned interpreter, got {messages:?}"
    );
    assert!(matches!(
        manager.list().await[0].setup,
        openpal_core::plugin::SetupState::Ready
    ));
}
