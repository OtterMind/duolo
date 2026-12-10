import assert from "node:assert/strict";
import { test } from "node:test";

import { closedInMessage, commentFor, fixedIn, merge, withFixedSection } from "./fixed-issues.mjs";

test("reads the issues a commit message closes", () => {
  assert.deepEqual(closedInMessage("fix(app): keep the draft\n\nFixes #12"), [12]);
  assert.deepEqual(closedInMessage("Closes: #3\nresolves #4, #5 and #6"), [3, 4, 5, 6]);
  assert.deepEqual(closedInMessage("See #7; fixed-width fonts #8"), []);
});

test("adds this version's fixes to the earlier ones, first version wins", () => {
  const before = { version: 1, fixed: { 10: "0.9.2", 11: "0.9.2" } };
  const after = merge(before, [11, 12], "0.9.3");
  assert.deepEqual(after, { version: 1, fixed: { 10: "0.9.2", 11: "0.9.2", 12: "0.9.3" } });
  assert.deepEqual(fixedIn(after, "0.9.3"), [12]);
  assert.deepEqual(merge(null, [5], "0.1.0"), { version: 1, fixed: { 5: "0.1.0" } });
  assert.deepEqual(Object.keys(merge(after, [13], "0.9.4", 2).fixed), ["12", "13"]);
});

test("puts a Fixed section in the notes once", () => {
  const notes = withFixedSection("## What's Changed\n* thing\n", [3, 4]);
  assert.equal(notes, "## What's Changed\n* thing\n\n<!-- fixed -->\n## Fixed\n\n- #3\n- #4\n");
  assert.equal(withFixedSection(notes, [3, 4]), notes);
  assert.equal(withFixedSection("notes", []), "notes");
  assert.match(commentFor("v0.9.3", "https://github.com/OtterMind/duolo/releases/tag/v0.9.3"), /Fixed in \[v0\.9\.3\]/);
});
