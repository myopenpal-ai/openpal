#!/usr/bin/env bash
# Render structured engine-tag resolution JSON as Actions warnings plus a
# step-summary section. Shared by portable.yml, engine-update.yml and
# publish-update-feeds.yml so every fallback is reported with the same facts.
set -euo pipefail

resolved="$(cat)"
rows="$(
  jq -r '
    .targets[]
    | select(.fallback != null)
    | [
        .target,
        .fallback.missing_from,
        .fallback.pinned_tag
      ]
    | @tsv
  ' <<<"$resolved"
)"

[ -n "$rows" ] || exit 0

while IFS=$'\t' read -r target latest pinned; do
  [ -n "$target" ] || continue
  echo "::warning::llama.cpp latest ${latest} has no asset for ${target}; using pinned fallback ${pinned}"
done <<<"$rows"

{
  echo
  echo "### llama.cpp engine fallbacks"
  echo
  echo "| Target | Latest lacked asset | Pinned tag used |"
  echo "| --- | --- | --- |"
  while IFS=$'\t' read -r target latest pinned; do
    [ -n "$target" ] || continue
    echo "| \`${target}\` | \`${latest}\` | \`${pinned}\` |"
  done <<<"$rows"
} >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
