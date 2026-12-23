# Releasing OpenPal

OpenPal ships on two tracks, mirroring ggml-org/llama.cpp's release
philosophy:

- **Rolling nightly** — every *user-facing* merge to `main` auto-creates a
  monotonic `b{N}` build-number tag (`N = git rev-list --count HEAD`), which
  builds a slim **canary** subset of targets and publishes a **pre-release**.
  This is machinery, not releases: nightlies are smoke-check targets for the
  full matrix between stable cuts, never something users auto-update to.
- **Stable** — a deliberately cut `vX.Y.Z`, created only by a human running
  the manual **Make Release** workflow, which builds the stable matrix (all
  five targets, Apple Silicon included; all on GitHub-hosted runners),
  assembles a signed **draft** release and a per-target **smoke** gate, and
  stays inert until a human promotes the draft.

The version rule and PR-driven bumping are unchanged (below); what changed is
who creates the tags: `b*` tags are pushed by CI automatically, `v*` tags are
pushed by the Make Release workflow instead of by hand from a laptop.

Two fixed channels ride beside those tracks: the signed engine feed
(`engine-latest`) and the website's LTS download tag (`lts`). Neither is a
build track, and neither is the app's updater feed.

## The two tracks in one picture

```
user-facing PR merged to main ──► rolling-nightly ──► b{N} tag ──► portable (canary 2-target)
                                                                         └─► pre-release (X.Y.Z+b{N})
                                                                            invisible to auto-update

maintainer: bump (PRs) → finalize (PR) → Make Release ──► vX.Y.Z tag ──► portable (stable matrix)
  (dry-run first)                                                       ├─► signed draft release
                                                                        ├─► per-target smoke gate
                                                                        └─► human promote (draft=false)
```

## The version rule (semver, decided by the PR author)

The next version is the current one bumped by the most significant change the
PR ships (CONTRIBUTING.md has the Conventional-Commits conventions):

| The PR ships… | Bump | Example |
| --- | --- | --- |
| a breaking change (`feat!`, `fix!`, … `BREAKING CHANGE:` trailer) | **major** | v0.2.0 → v1.0.0 |
| any `feat:` | **minor** | v0.1.1 → v0.2.0 |
| only `fix:` (plus chores/docs/refactor/…) | **patch** | v0.1.0 → v0.1.1 |
| no user-facing change, or `[no release]` | no bump | — |

The PR author applies this table — it is *their* decision, not a computation
from git history at cut time. Two mechanisms keep it honest:

- `.github/workflows/labeler.yml` mirrors the PR title's Conventional-Commits
  type as a `release: patch|minor|major` label, so the declared bucket is
  visible on the PR.
- `version-bump.yml` is a **required check** (runs on `pull_request` and
  `merge_group`): it compares the workspace version on the PR head with the
  merge-base and fails when user-facing code changed with no increase, or when
  the increase contradicts a declared `release:` label. When the only problem
  is a forgotten bump on an in-repo branch, the default-branch
  `version-bump-autofix.yml` workflow applies the bump as a commit on the PR
  head (["If you forgot to bump"](#if-you-forgot-to-bump-ci-does-it-for-you-in-repo-prs)
  below); fork PRs still get the failure naming the exact bump command.

The bump has no effect until a tag is pushed — the app's reported version
(`CARGO_PKG_VERSION`) only changes when `portable.yml` runs on `vX.Y.Z`.

## For PR authors: bump in the same PR

When your PR changes user-facing code (anything outside `docs/`, `*.md`,
`.github/` and `scripts/`), bump the version and add your changelog line in the
**same PR**:

```bash
node scripts/bump-version.mjs --bump <patch|minor|major> --notes "One curated line for [Unreleased]"
```

`scripts/` is release-exempt, but the gate does not run your copy of it.
`version-bump.yml` loads `scripts/check-version-bump.mjs` from the base commit
it compares against (`$BASE_SHA`, the merge base of the PR's merge tree and the
base branch) and runs that copy, and `version-bump-autofix.yml` loads both
`check-version-bump.mjs` and `bump-version.mjs` from the base branch. A PR that
edits either script therefore cannot change its own gate or the bump CI applies
to it; the merged edit is used by later gate runs once it is part of the base
branch. This closes the script path only — the workflow YAML itself is still
PR-authored on `pull_request`, which is the separate trust problem in #162.

- `--bump` applies the table above to the current workspace version; the script
  rewrites **exactly** these in one pass and verifies the result:
  - `Cargo.toml` — `[workspace.package] version`, the single source all five
    crates read via `version.workspace = true`;
  - `Cargo.lock` — the five workspace crates' resolved versions;
  - the built-in plugin manifests `plugins/*/plugin.json` (enumerated
    automatically, so a new plugin can never be forgotten);
  - `CHANGELOG.md` — appends your `--notes` line(s) under `## [Unreleased]`.
- `--notes` is a curated line (or a ready-formatted block: `### Added` /
  `### Fixed` headings, `- ` bullets); a bare phrase becomes a bullet. Each PR
  adds its own line, so `[Unreleased]` grows by consensus, and no maintainer
  ever trims generated noise at cut time.
- `--target X.Y.Z` pins the version exactly instead of computing it
  (rare: backports, or a deliberate skip ahead).
- It refuses to run on a dirty tree (the bump belongs in the PR's own commits)
  and fails loudly if any file's shape changed unexpectedly. `--dry-run`
  previews the plan, `--force` overrides the dirty-tree guard; **do not** pass
  `--force` and hand-edit afterwards — the whole point is one clean, scripted,
  verified diff.

### If you forgot to bump: CI does it for you (in-repo PRs)

The gate distinguishes "no bump at all" from an author decision (a wrong bucket
or conflicting `release:` labels get guidance, never a silent override). When a
PR changes user-facing code, carries no `[no release]` opt-out, and the
workspace version did **not** increase since the merge-base,
`version-bump.yml` does not bump anything: that run stays **red**. The
default-branch `version-bump-autofix.yml` workflow is triggered by the failure
(`workflow_run: completed`) and repairs it: one GitHub-signed commit placed on
the PR **head tip** — `chore(release): auto-bump workspace version to vX.Y.Z` —
performing the exact rewrite
`node scripts/bump-version.mjs --bump <bucket> --notes "<PR title>"` would
(same `Cargo.toml` / `Cargo.lock` / `plugins/*/plugin.json` / `CHANGELOG.md`
touch-points, same verification). The autofix workflow recomputes the decision
with the **base branch's** `scripts/check-version-bump.mjs` and applies the
**base branch's** `scripts/bump-version.mjs` — never the PR's copies — on a
checkout of the PR head tip. It then waits for the gate's re-triggered check to
appear on the new head and **fails red** if it never starts — a
`GITHUB_TOKEN` write moves the branch and starts nothing, so the write cannot
be trusted on its own (issue #131). The re-run passes. The gate is red for the
interval between the first failure and the bump; that is deliberate, so a PR
head is never mergeable while the bump is missing. The bucket is the declared
`release: patch|minor|major` label when one is present, otherwise the same
suggestion the check prints (`feat` → minor, anything else → patch); the
`## [Unreleased]` line is the PR title with its Conventional-Commits
`type(scope):` prefix stripped. The scheme is idempotent: once the bump commit
is in the PR's history the check passes, and the merge-queue run needs no
further action.

The commit satisfies `main`'s `required_signatures` rule without any signing
key in CI: it is created through the GitHub GraphQL API
(`createCommitOnBranch`) with `RELEASE_PUSH_TOKEN`, and **GitHub signs commits
made that way itself**. The autofix workflow's definition always comes from the
default branch, it reads the PR head only as data, and it executes only base
branch scripts, so it cannot be edited into a secret printer by a PR.
`expectedHeadOid` is the PR head tip, so the write is a compare-and-swap and the
commit is built on the PR head tip, never on the ephemeral
`refs/pull/N/merge` commit, so no merge commit enters the branch. The step
also refuses to run when the PR head is **any protected branch**, so the PAT
can never write to `main` — or to a branch that later gains protection —
outside the merge queue. It asks GitHub for the branch GitHub itself reports as
the PR head (`GET /repos/{owner}/{repo}/branches/{branch}` → `.protected`),
never a string from the event payload. On this repo that flag does report
ruleset-only protection (`branches/main` returns `protected: true` while the
legacy `/branches/main/protection` endpoint 404s), so `main`'s ruleset is
covered. The lookup needs only **Metadata: read**, which the workflow's
`GITHUB_TOKEN` has implicitly, so no secret or environment scope is involved;
if the lookup itself fails, the workflow refuses rather than writing blind. The
default branch is refused as well, without the API, in case that flag ever
cannot be read. A later gate run on the bumped
head asks the GitHub API (not `git verify-commit`) and fails **red** if any
auto-bump commit on the PR is not `verified: true`, has more than one parent, or
the `BASE_SHA..head` range contains a merge commit (a bump built on
`refs/pull/N/merge` leaves that merge commit in the branch). Consequence to
expect when reviewing: the bump commit is **authored by the
`RELEASE_PUSH_TOKEN` owner**, not by `github-actions[bot]` — the API signs as
the caller. It disappears at squash-merge like any other branch commit.

The PAT and the release signing key live on the **`release-push` environment**,
not as repository secrets. Repository secrets are readable by any same-repo
`pull_request` workflow that edits its own YAML, so moving the write into a
`workflow_run` workflow would not have removed the exposure on its own.
`release-push` has a custom deployment branch policy of `main` only (and
administrators cannot bypass it); a `pull_request` run's `refs/pull/N/merge`
ref and a `merge_group` run's queue ref cannot deploy it. That is what makes
the release credentials unreachable from a PR. Neither `version-bump` workflow
uses `GIT_SIGNING_KEY`; `rolling.yml` and `make-release.yml` read both
environment secrets from `main`-context runs.

This is a convenience, not a licence to ignore the table — review the bot's
commit like any other, and the automation only fires for the "forgot to bump"
case above. It never pushes to a fork's head branch: a **fork PR** keeps the
old behaviour, the check fails naming the exact bump command and the author
runs it by hand.

### The `[no release]` convention

Not every user-facing diff must ship a release. When yours is one of these,
add `[no release]` to the PR title (or set the `no-release` label) so the
version-bump check passes without a bump *and* the rolling-nightly workflow
skips the merge:

- a refactor or codemod with **zero behavior change** (the byte-level diff is
  real, the user-facing effect is not);
- a change that will roll out to users under a later PR/release anyway;
- a revert that should not be re-released alone.

Merges that only touch release-exempt paths (`docs/`, `*.md`, `.github/`,
`scripts/`) are skipped by `rolling.yml`'s `paths-ignore` automatically, so
they need no marker.

`[no release]` is a statement that the author and reviewer signed off on the
"no user-facing effect" reading — not an escape hatch for "I forgot to bump".
Code-only PRs that actually change behavior must bump.

## The rolling nightly track

`.github/workflows/rolling.yml` fires on every push to `main` that touches a
non-exempt path (same set as the version-bump gate). It:

1. skips cheaply (before any checkout) when the squash-merge message contains
   `[no release]`,
2. counts `N = git rev-list --count HEAD` — monotonic because `main` is
   squash-only and linear,
3. signs a `b{N}` tag in the runner (`git tag -s` with `GIT_SIGNING_KEY` — the
   tag ruleset requires signed `b*` tags) and pushes it **over HTTPS with the
   `RELEASE_PUSH_TOKEN` fine-grained PAT**, so the push cascades into
   `portable.yml` (a tag push made by `GITHUB_TOKEN` would not spawn further
   workflows — see the prerequisites below),
4. a tag-exists guard plus workflow concurrency make batched queue merges safe:
   a rerun or a race that resolves the same count skips (never fails), and a
   `workflow_dispatch` on the workflow (from `main`) forces a nightly for
   current `main`; a dispatch from another branch is refused by `release-push`.

`portable.yml`'s `prepare` job then builds the slim **canary** subset — by
default `ubuntu-vulkan-x64` + `win-vulkan-x64`, the two cheapest legs,
overridable via the `NIGHTLY_CANARY_TARGETS` repo variable —
against the just-resolved llama.cpp engine tag, reusing the per-target engine
cache, and `publish` runs the bundler with `--kind nightly`: the release is a
**pre-release** whose manifest version is the workspace semver plus `+b{N}`
build metadata (`0.1.0+b45`).

**What nightlies are and are not.** They are canary targets only: a cheap,
per-merge signal that the full matrix is healthy between stable cuts, at a
fraction of the cost. They are *not* updater feeds: `/releases/latest` never
resolves to a pre-release, so no installed app ever auto-updates to a nightly
(`crates/core/src/update.rs` is untouched by this track). They are *not*
promised artifacts — but their tags are not disposable either: the release-tag
ruleset makes every `b*` tag signed, immovable and undeletable, so a nightly
that misses its build is shipped or retired like any other tag, never deleted
or re-pointed ([Release tags are immovable](#release-tags-are-immovable)).

## Release tags are immovable

The repository ruleset **`release tags: signed, immovable, undeletable`**
applies to `refs/tags/v*` and `refs/tags/b*` with `bypass_actors: []` and
enforces exactly three rules:

| Rule | Effect |
| --- | --- |
| `required_signatures` | every `v*`/`b*` tag must be signed; the workflows sign in the runner with `GIT_SIGNING_KEY` |
| `non_fast_forward` | a tag cannot be moved to another commit — it cannot be re-pointed or made to fire again |
| `deletion` | a tag cannot be deleted — not by `git push --delete`, not by the API |

There is no bypass actor, so nothing is exempt by default — not the workflows,
not repository admins. The only way to delete one is an operator-level ruleset
change (below). Consequences worth knowing before a cut:

- **A tag is permanent.** "Delete it and re-tag" is not a recovery path; a
  re-run of Make Release for an existing version is refused by design.
- **Every tag must end with a release.** A `v*`/`b*` tag with no release is an
  orphan: public, undeletable, and (for `v*`) invisible to
  `/releases/latest`. The rule is **each tag has a release, or it is
  retired**: ship it (a tag-ref dispatch of `portable.yml`, see
  [recovery](#if-a-tag-exists-but-its-build-never-started-recovery)), or retire
  it with an operator-level ruleset change (below). Never leave one without a
  decision.
- **A tag stays retired.** Retiring is for a tag that will never be shipped
  (for example a `v*` cut whose draft the smoke gate discarded — fix it under
  the *next* version, which carries the fix). Never retire and then re-cut the
  same version.
- **Retiring a tag is an operator action.** No workflow can do it. Add a
  bypass actor to the ruleset (Settings → Rules → the `release tags` ruleset →
  Bypass list — a repository admin or app), delete the tag and its release
  (`gh api -X DELETE repos/{owner}/{repo}/git/refs/tags/<tag>` and
  `gh release delete <tag> --yes`), then remove the bypass actor again. Record
  the tag and the reason in the release ticket, and remove the bypass as soon
  as the deletion is done.

## Cut a stable release

Everything below is the whole job; there are no unrecorded steps.

### 0. Prerequisites

- `git` on PATH, `gh` installed and authenticated.
- The **`release-push` environment** — an owner-only Settings/API step, not
  code. It holds both release credentials below as **environment secrets** and
  is protected by a custom deployment branch policy of `main` only, with
  administrators unable to bypass it. This is a security boundary, not
  tidiness: repository secrets are readable by any same-repo `pull_request`
  workflow that edits its own YAML, while an environment is only deployed by a
  job that declares it *and* whose ref matches the policy. `refs/pull/N/merge`
  and the merge queue's ref never match `main`. Provision it once:
  ```bash
  gh api -X PUT repos/myopenpal-ai/openpal/environments/release-push --input - <<'JSON'
  {"can_admins_bypass":false,"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}
  JSON
  gh api -X POST repos/myopenpal-ai/openpal/environments/release-push/deployment-branch-policies \
    -f name=main -f type=branch
  ```
  Verify with
  `gh api repos/myopenpal-ai/openpal/environments/release-push --jq '{can_admins_bypass,deployment_branch_policy}'`
  and
  `gh api repos/myopenpal-ai/openpal/environments/release-push/deployment-branch-policies`.
- The **`RELEASE_PUSH_TOKEN` fine-grained Personal Access Token** — because
  pushes made by `GITHUB_TOKEN` never spawn further workflow runs, every
  workflow that writes over HTTPS authenticates with this token: the
  tag-pushing workflows (`rolling.yml` and `make-release.yml`) push `b*`/`v*`
  tags, and `version-bump-autofix.yml` creates the automated PR-head bump
  commit (a `GITHUB_TOKEN` write could not re-trigger the PR's checks, so the
  gate would never re-run green):
  - create it at GitHub → Settings → Developer settings → Personal access
    tokens → **Fine-grained tokens**, owner `myopenpal-ai`, repository access
    **Only select repositories** → `openpal`, repository permission
    **Contents: Read and write**, and an expiry (rotate before it lapses);
  - store it as the `RELEASE_PUSH_TOKEN` **environment secret** on
    `release-push` (`gh secret set RELEASE_PUSH_TOKEN --env release-push`, or
    Settings → Environments → release-push → Add secret);
  - delete any repository-level `RELEASE_PUSH_TOKEN` secret — environment
    secrets only apply to jobs that declare the environment, so a leftover
    repo secret keeps the PR-readable path open.
  Without it, the write steps fail immediately naming the missing secret, and
  the auto-bump never lands — the version-bump gate then stays red naming the
  bump command, exactly as it did before the automation.
- **Every write proves it had an effect.** The three release-credential
  workflows do not trust the write's exit code: `rolling.yml` and
  `make-release.yml` wait for the `portable` run on exactly the new tag and
  commit, and `version-bump-autofix.yml` waits for the PR's re-triggered check
  on the new head. All three fail **red** naming the run that should exist when
  nothing starts. This matters because the failure mode is invisible
  otherwise: a write authenticated with `GITHUB_TOKEN` succeeds, moves the tag
  or branch, and GitHub starts no workflow for it — the run that looks green is
  the one that did nothing (issue #131). `actions/checkout` runs with
  `persist-credentials: false` in those workflows so the only credential is the
  environment's PAT; the push steps also refuse to run if a GitHub
  Authorization header is visible to git at all.
- The **`GIT_SIGNING_KEY` SSH private key** — the `v*`/`b*` tag ruleset
  requires **signed tags**, so both tag-pushing workflows sign the tag in the
  runner with this key:
  - generate a dedicated ed25519 keypair (never reuse a personal key):
    `ssh-keygen -t ed25519 -N "" -C "openpal-actions-release-tag-signing" -f id_ed25519`;
  - register the **public** half as an **SSH signing key** on the operator's
    GitHub account (Settings → SSH and GPG keys → New SSH key → key type
    *Signing Key*) — GitHub resolves the signature to that account;
  - store the **private** half's content exactly as the `GIT_SIGNING_KEY`
    **environment secret** on `release-push`
    (`gh secret set GIT_SIGNING_KEY --env release-push`; shown only once at
    creation);
  - delete any repository-level `GIT_SIGNING_KEY` secret;
  - rotate it (new keypair, re-register the public half, update the secret)
    on a schedule or if it ever leaks.
  Without it, tag pushes are rejected by the `v*`/`b*` ruleset's
  `required_signatures` — the workflows fail at the signing step with a
  message naming the missing secret. Neither `version-bump.yml` nor
  `version-bump-autofix.yml` uses this key: the auto-bump commit is signed by
  GitHub itself (see above). The key is only readable by main-context jobs
  (`rolling.yml` and `make-release.yml`), because a `pull_request` run cannot
  deploy `release-push`.
- The updater signing keypair's Actions secrets configured on the repo (they
  gate the release pipeline — see below):
  - `TAURI_SIGNING_PRIVATE_KEY` + `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — the
    Tauri updater key the `publish` job signs artifacts with;
  - `TAURI_SIGNING_PUBLIC_KEY` — the minisign public key half of that **same**
    keypair, required by the per-target smoke gate (`smoke` fails closed
    without it). It is the bare `RW…` string: if your keypair is stored as a
    `.pub` file, base64-decode the file and take its second line.
- The pubkey **baked into the app** lives at `crates/app/tauri.conf.json` →
  `plugins.updater.pubkey`, and it is **not** the bare `RW…` line. Tauri's
  updater base64-decodes that config value and parses the result as a
  minisign `.pub` file, so it must hold the `.pub`-file content itself — one
  BASE64 string wrapping the two-line text
  (`untrusted comment: minisign public key …` + the `RW…` line). The app's
  Portable verifier accepts either spelling (`update_portable::minisign_pubkey_line`),
  but the Full SKU only accepts the `.pub` form; `bundler feed-check` and
  `bundler manifest --full-dir` both validate it, and `manifest` refuses to
  publish a signature the compiled key does not verify. When the keypair
  rotates, update the three secrets *and* this file in the same change, or
  the smoke gate passes while real installs reject every artifact. (Before
  issue #176 this field held the bare `RW…` line: Portable worked, every
  Full-SKU update failed.)
- For a patch release with no stabilization period, tag from `main` directly;
  for a release that needs a stabilization window, cut `release/vX.Y` from
  `main` first and land only fixes there, then **merge it back into `main`**
  before the cut. **Every Make Release dispatch is from `main`** — `release-push`
  only deploys from `main`, and a job-level environment cannot be conditional:
  `gh workflow run make-release.yml --ref main -f commit=<main-sha> -f skip_checks=true -f dry_run=false`.
  Tags are only ever cut from commits on `main`: `portable.yml`'s `publish` job
  refuses to sign a tag outside `main`, so a release-branch-only commit would
  create an immovable tag that can never ship. `skip_checks` only relaxes the
  "not stale vs the tip of `main`" test, not the reachability guard. A dispatch
  from a non-`main` ref is refused by `release-push` unless the workflow is
  later split into a secret-free validate job and a main-only cut job.
- **Release tags are signed** — the `v*`/`b*` tag ruleset requires
  `required_signatures` (and makes tags immovable and undeletable). Tags are
  created by the workflows, which sign them in the runner with the
  `GIT_SIGNING_KEY` from the prerequisite above; the `publish` job
  additionally refuses to sign any tag whose commit isn't an ancestor of
  `main`.

### 1. Finalize (one reviewable step)

By cut time the version is already correct — the last user-facing PR bumped it
— and `[Unreleased]` already holds every releasable change's curated line:

```bash
node scripts/bump-version.mjs finalize --dry-run   # preview
node scripts/bump-version.mjs finalize             # apply it
```

`finalize` renames `## [Unreleased]` into a dated `## [X.Y.Z]` section (using
the current workspace version) and opens a fresh, empty `[Unreleased]` for the
next cycle. It changes `CHANGELOG.md` only — the version touch-points were
already bumped by the PRs. Same guards as the bump: it refuses a dirty tree,
verifies its work, and honours `--dry-run` and `--force`.

Sanity-check the section before committing: it should read like a release note
for humans. If a merged PR's line needs polishing, this is the PR in which to
do it (amend the changelog here, not the version files).

### 2. Review and merge the finalize

Review the single diff (it must contain `CHANGELOG.md` only), then:

```bash
git add -A && git commit -m "chore(release): finalize CHANGELOG for vX.Y.Z"
# push the branch, open a PR (body: Closes #<the release ticket>), get the
# required checks green, squash-merge.
```

> The change is release-exempt (`CHANGELOG.md` is a `*.md`), so no bump is
> needed and this PR intentionally does **not** carry `[no release]`-style
> markers governing the next version.

### 3. Run the Make Release workflow

Tags are created and pushed by the workflow, **not by hand** — **Actions →
Make Release → Run workflow**. The workflow signs the tag in the runner with
`GIT_SIGNING_KEY` (the ruleset requires signed `v*`/`b*` tags), so no personal
git signing setup is needed:

1. **Dry run first** (the default `dry_run: true`): pick the commit (leave
   empty for `main` HEAD) and run. It validates that the chosen commit belongs
   to `main`, is not stale vs HEAD, and that the workspace version on it is
   strictly newer than the last `v*` tag — otherwise it fails naming the bump
   command (`node scripts/bump-version.mjs --bump …`), because version bumps
   are PR-driven and must land before the cut. Two carve-outs keep a dry run
   honest without ever punishing a correct state:
   - a dry run on a version whose `vX.Y.Z` tag **already exists** (an earlier
     real cut already shipped it) exits **green as an "already cut" no-op** —
     that version is released, nothing to validate, nothing to create;
   - the `vX.Y.Z` tag merely existing in the repo therefore never makes a dry
     run red; the "not strictly newer" failure is reserved for genuine
     "you never bumped" states (the version's tag does not exist yet).
2. **Re-run with `dry_run: false`**: the workflow creates a **signed annotated
   `vX.Y.Z` tag** (`git tag -s` with `GIT_SIGNING_KEY`) and pushes it with
   `RELEASE_PUSH_TOKEN`, which cascades into `portable.yml`. It then **waits
   for that `portable` run to start** — on exactly the new tag and commit —
   and only goes green once it has; if none appears within 120 s the run fails
   **red**, naming the run that should exist and the recovery command. Its
   summary then links the run and carries the promote instructions (gated on
   the per-target smoke check).

Every run is self-labelled in the Actions run list as **`Make Release — dry
run`** or **`Make Release — real cut`**, and overlapping dispatches (say a dry
run and a real cut fired seconds apart on the same commit) are **queued by a
`concurrency` guard** instead of raced. So the order above is safe in either
direction: whichever run lands first, no run is left red by the sibling run —
a real cut followed by a dry run on the same version simply gets the green
"already cut" no-op from the bullet above.

`skip_checks` exists for deliberate exceptions (cutting an older commit, a
release-line tag); use it only when you know why — the checks catch real
mistakes.

### 4. Wait for the draft release

Watch Actions → **portable**. The Make Release run (or `rolling-nightly` for a
nightly) has already waited for this run to start and went green on that, so
the tag-pushing run being green is the proof the cascade happened — a tag that
missed its build fails there, red, naming the run. The tag-triggered run:

1. `prepare` computes the target matrix (canary subset for `b*`, all five
   targets for `v*`) and resolves one llama.cpp engine tag per selected target
   from a single upstream release snapshot. `macos-arm64` is in by default; a
   `STABLE_TARGETS` repo variable can trim a deliberate exception, and
   `prepare` warns if that override drops it. A single `ui` job compiles the
   frontend once for every target.
2. The matrix `build` jobs assemble each bundle (restoring the shared UI and
   each target's engine cache keyed on that matrix entry's target and engine
   tag).
3. `publish` (this track is `v*`, so `--kind stable`) signs every artifact and
   assembles a **draft** release with them and `latest.json` — deliberately
   inert until a human promotes it (`/releases/latest` never resolves to a
   draft).
4. The per-target `smoke` matrix downloads each shipped bundle from the draft
   and verifies it end to end: the cut's version in `latest.json`, the
   artifact's SHA-256 and updater signature, the version the bundle itself
   reports, that its `engine-version.json` matches the matrix's target and
   engine tag, and that the packaged engine executes.

#### Per-target llama.cpp fallback pins

The five Portable targets are one shipping contract, but llama.cpp can drop a
target's binary without dropping the target from OpenPal. The release
workflows therefore resolve one engine tag **per target** from one upstream
release snapshot: targets with an asset use the concrete latest tag, while a
target missing from that release uses a deliberate pin in
[`bundler/engine-fallbacks.json`](../bundler/engine-fallbacks.json). The file
currently pins `macos-x64` to `b13171`, the last llama.cpp release carrying
`llama-b13171-bin-macos-x64.tar.gz`. The fallback is not auto-discovered and
does not change the five-target manifest, LTS prerequisites, or feed-health
checks.

- **Release builds:** `portable.yml` puts the chosen tag in each matrix entry;
  the cache key, `portable --engine-tag`, and `smoke --engine-tag` all use that
  entry. Every fallback is logged as an Actions warning and in the step summary
  with the target, the latest tag lacking its asset, and the pin used.
- **Engine feed:** `engine-update.yml` and `publish-update-feeds` use
  `engine-feed-plan`, which inspects the current `engine-latest` manifest
  before the sequential loop. Available targets refresh to latest; a fallback
  target is skipped only when its manifest entry already names the pin **and**
  the matching archive is still attached. Missing, older, or archive-less
  entries publish again. This keeps the fallback entry present without nightly
  re-signing churn.
- **Strict references:** only resolution against `latest` may fall back. An
  explicit tag (`--tag b13636` or the feed's `engine_tag` input) fails if that
  release lacks a requested target; it never silently changes to the pin.
  Local `doctor` and `fetch-engine --tag latest` use the same fallback policy.
- **Validated configuration:** an unknown target, malformed pin file, missing
  pin for a dropped target, or pin whose release lacks the target asset all
  fail red naming the target (and tag where applicable).

**Updating or removing a pin.** A pin change is a reviewed code change: verify
the candidate release actually ships the target asset, update only that entry
in `bundler/engine-fallbacks.json`, and run:

```bash
cargo run -p openpal-bundler -- resolve-engine-tags \
  --targets macos-arm64,macos-x64,win-vulkan-x64,ubuntu-vulkan-x64,ubuntu-vulkan-arm64
```

The JSON must show latest for available targets and the new pin for the dropped
one. The next build uses a new target+tag cache key, so it is a deliberate
one-time miss; dispatch a `main` warm run before cutting. When upstream
restores the asset, delete that target's entry: latest then wins automatically,
and the resolver output confirms the pin is no longer used. Do not add runtime
scraping of release history to choose a pin.

For the 0.15.0 cut, the Intel bundle ships app 0.15.0 with engine `b13171`
while the other four targets ship the latest engine. Each bundle's
`engine-version.json` and the signed per-target entries in the engine feed
remain the source of truth; do not rewrite a bundle's recorded tag to match
the others.

The Rust compile is warm on a first `v*` cut. GitHub scopes caches per ref and
only the default branch's scope is visible to every tag, so the `build` legs
restore the entries a `main` run wrote — a `push` to `main` that changed a
dependency or toolchain file, or one of the twice-weekly `schedule` runs (Mon
and Thu, 03:47 UTC, which also keep the entries inside the 7-day cache
expiry). A `main` run publishes nothing: it builds the stable matrix, discards
the artifacts and stops before `publish`. That is what makes a first cut look
like a warm re-run instead of v0.6.0's 76-minute cold one (issue #134); on an
exact cache hit rust-cache saves nothing, so a cut adds no build cache of its
own to the pool.

Two things can still be cold on a cut, and neither is the Rust compile:

- the **engine download**, if llama.cpp's `latest` pointer moved since the last
  warm run — the engine cache is keyed on the resolved tag, so a moved pointer
  is a one-time miss that the next warm run picks up;
- `publish` and `smoke`, which deliberately hold no cache: their keys could
  only ever be written by the tag that wrote them, so they compile the small
  `openpal-bundler` crate from scratch, which a first cut paid anyway.

To warm the caches on demand (for instance right after merging a dependency
bump, before cutting), dispatch `portable` on `main`:
`gh workflow run portable.yml --ref main`. A branch dispatch is a one-off
build, not a warm run, but it writes the same default-branch entries. If the
`build` legs log `No cache found.` on a cut, the warm entries are gone (a
failed warm run, or the 7-day expiry after a long gap): the cut still works,
it just pays the cold compile, and its own run is the one that repopulates the
tag's scope. Check `gh api /repos/myopenpal-ai/openpal/actions/caches` if it
keeps happening — do not re-cut to get a warm one.

### 5. Verify and promote

- If every smoke leg passed, the final job's summary says **✓ Smoke passed —
  promote** and prints the one command. Promote the draft through the guarded
  **`publish-update-feeds`** workflow (dispatch-only, no schedule) with
  `promote_tag = vX.Y.Z` — this is the only supported way to make the release
  live (until now `/releases/latest` deliberately doesn't resolve to it, so
  no install auto-updates):

```bash
gh workflow run publish-update-feeds.yml \
  -f promote_tag=vX.Y.Z --repo myopenpal-ai/openpal
```

   The workflow refuses non-`vX.Y.Z` stable tags, pre-releases and releases
   that do not exist. It validates the draft's Portable manifest and proves
   every advertised asset is attached to that draft **before** promoting;
   a broken or incomplete draft stays a draft. Re-running it for an already
   public release is a successful no-op that skips stale validation. After a
   promotion it verifies the tag-specific feed and every advertised Portable
   asset resolve, plus the engine feed. The promote is still a deliberate
   human action, just guarded. Do not bypass the workflow by editing the
   draft's visibility directly.

- If any smoke leg failed, the run instead deletes the draft and its summary
  says **❌ Smoke failed — draft discarded**; **no promote instructions are
  issued**. Investigate the failing leg, fix the build, and cut the *next*
  version — the failed tag is permanent, so retire it per [Release tags are
  immovable](#release-tags-are-immovable). Never re-cut a version whose tag
  exists; Make Release refuses it.

Done: users' in-app update check now finds `vX.Y.Z`.

### If a tag exists but its build never started (recovery)

The tag-pushing runs verify the cascade (above), so this is for a tag that
predates that check or whose trigger was lost another way. **Do not re-cut** —
the tag is immovable and Make Release refuses an existing tag. Ship the tag
once `RELEASE_PUSH_TOKEN` is fixed:

```bash
gh workflow run portable.yml --ref vX.Y.Z
```

A dispatch on a **tag** runs the same pipeline as the tag push: `prepare`
builds that tag's matrix (stable for `v*`, canary for `b*`), `publish` signs
and assembles the release for that tag (`--kind stable` or `--kind nightly`),
and `smoke`/`promote`/`discard` behave exactly as they do for a push. The
optional model pre-stage input is refused on a tag ref — a release carries the
standard SKU. A branch dispatch still builds a one-off and assembles no
release. The `portable` concurrency group cancels an in-progress run on the
same ref, so dispatch only when the tag's push-triggered run is absent or
finished.

This needs the tag's commit to contain the tag-dispatch gate in
`portable.yml`: `--ref <tag>` runs the workflow file as it existed at that tag.
Tags cut before the gate can only build their artifacts on a dispatch, not
their release, so those are retired with an operator bypass ([Release tags are
immovable](#release-tags-are-immovable)) or shipped by cutting the next
version.

### Future/manual Full SKU (installed app) additions — opt-in only

The supported release contract is **Portable-only**. A manifest with no
`platforms` block is valid and healthy, and neither `feed-health` nor the
promotion workflow requires Full-SKU packages.

The **Full SKU** — the signed/notarized `.app` + `.dmg` a user installs — is
not built by Actions. It remains a future/manual opt-in: built and published
from a machine (a Mac, per `crates/app/tauri.conf.json`'s `["app", "dmg"]`
targets), per platform (a macOS Apple Silicon box produces the
`darwin-aarch64` entry, an Intel one `darwin-x86_64`). If you add it manually,
verify it explicitly with `--require-full`; default checks ignore `platforms`:

1. Build, sign and notarize locally:

```bash
cargo run -p openpal-bundler -- release           # build + sign + notarize
```

   (`bundler release` runs `build` → `sign` → `notarize`; set `SIGNING_IDENTITY`
   and the Apple notarization credentials to sign/notarize, or run those three
   commands separately.) The bundle output lands under
   `target/release/bundle/` (`macos/` + `dmg/`). The manifest command never
   depends on Tauri's `createUpdaterArtifacts` flag: it archives the *final*
   signed/notarized `.app` itself, so the shipped artifact is exactly the
   verified product.

2. Once the tag's draft release exists (the portable pipeline assembled it),
   add this machine's Full-SKU leg to the same manifest and upload its
   artifacts — the command signs the archive, derives each platform's
   download URL from the actual file name, and uploads with `--clobber`, so
   the manifest's `platforms` URLs always match what the release carries (no
   hand-editing; this is what keeps in-app install from 404ing). The updater
   archive is named per version and architecture
   (`OpenPal_X.Y.Z_aarch64.app.tar.gz` / `…_x64.app.tar.gz`) so the two macOS
   legs cannot overwrite each other on the shared release. Needs the updater
   `TAURI_SIGNING_PRIVATE_KEY`/`_PASSWORD` env vars, like any publish run:

```bash
cargo run -p openpal-bundler -- manifest \
  --tag vX.Y.Z --full-dir target/release/bundle
```

   Run this on every machine a Full SKU was built for (arm64 + Intel
   together produce both macOS entries); each run merges into the draft's
   `latest.json` rather than overwriting it. The command verifies the
   signature it just produced against the pubkey compiled into
   `crates/app/tauri.conf.json` and fails rather than upload an archive the
   app would reject.

3. Explicitly verify the Full additions in the draft feed. This is the opt-in
   gate; the promote workflow checks only the Portable contract:

```bash
gh release download vX.Y.Z --pattern latest.json --dir /tmp/feed
gh release view vX.Y.Z --json assets > /tmp/feed/assets.json
cargo run -p openpal-bundler -- feed-check \
  --manifest /tmp/feed/latest.json \
  --require-full --tag vX.Y.Z --release-assets /tmp/feed/assets.json
```

   With `--require-full` it must report Portable packages plus Full packages
   for `darwin-aarch64` and `darwin-x86_64`, with Tauri-format signatures,
   and every advertised URL attached to the draft. Without that flag a
   Portable-only manifest is expected to pass.

4. Verify end to end on each Full-SKU machine before promoting: install the
   cut, wait for the 5-second auto-check (or Settings → "Check for updates
   now"), and confirm the **download and install** step — not just the check —
   completes and the app relaunches on the new version, with no `404` /
   `update install failed` in the log.

5. Promote the draft through the guarded workflow as in step 5 of the stable
   runbook. The workflow validates the Portable manifest and attached Portable
   assets; one release then carries both SKUs' artifacts and manifest blocks.

**Installs stuck on the broken feeds.** A Full install of `v0.6.0` or
`v0.7.0` cannot fix itself through the updater: those builds shipped the
wrong pubkey/feed state, so the check fails before download. Recover by
installing the current `.dmg` from the GitHub Release by hand (or moving that
machine to the Portable SKU); the fix takes effect from the next Full cut
(`v0.7.1` onward), which both verifies and advertises packages for both
macOS arches.

Nightly (`b*`) cuts never go through this path: `--full-dir` is only ever
run by a human against a `v*` cut, and pre-releases are invisible to the
auto-updater anyway.

### Engine updates feed (`engine-latest`)

The in-app engine updater (`crates/core/src/engine_update.rs`) reads its own
rolling channel, independent of full OpenPal releases: a fixed `engine-latest`
GitHub Release carrying `engine-manifest.json` plus one signed flat zip per
platform target (`macos-arm64`, `macos-x64`, `win-vulkan-x64`,
`ubuntu-vulkan-x64`, `ubuntu-vulkan-arm64` — the bundler `--target` strings,
same vocabulary as `fetch-engine`).

**It is published by CI, nightly** — the `engine-update.yml` workflow loops
the target set (one sequential job, because `engine-manifest` fetch-and-
merges the whole manifest file: concurrent legs would race and drop each
other's entries), running `fetch-engine` + `engine-manifest` per target from
a single ubuntu-latest runner. It first runs `engine-feed-plan`: each target
gets the same per-target latest/fallback tag as a Portable build, and a pin
already present with its archive in `engine-latest` is left untouched rather
than re-signed and uploaded. The first successful run also creates the
`engine-latest` release itself (`engine-manifest` publishes **non-draft**,
unlike a `v*` cut's draft/promote gate), so **no manual bootstrap is
needed** once the signing secrets live on the `production-release`
environment (docs/SECURITY_POSTURE.md). The default target set is the full
five-target inventory, the same set `portable.yml`'s stable matrix builds —
`macos-arm64` included, because the loop stages and packages engine archives
on `ubuntu-latest` and `fetch-engine` only smoke-tests a binary the host can
execute. The set is overridable with the `ENGINE_TARGETS` repo variable, and
`prepare` warns if that override drops `macos-arm64`. The `feed-health.yml`
workflow checks both configured feeds return 200 nightly: the only alarm a
vanished feed has, because the update gate fails open.

The bundler commands remain the manual path (e.g. publishing a target
outside the scheduled set) — or run the **`publish-update-feeds`** workflow
(dispatch-only) with `engine_refresh` and optional `engine_targets` /
`engine_tag` inputs for the guided version, which verifies the feed
afterward. Each run re-stages the engine dir for that target, then packages,
signs, and merges its manifest entry while leaving the other targets'
entries untouched:

```bash
cargo run -p openpal-bundler -- fetch-engine --target <target>
cargo run -p openpal-bundler -- engine-manifest --target <target>
```

The first `engine-manifest` run creates the **non-draft** `engine-latest`
release; later runs `--clobber`-replace that target's asset alongside the
merged manifest. Needs `TAURI_SIGNING_PRIVATE_KEY` /
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` and an authenticated `gh`. Any OS can
package any target — `fetch-engine` downloads the upstream llama.cpp asset
directly and skips its host smoke test for foreign targets.

Until `engine-latest` exists, the configured engine feed 404s and the engine
update check/gate fail open on every install — verify it resolves before
relying on in-app engine updates:

```bash
curl -fsSL https://github.com/myopenpal-ai/openpal/releases/download/engine-latest/engine-manifest.json
```

### LTS download channel (`lts`)

myopenpal.ai's download buttons point at a **fixed** release tag instead of a
per-version URL, so the site never has to be redeployed when a release ships:

```
https://github.com/myopenpal-ai/openpal/releases/download/lts/<asset>
```

The `lts` release is one non-draft GitHub Release holding byte-for-byte copies
of a promoted stable cut's five `OpenPal-portable-*` assets plus `lts.json` —
an index with the promoted `version`, the `source` tag, `promotedAt`, and each
asset's URL and SHA-256. It is **not the app's updater feed**: the app still
checks `/releases/latest/download/latest.json`, the `lts` release is created
and kept with `--latest=false`, and nothing in the running app reads
`lts.json`. It parallels the engine feed's `engine-latest` release.

**When to promote.** Once a stable `vX.Y.Z` is published (the draft is
promoted and the per-target smoke gate passed) and has had a stabilization
window — a follow-up patch landing cleanly is the cheapest evidence.
Promoting an **older** stable is allowed and expected: an LTS line may
deliberately trail `/releases/latest`.

**How.** Actions → **promote-lts** → Run workflow with `tag = vX.Y.Z`
(dispatch-only; there is no schedule). It refuses anything but a plain
published `vX.Y.Z` carrying all five Portable assets (completed, non-empty)
plus `latest.json`, then:

1. checks **provenance**, not just copy fidelity: each downloaded bundle is
   re-hashed against the source release's signed `latest.json` — the record
   the per-target smoke gate validated — so a truncated download or an asset
   swapped after signing is refused before `lts` is touched;
2. copies the five already-built, signed assets to `lts` with `--clobber`
   (nothing is rebuilt or re-signed);
3. generates `lts.json` from the copied bytes and uploads it **last**, so the
   index only ever describes assets that are already in place;
4. deletes any asset outside the expected six, then publishes/refreshes the
   release with `--draft=false --prerelease=false --latest=false`; a channel
   that has to be created is made as a **draft** first, so it only becomes
   public once complete;
5. verifies every public URL, compares GitHub's stored SHA-256 digest for each
   asset with the source bytes, and fails if `/releases/latest` resolves to
   `lts`.

It is idempotent: re-running repairs a promotion that died midway, and
dispatching the previous `v*` tag rolls the channel back. Runs are serialized
by a concurrency group, so two promotions can never interleave. The job targets
the **`lts-release` environment**, whose *deployment branches and tags* policy
is `main` only — a server-side gate that a modified copy of the workflow
dispatched from a branch cannot bypass, unlike the workflow's own `github.ref`
check. Provision it once (idempotent, admin token):

```bash
gh api -X PUT repos/myopenpal-ai/openpal/environments/lts-release --input - <<'JSON'
{"can_admins_bypass":false,"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}
JSON
gh api -X POST repos/myopenpal-ai/openpal/environments/lts-release/deployment-branch-policies \
  -f name=main -f type=branch
```

**Preconditions.** The promoted cut must be the **Lite** build: a
model-bundled stable ships Linux `OpenPal-portable-*.tar.gz` instead of a bare
`.AppImage` (`bundler/src/portable.rs`), so the five-asset check fails — by
design, since the site's URLs name the Lite artifacts. GitHub **release
immutability must stay disabled** for this repo: `--clobber` replaces a
published release's assets, and immutability would reject every promotion.

**Guardrails.** The `lts` tag is created once (`--target main`) and never
moved; every promotion replaces assets only. `gh release upload --clobber`
deletes an asset *before* re-uploading it, so a download attempted during a
promotion can 404 for a few seconds, and a failed upload leaves that asset
missing until the run is repeated — re-run the workflow and the channel
converges; nothing is lost, because the `v*` sources are immovable. Unlike
`v*`/`b*`, `lts` is not covered by the signed, immovable release-tag ruleset
(it is a channel pointer, not a version tag), so "create once, never move" is
enforced by the environment + workflow, not by GitHub. `feed-health.yml` alarms
nightly if the index **or any of the five bundles** stops resolving:

```bash
curl -fsSL https://github.com/myopenpal-ai/openpal/releases/download/lts/lts.json
```

## After a release

- **Hotfixes**: branch from the tag/release branch, PR back into that release
  branch and cherry-pick forward to `main` (docs/TESTING.md) — a `fix` lands
  as the next patch (`vX.Y.(Z+1)`), bumped in that hotfix PR like any other.
- **Changelog**: newest first; each section is assembled one PR at a time
  under `[Unreleased]` and dated at cut time by `finalize`. Never hand-edit a
  single version location on its own — if a `plugins/*/plugin.json` version
  ever drifts from the workspace version, the bundler test
  `builtin_plugin_manifests_carry_the_workspace_version` fails CI.
- **Nightlies** need no after-action: the next user-facing merge tops up the
  `b{N}` sequence by itself.
- **LTS**: if this cut should replace the website's LTS download, run the
  **promote-lts** workflow with its tag
  ([LTS download channel](#lts-download-channel-lts)). The app's updater feed
  is already live; nothing else changes.

## Gotchas

- **`version-bump.yml` gates `main`** (required check, runs on `pull_request`
  and `merge_group`, read-only). For in-repo PRs the one "forgot to bump"
  failure is repaired by the default-branch `version-bump-autofix.yml`
  workflow, which pushes a commit to the PR head; the gate is red until that
  lands. A PR removed from the merge queue for failing it needs a human only
  when the automation could not or should not act: a fork PR, conflicting
  `release:` labels, a declared bucket contradicted by an actual bump, or a
  bump that still has not landed. Fix the cause, then re-queue.
- The `release: patch|minor|major` and `no-release` labels are created by
  `scripts/ensure-labels.sh` (owner-level, before the labeler and gate go
  live); the labeler keeps the `release:` one in sync with the title.
- **`RELEASE_PUSH_TOKEN` and `GIT_SIGNING_KEY` are operator steps, stored on
  the `release-push` environment.** The three release-credential workflows fail
  with a message naming the missing secret — at the write step for the token,
  at the signing step for the key — and, if a write somehow does not start its
  downstream run, the verification step after it fails red naming the run that
  should exist. This is intentional: the token is a credential whose writes
  trigger CI (which `GITHUB_TOKEN` never can — scope it to this one repository
  and rotate before it lapses), and the key is what lets CI-created tags
  satisfy the signed-tag ruleset (register its public half on your GitHub
  account; rotate it on a schedule or if it ever leaks). The token also
  **creates the auto-bump commit** (`createCommitOnBranch`, so GitHub signs it)
  — grant it `Contents: write` and GraphQL access, and note the bump commit is
  authored by the token's owner. Neither version-bump workflow uses
  `GIT_SIGNING_KEY`, and no `pull_request` or `merge_group` run can read either
  secret: they live on `release-push`, whose deployment branch policy is `main`
  only. Do not put them back on the repository's Actions secrets.
- The draft release is the intentional soft-launch gate from the auto-updater
  plan; nothing reaches users until the human promotion in step 5. The
  per-target smoke gate is the quality gate in front of it — a smoke failure
  deletes the draft automatically, so a release only survives a run that fully
  verified it. Nightlies skip the smoke gate by design (canary subset, and
  nothing auto-updates to them).
- `TAURI_SIGNING_PUBLIC_KEY` must be the public half of the **same** keypair as
  `TAURI_SIGNING_PRIVATE_KEY`; a mismatch makes every smoke leg fail (and the
  draft get discarded), exactly as it should.
- `ui/package.json` is `"private": true` with no version — there is no
  frontend version to keep in sync; only the Rust workspace version, its
  `CARGO_PKG_VERSION` consumers and the plugin manifests.
- **Never run a blanket `cargo update`** (`time` is pinned in `Cargo.lock`).
  The bump script only rewrites the five workspace crates' entries; dependency
  bumps stay separate, deliberate PRs.
