# Changelog

All notable changes to OpenPal are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
exactly as [docs/RELEASING.md](docs/RELEASING.md) defines it: `fix` → patch,
`feat` → minor, a breaking change → major.

## [Unreleased]









- Mandatory password encryption: Standard Notes-style per-conversation keys sealed under a password-derived root, a mandatory first-run password on every onboarding path (portable included), and an id-preserving, in-place migration for existing installs.
- Open the app at launch from the OS keychain without a password: on installed desktop builds a password-protected install unlocks straight in (the OS keychain stands in for the typed password), portable builds still prompt, and a keychain failure always falls back to the password gate.
- Block the app and engine on unsafe published versions: a manifest-declared minimum supported version and blocked-version list turn the voluntary update dialog into a blocking, non-dismissable gate until a safe version is installed; an unsafe active engine build blocks chat and model usage until the engine is updated.
- Streaming replies no longer freeze after the first words and dump the rest at once — per-token updates re-render only the live message's markdown, so reply growth stays smooth even in long conversations.
- In-app update install on the Full (installed-app) SKU no longer fails with a 404: the bundler's manifest --full-dir now archives/signs/uploads the Full SKU's updater artifacts and writes their real download URLs into latest.json, replacing the hand-edited platforms block that used to drift from the release's assets.
- Surface the failing feed endpoint in update logs and document the engine-update feed bootstrap
- Automate the engine-update feed: a nightly `engine-update.yml` publishes the rolling `engine-latest` channel (one sequential fetch-and-merge loop, feed created on first run), and a `feed-health.yml` alarm fails loudly if either configured update feed stops resolving — the update gate fails open, so a vanished feed is otherwise invisible to every user and dev.
- Script the two remaining hand-steps of the update feeds as a dispatch-only `publish-update-feeds` workflow: promote a chosen stable `v*` draft into the live app feed (with feed verification and pre-release/draft guards), and/or refresh the `engine-latest` engine feed on demand (with optional target/tag inputs) — still only ever triggered by a human.
- Writing Tools' editing surface is reworked: Correct marks each error in place on one editable surface and writes a suggestion in when it is activated (no tracked-changes pane, no second original box), corrections separated only by whitespace are one suggestion, and the result actions — Keep all, Discard all, Copy, Download, Clear — are named icons. The standalone Improve screen is one box too — your draft and the rewritten message share the same textarea, and Restore puts your own wording back — and offers Natural, Professional, Direct or a Custom tone whose instructions are remembered across restarts; the composer's inline Improve keeps its one-shot, single-tone behaviour.
- Correct mode leaves the writer's punctuation and personal style untouched, fixing punctuation only when it is plainly broken (such as mismatched quotation marks), instead of restyling the text.
- re-vendor the cloud catalog with six params
- Cloud chat announces itself as a beta, names the model that actually answered when a daily cap substitutes a smaller one (with the reset time), and hides the generation sliders a cloud model does not support instead of leaving them silently inert; a signed-out window now chats locally again rather than queueing cloud turns.
- Writing Tools are built in and on by default: Improve, Translate and Correct appear in the sidebar without enabling a plugin, a Settings → Chat "Writing tools" switch hides and restores them, the Translate screen's language pickers are searchable in-app controls instead of native selects, and New chat and the quick actions share one button style.
- Full-SKU update checks no longer report a false "check your internet" error when the feed is Portable-only: the app now reads the manifest itself, the bundled updater pubkey is stored in Tauri's required .pub format, Full builds advertise per-arch archives, and both the nightly feed-health alarm and the promote workflow refuse a feed without usable Full packages for every macOS arch.
- Loading a model no longer opens a second console window on Windows, and neither launching the app, checking a GPU, updating the engine nor checking Wake-on-LAN flashes one; the engine keeps writing to its log file either way.
- Voice add-on setup no longer needs Python 3 on your computer: OpenPal brings its own pinned Python and builds the add-on's private environment from it, so setup works on a Mac (or PC) with no system Python at all — and when something does go wrong the message names the real cause instead of blaming your internet connection. A damaged or half-installed add-on environment now repairs itself instead of failing, and add-ons can finally be set up on Windows.
- Voice typing is live: dictation segments what you say as you speak, shows the words it has agreed on in a preview strip under the composer, drops each finished phrase into your message as it is recognized, and ends by itself after ten seconds of silence. Dictation that failed with a server error on installs whose speech dependencies auto-updated is fixed, and setup now decodes a test clip so a broken speech dependency fails installation instead of every request.
- The four starter models are refreshed: Qwen4 35B replaces Qwen 3.6 27B as the curated Qwen pick, and each starter model now offers a lighter or sharper version sized to your Mac.
- The model recommendation now asks what you use OpenPal for and ranks each starter model's quantizations against your answer, estimated speed, quality and comfort — so the suggested download is one that suits your Mac and your work, explained in plain language. Your own added models can be tagged with the tasks you use them for, which the opt-in smart-model router honours when suggesting a model for a task.
- Browse the full official model catalog from the More menu: one card per model — with plain-language reasons when it can't run on this Mac — a Best fits filter, technical details behind a disclosure, and a Best-for-you pick that downloads the recommended quantization.
- Models page now lists only installed and downloading models: Your models, Downloading, and Customs sections with capability chips, per-variant quant ladders, and an empty state pointing to the Catalog.
- Added a persistent Hugging Face interest list and a prefilled custom-model metadata editor shared by downloads, local GGUF imports, and Customs editing.
- Automatic MTP companion downloads and custom draft-model links
- Refresh the Hugging Face browser with a dense table, filters, keyboard navigation, paste-a-repo opening, compact model pages, lazy READMEs, and a reachable interest panel.
- Install the Create a skill starter on existing installs
- icons to the Catalog, Models and Settings entries in the sidebar More menu.

## [0.2.0] - 2026-11-16

### Added
- First release of OpenPal: scan your Mac, get a model recommendation, download, and chat with a fully local, private LLM in minutes (runs on-device with Metal acceleration).
- 19-model curated catalog with plain-language fit badges, quantization picker, speed vs. intelligence slider, resumable downloads, run-from-disk, and custom models (Hugging Face or a local .gguf).
- Agent mode: sandboxed shell, code execution, and file access with per-call consent and danger flags.
- Web search: per-conversation toggle, cite-on with sources, powered by a local SearXNG (no Docker).
- Writing tools: Translate, Correct, and Improve your message on the already-loaded model.
- Voice: replies read aloud (Piper TTS) and dictation (faster-whisper), all on-device.
- Projects, pinned & favorite conversations, bulk actions, full-text search, and reusable /skills.
- End-to-end-encrypted multi-device sync through a blind relay, plus remote access (QR pairing, TLS, wake-on-LAN) to share your model over LAN/VPN.
- Security: SQLCipher encryption at rest, OS-keychain key, app-lock PIN, parental controls, prompt-injection detection, safe link and image handling.
- In-app updates for OpenPal and the AI engine, encrypted automatic backups, export/import, and an "erase all data" reset.
- English and French with first-run language detection, and WCAG 2.2 AA-audited accessibility.
