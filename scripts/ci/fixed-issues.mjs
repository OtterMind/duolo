#!/usr/bin/env node
// Tells the people who reported an issue that a release fixed it (docs/feedback.md).
//
//   node scripts/ci/fixed-issues.mjs <tag>
//       Once the release is published (release-published.yml): the issues closed by the pull requests (and the
//       commits saying "Fixes #12") since the previous published release get "Fixed in v0.9.3" under them, and the
//       release notes a "Fixed" section. GitHub notifies whoever follows the issue. Only releases (vX.Y.Z) count: a
//       fix that went into a prerelease (v0.3.0-rc.1) is the release's. Running it again comments only where it
//       hasn't yet and adds those to the section, so a run that failed partway can be finished. An issue it can't comment on (locked, gone) is reported at the end; the
//       others are told all the same.
//
// Needs `git` with the history and tags fetched, and `gh` with GH_REPO and GH_TOKEN.

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** Marks the comment for one release, so an issue fixed again in a later one is told again. */
const commentMark = (tag) => `<!-- duolo-fixed-in ${tag} -->`;
const NOTES_MARK = "<!-- fixed -->";
const NOTES_END = "<!-- /fixed -->";

/** Issue numbers a commit message says it closes (`Fixes #12`, `closes: #3`, `Resolves #4, #5`). */
export function closedInMessage(message) {
  const found = new Set();
  for (const match of message.matchAll(/\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\b:?\s+((?:#\d+[\s,]*(?:and\s+)?)+)/gi)) {
    for (const ref of match[1].matchAll(/#(\d+)/g)) found.add(Number(ref[1]));
  }
  return [...found];
}

/** What reverting commits say they revert. */
const revertedBy = (message) => [...message.matchAll(/This reverts commit ([0-9a-f]{7,40})/g)].map((m) => m[1]);
const sameCommit = (a, b) => a.startsWith(b) || b.startsWith(a);
/** The issues a commit message itself says it closes. A revert's title quotes the commit it reverts
 *  (`Revert "Fixes #12"`), in its subject, a merge's body or a squash's list: what it undoes isn't what it fixes;
 *  what follows the quote, and other lines, are. A reapply (`Reapply "Fixes #12"`) brings back a fix: when the
 *  revert it undoes is in the range (`inRange`), the fix is counted where it is, by what stands; when it isn't (the
 *  fix and its revert came out in an earlier release, or were squashed into this commit), its title is the fix. */
function ownClosed(message, inRange) {
  const reapplies = revertedBy(message).some((sha) => !inRange(sha));
  return closedInMessage(message.replace(reapplies ? /\bRevert ".*"/g : /\b(?:Revert|Reapply) ".*"/g, ""));
}

/** Those of `items` that still stand: one stands unless one that stands reverts it (`reverts(a, b)`: a reverts b),
 *  so a revert of a revert gives back what it took, however deep. */
function standing(items, reverts) {
  const stands = new Map();
  const standsNow = (item) => {
    if (!stands.has(item)) {
      // A loop (sha prefixes alike) leaves things standing.
      stands.set(item, true);
      stands.set(item, !items.some((other) => other !== item && reverts(other, item) && standsNow(other)));
    }
    return stands.get(item);
  };
  return items.filter(standsNow);
}

/** The issues the `merges` fixed and that are still fixed at the end. A merge is a commit on the release's first-parent
 *  line, oldest first: `{ commits: [{ sha, message }], issues }`, with the commits it brought in (the commit itself
 *  first; a pull request's branch for a merge commit) and the issues its pull request closes. Reverting any of a
 *  merge's commits takes back all it fixed, and reverting the revert gives it back, at any depth; within a branch the
 *  same goes for its commits. "This reverts commit" naming a commit not in the range (one in an earlier release, or a
 *  branch's own revert, squashed) is just words. */
export function stillFixed(merges) {
  const revertsCommit = (a, b) => revertedBy(a.message).some((sha) => sameCommit(b.sha, sha));
  // What each merge's branch still holds: a revert it took back itself reverts nothing.
  const kept = new Map(merges.map((m) => [m, standing(m.commits, revertsCommit)]));
  const reverts = (a, b) => kept.get(a).some((c) => b.commits.some((d) => revertsCommit(c, d)));
  const inRange = (sha) => merges.some((m) => m.commits.some((c) => sameCommit(c.sha, sha)));
  const issues = new Set();
  for (const merge of standing(merges, reverts)) {
    const closed = kept.get(merge).flatMap((c) => ownClosed(c.message, inRange));
    for (const n of [...closed, ...merge.issues]) issues.add(n);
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

/** The section as it writes it: the list, then the end mark, or (a hand edit took it out) a blank line or the end.
 *  Anything else in it is a hand edit. */
const SECTION = /<!-- fixed -->\n## Fixed\n\n((?:- #\d+\n)+)(?:<!-- \/fixed -->\n?|(?=\n|$))/;

/** The release notes with a "Fixed" section listing `issues` and those it lists already; the rest as it is. A
 *  section edited by hand is left alone. */
export function withFixedSection(notes, issues) {
  const found = notes.match(SECTION);
  if (!found && notes.includes(NOTES_MARK)) return notes;
  const listed = [...(found?.[1] ?? "").matchAll(/#(\d+)/g)].map((m) => Number(m[1]));
  const all = [...new Set([...listed, ...issues])].sort((a, b) => a - b);
  if (!all.length) return notes;
  const next = `${NOTES_MARK}\n## Fixed\n\n${all.map((n) => `- #${n}`).join("\n")}\n${NOTES_END}\n`;
  return found ? notes.replace(SECTION, () => next) : `${notes.trimEnd()}\n\n${next}`;
}

export function commentFor(tag, url) {
  return `${commentMark(tag)}\nFixed in [${tag}](${url}). Duolo updates itself; restart it to get the fix.`;
}

const run = (program, args, options = {}) => execFileSync(program, args, { encoding: "utf8", ...options }).trim();
const gh = (...args) => run("gh", args);
const repo = () => process.env.GH_REPO || gh("repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner");

/** The previous published release in `tag`'s history; null for the first one. */
function previous(tag) {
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
  return publishedBefore(tags, tag, releases, inHistory)[0] ?? null;
}

/** The commits a first-parent commit brought in, itself first: a merge commit's branch too. */
function brought(sha) {
  const parents = run("git", ["rev-list", "--parents", "-n", "1", sha]).split(" ").slice(1);
  const range = parents.length > 1 ? [`${sha}^1..${sha}`] : ["-1", sha];
  return run("git", ["log", "--format=%H%x1f%B%x1e", ...range])
    .split("\x1e")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => {
      const [commitSha, message = ""] = entry.split("\x1f");
      return { sha: commitSha, message: message.trim() };
    });
}

/** Issues of this repository closed by the pull requests merged as the first-parent `shas` (oldest first) and those
 *  their commits name, less what was reverted later on. One lookup a pull request, not a commit. */
function closedBy(shas) {
  const [owner, name] = repo().split("/");
  const closing = (pull) => {
    const query = `query($owner: String!, $name: String!, $pull: Int!) { repository(owner: $owner, name: $name) {
      pullRequest(number: $pull) { closingIssuesReferences(first: 50) { nodes { number repository { nameWithOwner } } } } } }`;
    const answer = JSON.parse(gh("api", "graphql", "-f", `query=${query}`, "-F", `owner=${owner}`, "-F", `name=${name}`, "-F", `pull=${pull}`));
    const nodes = answer.data.repository.pullRequest?.closingIssuesReferences.nodes ?? [];
    return nodes.filter((i) => i.repository.nameWithOwner.toLowerCase() === `${owner}/${name}`.toLowerCase()).map((i) => i.number);
  };
  return stillFixed(
    shas.map((sha) => {
      const pulls = JSON.parse(gh("api", `repos/${owner}/${name}/commits/${sha}/pulls`)).filter((p) => p.merged_at);
      return { commits: brought(sha), issues: pulls.flatMap((p) => closing(p.number)) };
    }),
  );
}

/** Whether `number` is an issue of this repository, not a pull request; throws when there's none. */
function isIssue(number) {
  return !JSON.parse(gh("api", `repos/${repo()}/issues/${number}`)).pull_request;
}

function tell(tag) {
  const release = JSON.parse(gh("release", "view", tag, "--json", "isDraft,isPrerelease,url"));
  if (!isRelease(tag) || release.isDraft || release.isPrerelease) {
    console.log(`${tag} isn't a published release: nothing to tell`);
    return;
  }
  const before = previous(tag);
  const merges = run("git", ["rev-list", "--first-parent", "--reverse", before ? `${before}..${tag}` : tag]).split("\n").filter(Boolean);
  const issues = [];
  const failed = [];
  for (const issue of closedBy(merges)) {
    try {
      if (!isIssue(issue)) continue;
      issues.push(issue);
      const bodies = gh("api", `repos/${repo()}/issues/${issue}/comments`, "--paginate", "--jq", ".[].body");
      if (bodies.includes(commentMark(tag))) continue;
      gh("issue", "comment", String(issue), "--body", commentFor(tag, release.url));
    } catch (err) {
      failed.push(issue);
      console.error(`#${issue}: ${String(err.stderr || err.message).trim()}`);
    }
  }
  const notes = gh("release", "view", tag, "--json", "body", "--jq", ".body");
  const next = withFixedSection(notes, issues);
  if (next !== notes) {
    writeFileSync("fixed-notes.md", next);
    gh("release", "edit", tag, "--notes-file", "fixed-notes.md");
  }
  console.log(`${tag}: ${merges.length} merges since ${before ?? "the start"}, told ${issues.map((n) => `#${n}`).join(" ") || "nothing"}`);
  if (failed.length) {
    console.error(`couldn't tell ${failed.map((n) => `#${n}`).join(" ")}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [tag] = process.argv.slice(2);
  if (tag) tell(tag);
  else {
    console.error(readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1, 11).join("\n"));
    process.exit(2);
  }
}
