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

test("puts a Fixed section in the notes once, and adds to it when run again", () => {
  const notes = withFixedSection("## What's Changed\n* thing\n", [3, 4]);
  assert.equal(notes, "## What's Changed\n* thing\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4\n<!-- /fixed -->\n");
  assert.equal(withFixedSection(notes, [3, 4]), notes);
  assert.equal(withFixedSection("notes", []), "notes");
  // A run that couldn't tell #5, run again; and notes written below the section stay.
  const edited = `${notes}\nThanks to everyone who reported these.\n`;
  assert.equal(
    withFixedSection(edited, [4, 5]),
    "## What's Changed\n* thing\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4\n- #5\n<!-- /fixed -->\n\nThanks to everyone who reported these.\n",
  );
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

/** A first-parent commit with no branch: a squash merge or a direct commit. */
const one = (sha, message, issues = []) => ({ commits: [{ sha, message }], issues });

test("takes back what a revert undid, and gives it back when the revert is reverted", () => {
  const fix = one("aaa1111", "Fixes #12");
  const fixByPull = one("ddd4444", "Export orders (#30)", [13]);
  const revert = one("bbb2222", 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.');
  assert.deepEqual(stillFixed([fix, fixByPull]), [12, 13]);
  assert.deepEqual(stillFixed([fix, revert, fixByPull]), [13]);
  const reapply = one("ccc3333", 'Reapply "Fixes #12"\n\nThis reverts commit bbb2222.');
  assert.deepEqual(stillFixed([fix, revert, reapply]), [12]);
  const fixedAgain = one("eee5555", "Fix #12 another way\n\nFixes #12");
  assert.deepEqual(stillFixed([fix, revert, fixedAgain]), [12]);
});

test("reverting a merged branch takes back what any of its commits fixed", () => {
  const merged = {
    commits: [
      { sha: "e000001", message: "Merge pull request #30 from me/export" },
      { sha: "b000001", message: "Export orders" },
      { sha: "b000002", message: "Handle empty orders\n\nFixes #14" },
    ],
    issues: [12],
  };
  assert.deepEqual(stillFixed([merged]), [12, 14]);
  // GitHub's Revert button: a branch whose commit reverts the merge commit.
  const revertPull = {
    commits: [
      { sha: "e000002", message: "Merge pull request #31 from me/revert-30-export" },
      { sha: "f000001", message: 'Revert "Merge pull request #30 from me/export"\n\nThis reverts commit e000001.' },
    ],
    issues: [],
  };
  assert.deepEqual(stillFixed([merged, revertPull]), []);
  assert.deepEqual(stillFixed([merged, one("f000002", "This reverts commit b000002.")]), []);
});

test("a revert of something outside the range, or within the same branch, is just words", () => {
  const squashed = one("d000001", "Fix export (#40)\n\n* Try a fix\n* Revert try\n\nThis reverts commit 1234567.\n\nFixes #15", [16]);
  assert.deepEqual(stillFixed([squashed]), [15, 16]);
  const branch = {
    commits: [
      { sha: "e000003", message: "Merge pull request #41 from me/fix" },
      { sha: "b000003", message: "Try a fix\n\nFixes #17" },
      { sha: "b000004", message: 'Revert "Try a fix"\n\nThis reverts commit b000003.' },
      { sha: "b000005", message: "Fix it properly\n\nFixes #18" },
    ],
    issues: [],
  };
  assert.deepEqual(stillFixed([branch]), [18]);
});

test("a revert of a fix in an earlier release fixes nothing, but what it says it fixes itself counts", () => {
  assert.deepEqual(stillFixed([one("bbb2222", 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.')]), []);
  assert.deepEqual(stillFixed([one("bbb2223", 'Revert "Fixes #12" (#31)\n\nThis reverts commit aaa1111.')]), []);
  const own = one("bbb2224", 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.\n\nFixes #20');
  assert.deepEqual(stillFixed([own]), [20]);
});

test("reverts of reverts count at any depth, in a branch too", () => {
  const fix = one("aaa1111", "Fixes #12");
  const revert = one("bbb2222", 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.');
  const reapply = one("ccc3333", 'Reapply "Fixes #12"\n\nThis reverts commit bbb2222.');
  const again = one("ddd4444", 'Revert "Reapply "Fixes #12""\n\nThis reverts commit ccc3333.');
  const back = one("eee5555", 'Reapply "Revert "Reapply "Fixes #12"""\n\nThis reverts commit ddd4444.');
  assert.deepEqual(stillFixed([fix, revert, reapply, again]), []);
  assert.deepEqual(stillFixed([fix, revert, reapply, again, back]), [12]);
  // As `git log` lists a branch: newest first.
  const branch = {
    commits: [
      { sha: "e000004", message: "Merge pull request #42 from me/fix" },
      { sha: "b000008", message: 'Reapply "Try a fix"\n\nThis reverts commit b000007.' },
      { sha: "b000007", message: 'Revert "Try a fix"\n\nThis reverts commit b000006.' },
      { sha: "b000006", message: "Try a fix\n\nFixes #19" },
    ],
    issues: [],
  };
  assert.deepEqual(stillFixed([branch]), [19]);
});

test("a revert's title quoted in a merge's body or a squash's list isn't a fix", () => {
  const fix = one("aaa1111", "Fixes #12");
  const revertPull = {
    commits: [
      { sha: "e000005", message: 'Merge pull request #31 from me/revert-12\n\nRevert "Fixes #12"' },
      { sha: "f000005", message: 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.' },
    ],
    issues: [],
  };
  assert.deepEqual(stillFixed([fix, revertPull]), []);
  const squashed = one("f000006", 'Undo the fix (#32)\n\n* Revert "Fixes #12"\n\nThis reverts commit aaa1111.\n\nFixes #20');
  assert.deepEqual(stillFixed([fix, squashed]), [20]);
  assert.deepEqual(stillFixed([squashed]), [20]);
});

test("a branch that reverts a fix and then puts it back reverts nothing", () => {
  const fix = one("aaa1111", "Fixes #12");
  const branch = {
    commits: [
      { sha: "e000006", message: "Merge pull request #33 from me/try" },
      { sha: "b000010", message: 'Reapply "Fixes #12"\n\nThis reverts commit b000009.' },
      { sha: "b000009", message: 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.' },
    ],
    issues: [],
  };
  assert.deepEqual(stillFixed([fix, branch]), [12]);
});

test("a reapply of a fix taken back in an earlier release fixes it again", () => {
  assert.deepEqual(stillFixed([one("ccc3333", 'Reapply "Fixes #12"\n\nThis reverts commit bbb2222.')]), [12]);
});

test("keeps what follows a Fixed section whose end mark was taken out, and leaves one edited by hand", () => {
  const noEnd = "Notes\n\n<!-- fixed -->\n## Fixed\n\n- #3\n\nThanks!\n";
  assert.equal(withFixedSection(noEnd, [4]), "Notes\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4\n<!-- /fixed -->\n\nThanks!\n");
  const edited = "Notes\n\n<!-- fixed -->\n## Fixed in this release\n\n- #3 (crash)\n";
  assert.equal(withFixedSection(edited, [4]), edited);
});

test("a reapply counts on its own only when the revert it undoes isn't in the range", () => {
  const fix = one("aaa1111", "Fixes #12");
  // A branch that took the fix back and put it back, then the fix reverted again on the main line.
  const branch = {
    commits: [
      { sha: "e000007", message: "Merge pull request #34 from me/try" },
      { sha: "b000012", message: 'Reapply "Fixes #12"\n\nThis reverts commit b000011.' },
      { sha: "b000011", message: 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.' },
    ],
    issues: [],
  };
  const revertAgain = one("f000007", 'Revert "Fixes #12"\n\nThis reverts commit aaa1111.');
  assert.deepEqual(stillFixed([fix, branch, revertAgain]), []);
  // The same branch squashed: its own revert isn't in the range any more.
  const squashed = one(
    "f000008",
    'Try (#35)\n\n* Revert "Fixes #12"\n\nThis reverts commit aaa1111.\n\n* Reapply "Fixes #12"\n\nThis reverts commit b000011.',
  );
  assert.deepEqual(stillFixed([fix, squashed]), [12]);
});

test("leaves a list edited by hand as it is", () => {
  const edited = "Notes\n\n<!-- fixed -->\n## Fixed\n\n- #3 (crash)\n- #4\n<!-- /fixed -->\n";
  assert.equal(withFixedSection(edited, [5]), edited);
  const partly = "Notes\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4 (crash)\n";
  assert.equal(withFixedSection(partly, [5]), partly);
});

test("marks the comment with its release, so a later fix is told again", () => {
  assert.match(commentFor("v1.2.0", "https://example.com"), /<!-- duolo-fixed-in v1\.2\.0 -->/);
  assert.doesNotMatch(commentFor("v1.2.0", "https://example.com"), /duolo-fixed-in v1\.0\.0/);
});
