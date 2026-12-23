#!/usr/bin/env bash
# Refresh the rolling `engine-latest` feed from one place.
#
# Called by both engine-update.yml (nightly/manual) and
# publish-update-feeds.yml (manual). The caller owns the protected
# `production-release` environment, permissions, signing secrets, and
# main-only refusal; this script owns target resolution, planning, the
# sequential publish loop, verification, and the run summary.
#
# Optional inputs (environment, never interpolated into the command):
#   ENGINE_TARGETS_INPUT  explicit comma-separated target override
#   ENGINE_TARGETS        configured default target list
#   ENGINE_TAG_INPUT      explicit llama.cpp tag; blank resolves latest
#
# An explicit ENGINE_TARGETS_INPUT is the operator's choice. When it is blank,
# the configured default is used and omitting macos-arm64 is called out.
set -euo pipefail

input="${ENGINE_TARGETS_INPUT:-}"
configured="${ENGINE_TARGETS:-}"
default_targets="macos-arm64,macos-x64,win-vulkan-x64,ubuntu-vulkan-x64,ubuntu-vulkan-arm64"
known="macos-arm64 macos-x64 win-vulkan-x64 ubuntu-vulkan-x64 ubuntu-vulkan-arm64"

if [[ -n "$input" ]]; then
  raw="$input"
  explicit=1
else
  raw="${configured:-$default_targets}"
  explicit=0
fi

list=""
IFS=,
for t in $raw; do
  # Tolerate spaces/hanging commas in the list.
  t="${t//[[:space:]]/}"
  [ -n "$t" ] || continue
  case " $known " in
    *" $t "*) ;;
    *) echo "::error::unknown target \"$t\" — known targets: $known"; exit 1 ;;
  esac
  list="$list $t"
done
unset IFS

list="${list# }"
if [[ -z "$list" ]]; then
  echo "::error::no engine targets selected — expected one or more of: $known"
  exit 1
fi
targets_csv="${list// /,}"
echo "Engine targets: $list"

# Fail safe, not fail silent: an implicit default without the Apple Silicon
# entry is a maintenance decision worth naming. An explicit override is the
# operator's call.
if [[ "$explicit" == "0" && "$list" != *macos-arm64* ]]; then
  echo "::warning::engine feed has no macos-arm64 — Apple Silicon installs keep their last published engine (ENGINE_TARGETS is overridden; unset it or include macos-arm64 explicitly)"
fi

reference="${ENGINE_TAG_INPUT:-latest}"

mkdir -p target
plan="target/engine-feed-plan.json"

# Resolve one tag per target and inspect the current feed before any download
# or signing. Available targets use latest; a fallback target is skipped only
# when its pinned entry and archive are already current.
cargo run -p openpal-bundler -- engine-feed-plan --tag "$reference" --targets "$targets_csv" >"$plan"
cat "$plan"
bash scripts/report-engine-fallbacks.sh <"$plan"

# One sequential loop: engine-manifest fetch-and-merges the existing manifest,
# so concurrent legs would race and drop each other's entries. fetch-engine
# clears the shared staging directory per target, and engine-manifest packages,
# signs, merges, and uploads that target before moving to the next.
while IFS=$'\t' read -r t tag action; do
  echo "::group::engine $t"
  if [[ "$action" == "skip" ]]; then
    echo "Keeping pinned engine ${tag} for ${t}: engine-latest already has this tag and archive."
    echo "::endgroup::"
    continue
  fi
  echo "Fetching llama.cpp ${tag} for ${t}…"
  cargo run -p openpal-bundler -- fetch-engine --tag "$tag" --target "$t"
  echo "Packaging, signing and merging ${t} into engine-latest…"
  cargo run -p openpal-bundler -- engine-manifest --target "$t"
  echo "::endgroup::"
done < <(jq -r '.targets[] | [.target, .tag, .action] | @tsv' "$plan")

url="https://github.com/myopenpal-ai/openpal/releases/download/engine-latest/engine-manifest.json"
if ! curl -fsSL --max-time 30 -A "openpal-feed-health" "$url" -o /dev/null; then
  echo "::error::engine feed does NOT resolve after refresh: $url"
  exit 1
fi
echo "✓ engine feed resolves: $url"

{
  echo "## Engine feed refresh plan"
  echo
  echo "Reference: \`$(jq -r '.reference' "$plan")\` — resolved base \`$(jq -r '.resolved_tag' "$plan")\`"
  echo
  echo "| Target | Action | Engine tag |"
  echo "| --- | --- | --- |"
  jq -r '.targets[] | "| `\(.target)` | \(.action) | `\(.tag)` |"' "$plan"
  echo
  echo "Feed URL: $url"
} >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
