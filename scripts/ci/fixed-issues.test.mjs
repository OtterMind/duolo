import assert from "node:assert/strict";
import { test } from "node:test";

import {
  closedInMessage,
  commentFor,
  earlierReleases,
  isRelease,
  publishedBefore,
  stillFixed,
  withFixedSection,
} from "./fixed-issues.mjs";

test("reads the issues a commit message closes", () => {
  assert.deepEqual(closedInMessage("fix(app): keep the draft\n\nFixes #12"), [12]);
  assert.deepEqual(closedInMessage("Closes: #3\nresolves #4, #5 and #6"), [3, 4, 5, 6]);
  assert.deepEqual(closedInMessage("See #7; fixed-width fonts #8"), []);
});

test("puts a Fixed section in the notes once", () => {
  const notes = withFixedSection("## What's Changed\n* thing\n", [3, 4]);
  assert.equal(notes, "## What's Changed\n* thing\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4\n");
  assert.equal(withFixedSection(notes, [3, 4]), notes);
  assert.equal(withFixedSection("notes", []), "notes");
  assert.match(commentFor("v0.9.3", "https://github.com/OtterMind/duolo/releases/tag/v0.9.3"), /Fixed in \[v0\.9\.3\]/);
});

test("counts from earlier releases only, newest first", () => {
  const tags = ["v0.2.9", "v0.3.0-rc.1", "v0.2.10", "v0.3.0", "v0.1.0", "v0.2.10-beta"];
  assert.deepEqual(earlierReleases(tags, "v0.3.0"), ["v0.2.10", "v0.2.9", "v0.1.0"]);
  assert.deepEqual(earlierReleases(tags, "v0.3.0-rc.2"), ["v0.2.10", "v0.2.9", "v0.1.0"]);
  assert.deepEqual(earlierReleases(tags, "v0.1.0"), []);
  assert.equal(isRelease("v1.2.3"), true);
  assert.equal(isRelease("v1.2.3-rc.1"), false);
});

test("counts only from published releases in this tag's history", () => {
  const tags = ["v1.0.0", "v1.1.0", "v1.0.1", "v1.2.0"];
  const releases = [
    { tagName: "v1.0.0", isDraft: false, isPrerelease: false },
    { tagName: "v1.0.1", isDraft: false, isPrerelease: false },
    { tagName: "v1.1.0", isDraft: true, isPrerelease: false },
  ];
  const inHistory = (t) => t !== "v1.0.1";
  assert.deepEqual(publishedBefore(tags, "v1.2.0", releases, inHistory), ["v1.0.0"]);
});

test("takes back what a revert undid, and gives it back when the revert is reverted", () => {
  const fix = { sha: "aaa1111", message: "Fixes #12", issues: [] };
  const fixByPull = { sha: "ddd4444", message: "Export orders (#30)", issues: [13] };
  const revert = { sha: "bbb2222", message: 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.', issues: [] };
  assert.deepEqual(stillFixed([fix, fixByPull]), [12, 13]);
  assert.deepEqual(stillFixed([fix, revert, fixByPull]), [13]);
  const reapply = { sha: "ccc3333", message: 'Reapply "Fixes #12"\n\nThis reverts commit bbb2222.', issues: [] };
  assert.deepEqual(stillFixed([fix, revert, reapply]), [12]);
  const fixedAgain = { sha: "eee5555", message: "Fix #12 another way\n\nFixes #12", issues: [] };
  assert.deepEqual(stillFixed([fix, revert, fixedAgain]), [12]);
});
