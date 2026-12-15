# The plugin Python runtime

**Status:** shipped in the fix for
[issue #100](https://github.com/myopenpal-ai/openpal/issues/100).
**Code:** `crates/core/src/plugin/python.rs` (runtime), `bundler/src/python_runtime.rs`
(staging), pins in `crates/core/data/python-runtime.json`.

## The problem

Plugin setup used to run `python3 -m venv …` and `<venv>/bin/python -m pip
install -r …`, i.e. it needed three things a beginner's machine may not have: a
`python3` on `PATH`, a working `pip`, and a reachable PyPI. When any of them was
missing the user was told *"Couldn't install the add-on's parts. Check your
internet connection and try again."* — which was both wrong and unactionable.
The concrete reported failure (`os error 2` while spawning `venv/bin/python`)
was a spawn failure: no interpreter existed at that path at all. Two latent bugs
sat next to it: `venv_python()` hardcoded the Unix layout (so setup could never
have worked on Windows), and a venv that *existed* counted as "set up" even if
its interpreter was a dangling symlink after a Homebrew upgrade.

## What we do now

Ship a pinned [`uv`](https://docs.astral.sh/uv/) inside the app and let it own
the interpreter:

1. On the first add-on setup that needs Python, `uv python install --no-bin
   3.12` installs a pinned [python-build-standalone][pbs] CPython into
   `<app-data>/plugin-data/.python` (hash-verified against the artifact digests
   uv embeds; pinning the uv release pins the interpreter build).
2. `uv venv --no-project --managed-python --python 3.12
   <app-data>/plugin-data/<id>/venv` builds the plugin venv from that copy.
3. `uv pip install --python <venv>/bin/python -r <plugin>/requirements.txt`
   installs the plugin's deps.

No system Python, no `PATH` lookup, no `~/.local` writes.

### Why this layout

Every desktop app that pip-installs plugin dependencies at runtime converged on
"writable environment in app data, provisioned by a bundled tool" — Datasette
Desktop, Open WebUI Desktop, ComfyUI Desktop, JupyterLab Desktop, Mu, Positron.
The alternatives and why they lose here:

| Option | Verdict |
| --- | --- |
| Keep using system `python3`, just fix the message | Doesn't meet the ticket: setup still fails on a machine without Python, and every venv dies with the next Homebrew upgrade |
| Freeze the plugins (PyInstaller / Nuitka / Briefcase / PyOxidizer) | A frozen app has no installer and no writable `site-packages`, which is the one thing this framework needs. PyOxidizer is abandoned (Anki left it in 2024) |
| Bundle a python-build-standalone **tree** in `Resources/` | Works but costs: every Mach-O in the tree needs pre-signing (Tauri signs `externalBin` and `frameworks`, **not** `bundle.resources`), the hardened interpreter then needs `com.apple.security.cs.disable-library-validation` to load ad-hoc wheel extensions, and `pyvenv.cfg`'s `home` points into the bundle so any rename / `~/Applications` / App Translocation dangles every venv (Datasette's `datasette-app#89`) |
| Ship a PBS archive as a `file://` mirror too | The offline upgrade path (below), not the default: +25–27 MB per arch, and notarization of a nested archive is unproven here |

Bundling *only* `uv` keeps our signing surface at one extra Mach-O (inside-out
signed by `bundler/src/signing.rs` next to `llama-server`) and leaves the
interpreter ad-hoc-signed in app data, where it can load wheels installed at
runtime with no entitlement. It also survives an app update or a move.

### Pins

`crates/core/data/python-runtime.json`:

```json
{ "python": "3.12", "uv": "0.13.5" }
```

One file, two readers: the app embeds it (`include_str!`) and asks uv for that
interpreter, and `bundler fetch-python-runtime` downloads that uv release.
A bundler test asserts a staged runtime never disagrees with it.

`python` is a **minor** pin, not a patch: pinning the uv release already pins
the exact build uv installs, and we never run `uv python upgrade`, so nothing
moves under a built venv. The uv release is deliberately not the newest at
staging time (release cool-off, per the repo's supply-chain posture).

CPython **3.12** specifically, because the Voice plugin's hard dependencies
need wheels for it on every target: `av` ships `cp312-abi3` (works on 3.12–3.14)
and `ctranslate2` ships exact-match `cp312` wheels, while `av` has no `cp313`
wheel at all. Verified by installing `plugins/speech/requirements.txt` into a
provisioned venv (23 packages, wheel-only, ~10 s warm).

## Lifecycle and repair

A venv is tagged by a `venv.json` next to it:

```json
{ "provisioner": "uv", "uv": "0.13.5", "python": "3.12" }
```

`venv_is_usable` requires the interpreter to exist, be executable, have a
`pyvenv.cfg`, **and** match that tag. So bumping either pin, or switching from
a dev machine's system Python to the bundled runtime, makes the venv read as
stale and it is rebuilt on the next enable — silently, as part of setup.

If a step that *uses* the venv cannot spawn its interpreter (the exact `os error
2` from the ticket), setup wipes the venv and runs once more from scratch. A
second failure reports "OpenPal couldn't set up this add-on's Python
environment", and the service-start path does the same check so a venv that
rots later surfaces as "turn it on again to repair it" rather than a silent
failure.

### Failure messages

| Cause | Message |
| --- | --- |
| Bundled runtime couldn't install its interpreter (no network, TLS) | "Couldn't prepare the add-on's Python. Check your internet connection…" |
| `pip`/`uv pip` hit the network | "Couldn't install the add-on's parts. Check your internet connection…" |
| No wheel for this computer / build failure | "…if it keeps happening, this add-on may not work on this computer." |
| Python shipped without `pip` | "Reinstall Python 3 (with pip)…" |
| No usable interpreter (dev/system fallback only) | "OpenPal needs Python 3… Install Python 3 from python.org" |

`OPENPAL_PYTHON` still overrides everything, but it is a **dev escape hatch**:
it appears in the setup log and `docs/TESTING.md`, never in a user-facing
sentence (beginner-first, `ARCHITECTURE.md`).

## Isolation

Every uv invocation goes through one function (`UvRuntime::command`) that:

- passes `--no-config`, so a user's `uv.toml` can't reshape our installs;
- starts from an **empty** environment and passes only identity, locale,
  proxy/TLS and Windows essentials — flags cannot disable `UV_*` variables, and
  they outrank config files;
- points `UV_PYTHON_INSTALL_DIR`, `UV_CACHE_DIR`, `UV_TOOL_*` and
  `UV_PYTHON_BIN_DIR` inside the app's own data dir, so nothing lands in
  `~/.local/share/uv` or on the user's `PATH` (`--no-bin`);
- keeps a minimal `PATH` (plus a macOS `install_name_tool` stub — see below).

### The macOS `install_name_tool` trap

`uv python install` runs `install_name_tool` on the interpreter it unpacks. On a
Mac without the Command Line Tools that opens a **modal** "install the developer
tools" dialog and blocks setup forever — the exact class of beginner-machine
failure this ticket is about. `fetch-python-runtime` therefore stages a no-op
`stub-bin/install_name_tool` next to uv and the app puts that directory first on
uv's `PATH`. Measured: the interpreter still runs and imports native wheels
(`numpy`, `ctypes`, `sqlite3`), because uv only rewrites the dylib id of a
library PBS already builds relocatable.

## Packaging

- `bundler fetch-python-runtime` (run by `bundler build`, which now refuses to
  build without it) downloads the pinned uv for the target, verifies the
  published `.sha256`, stages `crates/app/resources/python-runtime/` and writes
  `python-runtime.json` (version, target, asset, digest, interpreter pin).
- `tauri.conf.json` ships that directory as `Resources/python-runtime/`.
- `bundler sign` signs the `uv` binary inside-out, before the bundle.
- Portable builds don't ship plugins at all (`PORTABLE.md`), so they don't ship
  this either.

## Deliberately not done here

- **A wheelhouse for offline setup.** `uv pip install` still reaches PyPI for
  the add-on's own deps (the Voice *models* were already downloaded by
  `setup_plugin.py`, unchanged). Shipping `plugins/<id>/wheels/<target>/` plus
  `--find-links --no-index` would make setup fully offline for ~60–100 MB per
  architecture. Worth its own ticket, not this bug fix.
- **An interpreter mirror.** `UvRuntime.mirror` is already plumbed to
  `uv python install --mirror file://…`, so shipping the PBS archive beside the
  app is a bundler change and one config line, if offline first-run ever
  becomes a requirement.
- **Wheel-only installs.** `requirements.txt` asks for wheels (see
  `plugins/speech/requirements.txt`), but we don't pass `--no-build`: that would
  turn a dependency that builds from source today into a setup failure. It's a
  one-line change once every plugin's deps are confirmed wheel-only.

## Verifying

```sh
cargo run -p openpal-bundler -- fetch-python-runtime
cargo test -p openpal-core --test python_runtime_e2e -- --ignored --nocapture
cargo test -p openpal-core --lib plugin::
```

Then, in the real app (`/verify`): Settings → Advanced → Experimental features
on, delete `<app-data>/plugin-data/speech/venv`, turn Voice on, and watch setup
finish with no Python on `PATH` (`OPENPAL_PYTHON` unset).

[pbs]: https://github.com/astral-sh/python-build-standalone
