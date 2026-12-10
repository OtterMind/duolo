#!/usr/bin/env node
// Which issues each release fixed (docs/feedback.md), for "fixed in 0.9.3" notices in Duolo.
//
//   node scripts/ci/fixed-issues.mjs collect <tag> <out.json>
//       The issues closed by the pull requests (and the commits saying "Fixes #12") between the previous v* tag and
//       <tag>, added to the previous release's fixed-issues.json: { version: 1, fixed: { "12": "0.9.3", ... } }.
//       Cumulative, so a Duolo that skipped versions still finds its issues. release.yml attaches it to the draft.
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

/** `previous` with `issues` fixed in `version` added; an issue keeps the version that fixed it first. */
export function merge(previous, issues, version, keep = KEEP) {
  const fixed = { ...(previous?.fixed ?? {}) };
  for (const issue of issues) fixed[issue] ??= version;
  const numbers = Object.keys(fixed).map(Number).sort((a, b) => b - a).slice(0, keep);
  return { version: 1, fixed: Object.fromEntries(numbers.map((n) => [n, fixed[n]])) };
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

function previousTag(tag) {
  try {
    return run("git", ["describe", "--tags", "--abbrev=0", "--match", "v*", `${tag}^`]);
  } catch {
    return null;
  }
}

/** Issues of this repository closed by the pull requests that brought in `commits`, and those the commits name. */
function closedBy(commits) {
  const [owner, name] = repo().split("/");
  const issues = new Set();
  const pulls = new Set();
  for (const sha of commits) {
    for (const n of closedInMessage(run("git", ["log", "-1", "--format=%B", sha]))) issues.add(n);
    const found = JSON.parse(gh("api", `repos/${owner}/${name}/commits/${sha}/pulls`));
    for (const pull of found) if (pull.merged_at) pulls.add(pull.number);
  }
  for (const pull of pulls) {
    const query = `query($owner: String!, $name: String!, $pull: Int!) { repository(owner: $owner, name: $name) {
      pullRequest(number: $pull) { closingIssuesReferences(first: 50) { nodes { number repository { nameWithOwner } } } } } }`;
    const answer = JSON.parse(gh("api", "graphql", "-f", `query=${query}`, "-F", `owner=${owner}`, "-F", `name=${name}`, "-F", `pull=${pull}`));
    for (const issue of answer.data.repository.pullRequest?.closingIssuesReferences.nodes ?? []) {
      if (issue.repository.nameWithOwner.toLowerCase() === `${owner}/${name}`.toLowerCase()) issues.add(issue.number);
    }
  }
  return [...issues];
}

function previousFile(tag) {
  if (!tag) return null;
  try {
    return JSON.parse(gh("release", "download", tag, "-p", "fixed-issues.json", "-O", "-"));
  } catch {
    return null;
  }
}

function collect(tag, out) {
  const version = tag.replace(/^v/, "");
  const before = previousTag(tag);
  const commits = run("git", ["rev-list", before ? `${before}..${tag}` : tag]).split("\n").filter(Boolean);
  const issues = closedBy(commits);
  const file = merge(previousFile(before), issues, version);
  writeFileSync(out, `${JSON.stringify(file, null, 2)}\n`);
  console.log(`${tag}: ${commits.length} commits since ${before ?? "the start"}, fixed ${issues.map((n) => `#${n}`).join(" ") || "nothing"}`);
}

function publish(tag) {
  const version = tag.replace(/^v/, "");
  let file;
  try {
    file = JSON.parse(gh("release", "download", tag, "-p", "fixed-issues.json", "-O", "-"));
  } catch {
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
