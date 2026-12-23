#!/usr/bin/env node
// Static workflow guardrails for issue #227:
//   - every action `uses:` is pinned to a 40-char SHA and its version comment
//     matches that pinned commit (exact release tag or `branch @ YYYY-MM-DD`);
//   - every job has a positive `timeout-minutes`;
//   - setup-node reads the runtime from `.nvmrc` (no explicit node-version);
//   - remaining `-latest` runners are on the documented short-lived allowlist.
//
// The action-comment check uses the GitHub API for the few unique pins in the
// repo. Set GH_TOKEN (CI provides the workflow token) to avoid anonymous rate
// limits and fail on network errors instead of silently passing.

import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'

const dir = '.github/workflows'
const files = readdirSync(dir)
  .filter((f) => f.endsWith('.yml') || f.endsWith('.yaml'))
  .sort()

const errors = []
const fail = (msg) => errors.push(msg)

// Short-lived PR/automation jobs may follow GitHub's `-latest` labels; release
// and cache-warming workflows must pin an explicit image. Keep this list in
// sync with docs/SECURITY_POSTURE.md when a new `-latest` use is deliberate.
const ALLOWED_LATEST = new Map([
  ['agent-sandbox-e2e.yml:changes', 'ubuntu-latest'],
  ['dependabot-automerge.yml:evaluate', 'ubuntu-latest'],
  ['dependabot-automerge.yml:sweep', 'ubuntu-latest'],
  ['engine-e2e.yml:changes', 'ubuntu-latest'],
  ['engine-e2e.yml:engine-e2e', 'ubuntu-latest'],
  ['feed-health.yml:check', 'ubuntu-latest'],
  ['injection-e2e.yml:changes', 'ubuntu-latest'],
  ['injection-e2e.yml:injection-e2e', 'ubuntu-latest'],
  ['labeler.yml:release-label', 'ubuntu-latest'],
  ['notify-platforms.yml:changes', 'ubuntu-latest'],
  ['notify-platforms.yml:windows', 'windows-latest'],
  ['notify-platforms.yml:android', 'ubuntu-latest'],
  ['plugin-tests.yml:changes', 'ubuntu-latest'],
  ['plugin-tests.yml:speech', 'ubuntu-latest'],
  ['pr-automation-trigger.yml:signal', 'ubuntu-latest'],
  ['version-bump-autofix.yml:autofix', 'ubuntu-latest'],
  ['version-bump.yml:check', 'ubuntu-latest'],
])

function jobBlocks(lines) {
  let jobsAt = lines.indexOf('jobs:')
  if (jobsAt === -1) return []
  const starts = []
  for (let i = jobsAt + 1; i < lines.length; i++) {
    const line = lines[i]
    const m = line.match(/^  ([A-Za-z0-9_-]+):\s*$/)
    if (m) starts.push({ name: m[1], start: i })
    else if (line && !line.startsWith(' ')) break
  }
  return starts.map((s, idx) => {
    let end = idx + 1 < starts.length ? starts[idx + 1].start : lines.length
    for (let i = s.start + 1; i < end; i++) {
      if (lines[i] && !lines[i].startsWith(' ')) {
        end = i
        break
      }
    }
    return { name: s.name, lines: lines.slice(s.start, end) }
  })
}

// --- static checks ---------------------------------------------------------
const pins = []
for (const file of files) {
  const text = readFileSync(join(dir, file), 'utf8')
  const lines = text.split('\n')
  const jobs = jobBlocks(lines)

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]
    const uses = line.match(/uses:\s*([^\s#]+)(?:\s+#\s*(.*))?$/)
    if (uses && !uses[1].startsWith('./')) {
      const at = uses[1].lastIndexOf('@')
      if (at === -1) {
        fail(`${file}:${i + 1}: action ref has no @ref: ${uses[1]}`)
      } else {
        const action = uses[1].slice(0, at)
        const ref = uses[1].slice(at + 1)
        if (!/^[0-9a-f]{40}$/.test(ref)) {
          fail(`${file}:${i + 1}: action ${action} is not pinned to a 40-char SHA: ${ref}`)
        } else {
          pins.push({ file, line: i + 1, action, ref, comment: (uses[2] || '').trim() })
        }
      }
    }
    if (/^\s*node-version\s*:/.test(line)) {
      fail(`${file}:${i + 1}: hardcoded node-version — use node-version-file: .nvmrc`)
    }
    const nv = line.match(/^\s*node-version-file:\s*['"]?([^'"\s]+)['"]?\s*$/)
    if (nv && nv[1] !== '.nvmrc') {
      fail(`${file}:${i + 1}: node-version-file must be .nvmrc (got ${nv[1]})`)
    }
  }

  if (jobs.length === 0 && text.includes('jobs:')) {
    // No job-shaped blocks found: keep the error visible rather than passing.
    fail(`${file}: could not parse jobs`)
  }
  for (const job of jobs) {
    const timeout = job.lines.find((l) => /^    timeout-minutes:/.test(l))
    const value = timeout && timeout.match(/^    timeout-minutes:\s*(\d+)\s*$/)?.[1]
    if (!value || Number(value) <= 0) {
      fail(`${file}: job ${job.name} is missing a positive timeout-minutes`)
    }
    const runsOn = job.lines.find((l) => /^    runs-on:/.test(l))
    if (runsOn && runsOn.includes('-latest')) {
      const label = runsOn.replace(/^    runs-on:\s*/, '').trim()
      const key = `${file}:${job.name}`
      if (ALLOWED_LATEST.get(key) !== label) {
        fail(
          `${file}: job ${job.name} uses ${label} without a documented allowlist entry (update scripts/check-workflows.mjs and docs/SECURITY_POSTURE.md)`,
        )
      }
    }
  }
}

// --- action version-comment check -----------------------------------------
const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN || ''
const apiHeaders = {
  Accept: 'application/vnd.github+json',
  'User-Agent': 'openpal-workflow-guard',
  ...(token ? { Authorization: `Bearer ${token}` } : {}),
}
const cache = new Map()

async function getJson(path) {
  const res = await fetch(`https://api.github.com${path}`, { headers: apiHeaders })
  if (!res.ok) {
    throw new Error(`GitHub API ${path} returned ${res.status}`)
  }
  return res.json()
}

async function tagCommit(repo, tag) {
  const key = `tag:${repo}@${tag}`
  if (!cache.has(key)) {
    cache.set(
      key,
      (async () => {
        const ref = await getJson(`/repos/${repo}/git/ref/tags/${encodeURIComponent(tag)}`)
        let obj = ref.object
        if (obj.type === 'tag') {
          const annotated = await getJson(`/repos/${repo}/git/tags/${obj.sha}`)
          obj = annotated.object
        }
        return obj.sha
      })(),
    )
  }
  return cache.get(key)
}

async function commitDate(repo, sha) {
  const key = `commit:${repo}@${sha}`
  if (!cache.has(key)) {
    cache.set(
      key,
      (async () => {
        const commit = await getJson(`/repos/${repo}/commits/${sha}`)
        return (commit.commit?.committer?.date || commit.commit?.author?.date || '').slice(0, 10)
      })(),
    )
  }
  return cache.get(key)
}

async function checkPin(pin) {
  const { file, line, action, ref, comment } = pin
  const repo = action.split('/').slice(0, 2).join('/')
  const where = `${file}:${line} (${action})`
  if (!comment) {
    fail(`${where}: missing version comment (expected # vX.Y.Z or # branch @ YYYY-MM-DD)`)
    return
  }
  const exact = comment.match(/^v\d+\.\d+\.\d+$/)
  const branchDate = comment.match(/^([A-Za-z0-9._/-]+) @ (\d{4}-\d{2}-\d{2})$/)
  if (exact) {
    let sha
    try {
      sha = await tagCommit(repo, comment)
    } catch (e) {
      fail(`${where}: could not resolve tag ${comment}: ${e.message}`)
      return
    }
    if (sha !== ref) {
      fail(`${where}: comment ${comment} points at ${sha}, but the pinned SHA is ${ref}`)
    }
  } else if (branchDate) {
    let date
    try {
      date = await commitDate(repo, ref)
    } catch (e) {
      fail(`${where}: could not resolve commit ${ref}: ${e.message}`)
      return
    }
    if (date !== branchDate[2]) {
      fail(`${where}: comment says ${branchDate[2]}, but the pinned commit is dated ${date}`)
    }
  } else {
    fail(`${where}: unrecognized version comment "${comment}" (expected vX.Y.Z or branch @ YYYY-MM-DD)`)
  }
}

if (errors.length === 0) {
  await Promise.all(pins.map(checkPin))
}

if (errors.length > 0) {
  console.error(`Workflow checks failed (${errors.length}):`)
  for (const e of errors) console.error(`  - ${e}`)
  process.exit(1)
}

console.log(`Workflow checks passed: ${files.length} workflows, ${pins.length} pinned action uses.`)
