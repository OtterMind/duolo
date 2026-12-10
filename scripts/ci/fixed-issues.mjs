#!/usr/bin/env node
// Which issues each release fixed (docs/feedback.md), for "fixed in 0.9.3" notices in Duolo.
//
//   node scripts/ci/fixed-issues.mjs collect <tag> <out.json>
//       The issues closed by the pull requests (and the commits saying "Fixes #12") since the latest earlier release
//       that has a fixed-issues.json, added to that file: { version: 1, fixed: { "12": "0.9.3", ... } }. Cumulative,
//       so a Duolo that skipped versions still finds its issues. Only releases (vX.Y.Z) count: a fix that went into
//       a prerelease (v0.3.0-rc.1) is the release's. release.yml attaches it to the draft.
//   node scripts/ci/fixed-issues.mjs publish <tag>
//       Once the release is published (release-published.yml): "Fixed in v0.9.3" under each issue it fixed, and a
//       "Fixed" section in its notes. Both are skipped when already there, so running it again changes nothing.
//
// Needs `git` with the tags fetched and `gh` with GH_REPO and GH_TOKEN.

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** How many issues the file keeps: the newest fixes win. */
export const KEEP = 1000;
const COMMENT_MARK = "<!-- duolo-fixed-in -->";
const NOTES_MARK = "<!-- fixed -->";

/** Issue numbers a commit message says it closes (`Fixes #12`, `closes: #3`, `Resolves #4, #5`). */
export function closedInMessage(message) {
  const found = new Set();
  for (const match of message.matchAll(/\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\b:?\s+((?:#\d+[\s,]*(?:and\s+)?)+)/gi)) {
    for (const ref of match[1].matchAll(/#(\d+)/g)) found.add(Number(ref[1]));
  }
  return [...found];
}

/** `previous` with `issues` fixed in `version` added; an issue keeps the version that fixed it first. Past `keep`,
 *  the fixes of the oldest versions go, so this version's always stay. */
export function merge(previous, issues, version, keep = KEEP) {
  const fixed = { ...(previous?.fixed ?? {}) };
  for (const issue of issues) fixed[issue] ??= version;
  const kept = Object.entries(fixed)
    .sort(([a, x], [b, y]) => compareVersions(y, x) || Number(b) - Number(a))
    .slice(0, keep);
  return { version: 1, fixed: Object.fromEntries(kept) };
}

/** Negative when version `a` (`1.2.3`) comes before `b`. */
export function compareVersions(a, b) {
  const [x, y] = [a, b].map((v) => v.split(/[-+]/)[0].split(".").map(Number));
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d) return d;
  }
  return 0;
}

/** The issues the `commits` (oldest first: `{ sha, message, issues }`, `issues` from their pull requests) fixed and
 *  that are still fixed at the end: a revert takes back what the reverted commit fixed, and reverting the revert
 *  gives it back. A revert's own message, which quotes the reverted one, fixes nothing. */
export function stillFixed(commits) {
  const reverted = (message) => message.match(/This reverts commit ([0-9a-f]{7,40})/)?.[1];
  const find = (sha) => commits.find((c) => c.sha.startsWith(sha) || sha.startsWith(c.sha));
  const active = new Map();
  const undoes = new Map();
  for (const commit of commits) {
    const target = reverted(commit.message);
    if (target) {
      const undone = find(target);
      if (undone) {
        active.set(undone.sha, false);
        undoes.set(commit.sha, undone.sha);
        const restored = undoes.get(undone.sha);
        if (restored) active.set(restored, true);
      }
      continue;
    }
    active.set(commit.sha, true);
  }
  const issues = new Set();
  for (const commit of commits) {
    if (!active.get(commit.sha)) continue;
    for (const n of [...closedInMessage(commit.message), ...commit.issues]) issues.add(n);
  }
  return [...issues].sort((a, b) => a - b);
}

/** Of the `releases` (`{ tagName, isDraft, isPrerelease }`), the published, final ones among `tags` that came
 *  before `tag` in its history (`inHistory`), newest first. */
export function publishedBefore(tags, tag, releases, inHistory) {
  const published = new Set(releases.filter((r) => !r.isDraft && !r.isPrerelease).map((r) => r.tagName));
  return earlierReleases(tags, tag).filter((t) => published.has(t) && inHistory(t));
}

/** A release's tag, not a prerelease's: `v1.2.3`. */
export function isRelease(tag) {
  return /^v\d+\.\d+\.\d+$/.test(tag);
}

/** The releases before `tag`, newest first, from all tags. */
export function earlierReleases(tags, tag) {
  const key = (t) => t.slice(1).split(".").map(Number);
  const older = (a, b) => {
    const [x, y] = [key(a), key(b)];
    for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] < y[i];
    return false;
  };
  const current = tag.replace(/-.*$/, "");
  return tags
    .filter((t) => isRelease(t) && older(t, current))
    .sort((a, b) => (older(a, b) ? 1 : older(b, a) ? -1 : 0));
}

/** The issues `file` says `version` fixed, oldest number first. */
export function fixedIn(file, version) {
  return Object.entries(file.fixed).filter(([, v]) => v === version).map(([n]) => Number(n)).sort((a, b) => a - b);
}

/** The release notes with a "Fixed" section listing `issues`, or as they are when it is there already. */
export function withFixedSection(notes, issues) {
  if (!issues.length || notes.includes(NOTES_MARK)) return notes;
  const list = issues.map((n) => `- #${n}`).join("\n");
  return `${notes.trimEnd()}\n\n${NOTES_MARK}\n## Fixed\n\n${list}\n`;
}

export function commentFor(tag, url) {
  return `${COMMENT_MARK}\nFixed in [${tag}](${url}). Duolo updates itself; restart it to get the fix.`;
}

const run = (program, args, options = {}) => execFileSync(program, args, { encoding: "utf8", ...options }).trim();
const gh = (...args) => run("gh", args);
const repo = () => process.env.GH_REPO || gh("repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner");

/** A release's fixed-issues.json; null when the release or the file isn't there (anything else is an error, so a
 *  network hiccup can't silently start the list over). */
function releaseFile(tag) {
  try {
    return JSON.parse(execFileSync("gh", ["release", "download", tag, "-p", "fixed-issues.json", "-O", "-"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }));
  } catch (err) {
    const said = String(err.stderr ?? err.message);
    if (/no assets match|release not found|not found/i.test(said)) return null;
    throw err;
  }
}

/** How many earlier releases to look through for a fixed-issues.json. */
const LOOK_BACK = 20;

/** Where to count from: the latest earlier release with a fixed-issues.json, and that file. When none of the recent
 *  ones has one (the first release with this script), the previous release and an empty list. */
function base(tag) {
  const tags = run("git", ["tag", "--list", "v*"]).split("\n").filter(Boolean);
  const releases = JSON.parse(gh("release", "list", "--limit", "500", "--json", "tagName,isDraft,isPrerelease"));
  const inHistory = (earlier) => {
    try {
      execFileSync("git", ["merge-base", "--is-ancestor", earlier, tag]);
      return true;
    } catch {
      return false;
    }
  };
  const earlier = publishedBefore(tags, tag, releases, inHistory);
  for (const release of earlier.slice(0, LOOK_BACK)) {
    const file = releaseFile(release);
    if (file) return { tag: release, file };
  }
  return { tag: earlier[0] ?? null, file: null };
}

/** Issues of this repository closed by the pull requests that brought in `commits` (oldest first) and those the
 *  commits name, less what was reverted later on. */
function closedBy(commits) {
  const [owner, name] = repo().split("/");
  const byPull = new Map();
  const closing = (pull) => {
    if (byPull.has(pull)) return byPull.get(pull);
    const query = `query($owner: String!, $name: String!, $pull: Int!) { repository(owner: $owner, name: $name) {
      pullRequest(number: $pull) { closingIssuesReferences(first: 50) { nodes { number repository { nameWithOwner } } } } } }`;
    const answer = JSON.parse(gh("api", "graphql", "-f", `query=${query}`, "-F", `owner=${owner}`, "-F", `name=${name}`, "-F", `pull=${pull}`));
    const nodes = answer.data.repository.pullRequest?.closingIssuesReferences.nodes ?? [];
    const issues = nodes.filter((i) => i.repository.nameWithOwner.toLowerCase() === `${owner}/${name}`.toLowerCase()).map((i) => i.number);
    byPull.set(pull, issues);
    return issues;
  };
  return stillFixed(
    commits.map((sha) => {
      const message = run("git", ["log", "-1", "--format=%B", sha]);
      const pulls = JSON.parse(gh("api", `repos/${owner}/${name}/commits/${sha}/pulls`)).filter((p) => p.merged_at);
      // A revert's pull request still names the issues of what it reverts.
      const issues = /This reverts commit/.test(message) ? [] : pulls.flatMap((p) => closing(p.number));
      return { sha, message, issues };
    }),
  );
}

function collect(tag, out) {
  const version = tag.replace(/^v/, "");
  const { tag: before, file: earlier } = base(tag);
  const commits = run("git", ["rev-list", "--reverse", before ? `${before}..${tag}` : tag]).split("\n").filter(Boolean);
  const issues = closedBy(commits);
  const file = merge(earlier, issues, version);
  writeFileSync(out, `${JSON.stringify(file, null, 2)}\n`);
  console.log(`${tag}: ${commits.length} commits since ${before ?? "the start"}, fixed ${issues.map((n) => `#${n}`).join(" ") || "nothing"}`);
}

function publish(tag) {
  const version = tag.replace(/^v/, "");
  const release = JSON.parse(gh("release", "view", tag, "--json", "isDraft,isPrerelease"));
  if (!isRelease(tag) || release.isDraft || release.isPrerelease) {
    console.log(`${tag} isn't a published release: nothing to tell`);
    return;
  }
  const file = releaseFile(tag);
  if (!file) {
    console.log(`${tag} has no fixed-issues.json`);
    return;
  }
  const issues = fixedIn(file, version);
  const url = gh("release", "view", tag, "--json", "url", "--jq", ".url");
  for (const issue of issues) {
    const bodies = gh("api", `repos/${repo()}/issues/${issue}/comments`, "--paginate", "--jq", ".[].body");
    if (bodies.includes(COMMENT_MARK)) continue;
    gh("issue", "comment", String(issue), "--body", commentFor(tag, url));
  }
  const notes = gh("release", "view", tag, "--json", "body", "--jq", ".body");
  const next = withFixedSection(notes, issues);
  if (next !== notes) {
    writeFileSync("fixed-notes.md", next);
    gh("release", "edit", tag, "--notes-file", "fixed-notes.md");
  }
  console.log(`${tag}: ${issues.length} issues told`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [command, tag, out] = process.argv.slice(2);
  if (command === "collect" && tag && out) collect(tag, out);
  else if (command === "publish" && tag) publish(tag);
  else {
    console.error(readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1, 12).join("\n"));
    process.exit(2);
  }
}
