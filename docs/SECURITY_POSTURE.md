# Security posture (repo, CI, org)

This page is the single source of truth for OpenPal's repo/CI security
invariants. PRs and settings changes that break one of these are a regression
even if CI is green. It complements [SECURITY.md](../SECURITY.md) (vulnerability
reporting and product threat model) and [RELEASING.md](RELEASING.md) (release
runbook).

Last reviewed: 2026-12-23 (workflow guardrails, explicit release runners and the self-hosted runner rule).

---

## 1. Machine-enforced invariants

These are enforced by GitHub settings; none of them can be silently dropped by a
normal PR.

| Invariant | Where enforced | Since |
| --- | --- | --- |
| `main` is PR-only, squash-only, no force-push, no deletion | ruleset `main: required checks + merge queue`, **no bypass actors** | 2026-11-12 |
| 12 required status checks + merge queue on `main` | same ruleset (`required_status_checks`, `merge_queue`) | 2026-11-12 |
| Every commit merged to `main` is **signed and verified** | same ruleset, `required_signatures` rule | 2026-11-15 |
| Release/nightly tags are **signed**, can't be moved or deleted | tag ruleset `v*`/`b*`: `required_signatures`, `non_fast_forward`, `deletion` | 2026-11-15 |
| Tags pushed from CI are **signed in the runner** with a dedicated key, never a personal one | `rolling.yml` / `make-release.yml` import `GIT_SIGNING_KEY` (an environment secret on `release-push`, main-only) and `git tag -s`; public half registered as an SSH signing key on the operator account | 2026-11-15 |
| CI's auto-bump **commit** is GitHub-signed, verified, and built on the PR head tip — and neither release credential is readable by a `pull_request` workflow | The read-only `version-bump.yml` gate stays red on a missing bump; the default-branch `version-bump-autofix.yml` (`workflow_run`, default-branch definition, base-branch scripts only) creates the commit with `createCommitOnBranch` over `RELEASE_PUSH_TOKEN`, so GitHub signs it and `required_signatures` passes with no key on the runner; `expectedHeadOid` is the PR head tip, never `refs/pull/N/merge`; the job refuses a PR head that is the default branch; and a later gate run fails red unless the API reports the commit `verified: true`, one parent (the head tip), a tree equal to the local `bump-version.mjs` replay, and no merge commit in `BASE_SHA..head` | 2026-12-04 |
| The version gate and auto-bump **never execute the PR head's scripts** | `version-bump.yml` loads `scripts/check-version-bump.mjs` from the base commit it evaluates (`$BASE_SHA`) and runs that copy; `version-bump-autofix.yml` loads both `check-version-bump.mjs` and `bump-version.mjs` from the base branch (`origin/<base_ref>`). A PR that edits `scripts/` is release-exempt but cannot change its own gate or the bump CI applies to it. The PR-authored workflow YAML remains the separate trust problem tracked by #162 | 2026-12-05 |
| The release credentials are **unreachable from `pull_request`/`merge_group`** | `RELEASE_PUSH_TOKEN` and `GIT_SIGNING_KEY` are environment secrets on `release-push` (`can_admins_bypass: false`, custom deployment branch policy `main` only); `version-bump-autofix.yml`, `rolling.yml`, and `make-release.yml` declare the environment and run on `main`, while `refs/pull/N/merge` and the merge-queue ref cannot deploy it; no repository-level copies remain | 2026-12-04 |
| A push is only green once its downstream run/check **actually started**: tag and auto-bump writes verify the cascade instead of trusting the push's exit code (a `GITHUB_TOKEN` push starts no workflow and still exits 0 — issue #131) | `make-release.yml` / `rolling.yml` wait for the `portable` run on the new tag; `version-bump-autofix.yml` waits for the gate's re-triggered check on the new PR head; all three fail red naming the expected run | 2026-11-21 |
| All third-party actions pinned to a full 40-char commit SHA, with version comments that match the pinned commit | CI gate `action-pins` in `ci.yml`: floating `@tag` refs fail, and `scripts/check-workflows.mjs` resolves every `# vX.Y.Z` / `# branch @ YYYY-MM-DD` comment against the pinned SHA | 2026-11-15 |
| Workflows pass static guardrails: Node comes from `.nvmrc`, every job has `timeout-minutes`, and remaining `-latest` runners are on the documented allowlist | `action-pins` in `ci.yml` runs `scripts/check-workflows.mjs`, pinned `actionlint` and pinned offline `zizmor` (accepted findings documented in `.github/zizmor.yml`) | 2026-12-23 |
| Least-privilege `GITHUB_TOKEN`: `contents: read` default, `actions: write` only on the `frontend` job, `contents: write` + `deployments: write` only on `portable`'s `publish`/`smoke`/`discard` (`smoke` needs write to read the *draft* release it verifies — drafts 404 for read-only tokens), `engine-update`'s `publish`, and `publish-update-feeds` (`promote` needs `contents: write` to edit the release; its `engine` job needs `contents: write` + `deployments: write`); `actions: read` only on the tag-pushing workflows and `workflow-failure-alerts`, `checks: read` only on `version-bump-autofix` and `workflow-failure-alerts` for their verification/alert reads, and `issues: write` only on `workflow-failure-alerts` to maintain its `ci-alert` issue; `packages: read` only on `contract-smoke`, for its private GHCR contract double | `permissions:` in every workflow | 2026-11-19 |
| Release signing keys scoped away from every non-release job | `TAURI_SIGNING_*` live on the `production-release` environment; `portable`'s `publish`, `engine-update`'s `publish`, and `publish-update-feeds`'s `engine` job target `environment: production-release` | 2026-11-19 |
| A vanished update feed fails loudly instead of silently fail-opening | `feed-health.yml` checks the two public update feeds nightly: the app feed manifest and its advertised assets via `bundler feed-check`, and the engine feed URL returning 200; not a PR gate — it has no `pull_request`/`merge_group:` trigger and can never block the merge queue | 2026-12-23 |
| A red schedule or release-adjacent workflow cannot stay invisible | `workflow-failure-alerts.yml` runs after the monitored workflow completes and maintains one `ci-alert` issue per workflow (failure details, update on repeats, recovery comment + close on success). It is a separate `workflow_run`, so it cannot delay or change the monitored result; it checks out only the default branch, holds no release environment or secrets, and has only `issues: write` plus `actions`/`checks` read | 2026-12-24 |
| `/releases/latest` is only ever made live by a human | `publish-update-feeds` is `workflow_dispatch`-only (no schedule/push/merge) and `portable.yml` assembles `v*` as a draft; no automated path promotes a release — including the `portable` runs on `main` that only warm the caches (issue #134), which publish nothing and cannot reach `publish`/`smoke`/`promote`/`discard` (all tag-ref-only) | 2026-11-21 |
| A release tag is only signed if its commit is an ancestor of `main` | `publish` job, `Verify the tag is an ancestor of main` step | 2026-11-15 |
| Secret scanning (incl. push protection) + dependabot security updates + automated security fixes | repo → Settings → Code security and analysis | 2026-11-15 |
| Dependabot PRs auto-merge only when `.github/dependabot-policy.json` passes them (known publisher, allowlisted, not blocklisted, patch/minor incl. 0.x, release age within its window); a daily sweep re-evaluates every open Dependabot PR | workflow `dependabot-automerge.yml` + engine `scripts/dependabot-policy.sh`, single source of truth `.github/dependabot-policy.json` (trusted publishers / allowlist / blocklist / windows) | 2026-11-15 |
| PR label and Dependabot verdict writes **never execute PR code or use `pull_request_target`** (blocked by GitHub's default public-repo policy — issue #223) | `pr-automation-trigger.yml` is an unprivileged `pull_request` signal with no checkout or secrets; the default-branch `workflow_run` workflows `labeler.yml` and `dependabot-automerge.yml` resolve the current PR and its author through the API, and Dependabot checks out only `main` to run the policy script | 2026-12-23 |
| Routine dependency updates batch into one grouped weekly PR per ecosystem; security-only updates stay individual and fast-laned | `.github/dependabot.yml` `groups.*` with `applies-to: version-updates` | 2026-11-15 |

> **On the free plan**, `secret_scanning_non_provider_patterns` and
> `secret_scanning_validity_checks` require **GitHub Advanced Security** and stay
> off. Re-evaluate if the org ever moves to a paid plan.

### Runners: hosted inventory + the self-hosted rule (review-enforced)

Unlike the table above, this section is not a GitHub setting — it is a
convention kept truthful by review. Every job in this repo runs on
GitHub-hosted images today — including the macOS ones, which land in the
hosted `GitHub Actions` runner group; the repo registers no self-hosted
runners of its own. The portable / engine matrices map targets to these
labels (`portable.yml`'s `os_for`):

| Target | Runner label | Kind |
| --- | --- | --- |
| `macos-arm64` | `macos-15` | hosted arm64 |
| `macos-x64` | `macos-15-intel` | hosted Intel |
| `win-vulkan-x64` | `windows-2025` | hosted |
| `ubuntu-vulkan-x64` | `ubuntu-22.04` | hosted |
| `ubuntu-vulkan-arm64` | `ubuntu-24.04-arm` | hosted |

`macos-14` was retired on 2026-11-02; the live hosted arm64 labels are
`macos-15` and `macos-26`. `macos-15-intel` is the hosted Intel image, not a
self-hosted runner. `ubuntu-latest` currently resolves to Ubuntu 26.04 and
`windows-latest` to Windows Server 2025, so release, cache-warming and
ship-output jobs pin an explicit image: `ubuntu-24.04` (CI, portable
prepare/ui/publish/promote/discard, tag workflows, engine feeds) and
`windows-2025` (portable Windows build/smoke). Short-lived PR/automation jobs
stay on `ubuntu-latest` (and notify-platforms' Windows job on
`windows-latest`); every such use is on the allowlist in
`scripts/check-workflows.mjs` and a new one fails the `action-pins` gate until
it is deliberately documented here.

If a self-hosted runner is ever added (issue #55), three rules hold:

- A job on it runs as the logged-in maintainer, so a self-hosted runner is
  **never** reachable from `pull_request` or `merge_group` events.
- Its label must not collide with a hosted image's label, because a job asking
  for that hosted label is matched by any self-hosted runner carrying it.
- A runner registered directly to the repository is usable by every workflow
  in it, so it belongs in a runner group whose access is restricted to the
  workflows that need it — the label is a convention, the group's access list
  is enforced.

### Portable engine fallback pins

All five Portable targets remain part of the release contract. When
llama.cpp drops one target's binary, the release resolves tags per target and
uses a reviewed pin from `bundler/engine-fallbacks.json` (currently
`macos-x64` → `b13171`, the last release carrying its asset). The pin is
checked-in configuration embedded in the bundler, not a runtime scrape or repo
variable: a change is reviewable in the diff, and every resolution verifies
that the pinned release actually carries the target asset.

A fallback does not weaken the trust chain. The bundle and engine archive are
still built, signed, and verified with the same Tauri key and SHA-256/signature
checks; their `engine-version.json` and feed entries truthfully record the
older tag instead of claiming the latest engine. Only resolution against
`latest` can select a pin — an explicit tag remains strict and fails when it
lacks the requested target. Feed planning skips a pinned target only when the
signed manifest already names that exact tag and the archive is still attached;
otherwise it republishes. Removing a pin when upstream restores the asset
requires no runtime change, and `feed-health.yml` remains the alarm for the
app and engine feeds. The update procedure is in
[RELEASING.md](RELEASING.md#per-target-llamacpp-fallback-pins).

## 2. Review policy (solo project — deliberate)

- `main` currently requires **zero approvals**: GitHub does not allow a PR
  author to approve their own PR, so an enforced 1-approval rule would make
  every solo merge require an admin bypass (which risks clobbering the whole
  ruleset). Self-merge through the queue is the working model; the enforced
  gates are the signed commits + required checks + squash queue.
- The human half is a **self-review ritual**: the PR template's checklist, a
  "Self-review" comment stating what changed and how it was verified.
  `CODEOWNERS` (`* @myopenpal-ai/openpal-maintainers`) exists and is a no-op
  until the trigger below fires.

### ⚠️ Contributor trigger

The moment a **second collaborator with write access** joins:

1. Ruleset `main: required checks + merge queue` → `required_approving_review_count: 1`.
2. Same ruleset → `require_code_owner_review: true` (CODEOWNERS is already in place).
3. Add the new maintainer to the `production-release` environment as a required
   reviewer, and re-evaluate cache-key scoping (section 4).

## 3. Why the riskier-but-necessary trade-offs are acceptable

- **`strict_required_status_checks_policy: false`** with the merge queue: the
  queue re-tests each PR against latest `main` anyway, which is what strict
  mode would do at higher cost.
- **Compile caches share one `base` scope across `push`/`merge_group`/tags**
  (PR branches get their own scope): keeps the merge queue's builds warm. A
  `main` push only restores or compiles those caches; it never re-runs the
  assertion matrix, so a merge is not validated a third time after the queue.
  A PR branch would need to be literally named `base` to collide with
  `main`'s scope — revisit when adding write-access collaborators.
- **Content-addressed model/classifier caches stay unscoped** (keyed by known
  SHA-256 pins): poisoning them corrupts test inputs, never shipped artifacts;
  scoping them would re-download ~400 MB per PR.
- **Two third-party binaries are downloaded at staging time, not built here**:
  `llama-server` (llama.cpp releases) and `uv`
  (`bundler fetch-python-runtime`, pinned in
  `crates/core/data/python-runtime.json`). uv is the one that runs *on user
  machines*, at add-on setup: it verifies the SHA-256 the bundler checked against
  the release's published `.sha256`, and it installs the interpreter from
  python-build-standalone, hash-verified against digests embedded in that pinned
  uv release. Its scope is deliberately narrow — it may only write inside
  `<app-data>/plugin-data/.python` and the app's own uv cache (every `UV_*` dir
  is redirected, `--no-config`, and the child environment is scrubbed), so a uv
  bug or a hostile `uv.toml` in the user's home can't reach the user's Python
  or `PATH`. See [design/PYTHON_RUNTIME.md](design/PYTHON_RUNTIME.md).
- **`portable` cache keys stay branch-agnostic, and `portable` now also runs on
  `main`**: tags, a `workflow_dispatch`, a `push` to `main` that touches a
  Rust-cache key input (a dependency or toolchain file), and a twice-weekly
  `schedule`. Only the last two resolve to the default branch, and both are
  triggers GitHub lets write the default branch's cache scope — `workflow_run`
  and `pull_request_target` cannot, so neither is used — which is the same
  write-access trust domain as pushing the release branch. Running on `main`
  is the point: cache scopes never fall back from one tag to another, so the
  default branch is the only scope a `v*` tag's first build can restore a warm
  Rust/cargo cache from (issue #134). That run publishes nothing — a branch
  run uploads no artifact, and `publish`/`smoke`/`promote`/`discard` are
  tag-ref-only — so a branch-agnostic key never carries release authority.

## 4. Owner-only steps (can't be done via PR)

- [ ] **Register an SSH signing key** on the GitHub account
  (Settings → SSH and GPG keys → New SSH signing key); enable `commit.gpgsign`
  locally (see CONTRIBUTING.md).
- [ ] **Org default workflow token = read** (Settings → Actions → General →
  Workflow permissions). Requires `admin:org`.
- [ ] **Org `web_commit_signoff_required` = on** (org Settings → Members →
  Require contributors to sign off). Requires `admin:org`.
- [ ] **Create Environment `release-push` and move `RELEASE_PUSH_TOKEN` and
  `GIT_SIGNING_KEY` into it** (Settings → Environments): custom deployment
  branch policy `main` only, `can_admins_bypass: false`, then delete the
  repository-level copies. This is what makes both credentials unreachable from
  a `pull_request` run; leaving a repo-level copy keeps the PR-readable path
  open regardless of environment precedence. Verify with `gh secret list`
  (neither name) and
  `gh api repos/myopenpal-ai/openpal/environments/release-push/secrets`.
- [ ] **Migrate `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
  / `TAURI_SIGNING_PUBLIC_KEY` into Environment `production-release`**
  (Settings → Environments), paste the same values, then delete the repo-level
  copies. Until then the repo-level copies still satisfy `publish` (env secrets
  take precedence once present).
- [ ] **Verify secret scanning + push protection + DPA are green** and
  Dependabot is producing update PRs (a week after `.github/dependabot.yml`
  lands).
- [ ] Keep **no PAT with `repo`/`admin:org` scope** stored anywhere; use
  narrow GitHub App tokens for any future automation.
- [ ] On any account-security incident: rotate the Tauri keypair **and** update
  `crates/app/tauri.conf.json`'s baked-in pubkey in the same change
  (docs/RELEASING.md). That config value must stay in Tauri's `.pub`-file
  form (BASE64 of the two-line minisign text), not the bare `RW…` line the
  `TAURI_SIGNING_PUBLIC_KEY` secret carries: Portable accepts either, but
  `tauri-plugin-updater` only accepts the `.pub` form, and `bundler
  feed-check` fails the release if the compiled key parses for one SKU but
  not the other.

## 5. Risks deliberately not closed (tracked)

- **Private repos** (`backend`, `myopenpal.ai`): no branch protection/rulesets on
  the free plan — handled separately by the owner.
- **Single-owner fragility**: one org owner and one repo admin. A hardware
  passkey, no stored admin-scoped PATs, and a second break-glass owner (or a
  documented succession plan) are the mitigations.
- **Fork-PR compute**: any GitHub user can run arbitrary code in CI on the
  public repo's free minutes. Mitigate with the first-time-contributor workflow
  approval and revisit if abuse appears.
- **Interaction limits**: not applied proactively (would block legitimate
  community issues); apply `interaction-limits` transiently during a spam wave.
