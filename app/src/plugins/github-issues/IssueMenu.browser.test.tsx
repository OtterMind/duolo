import { expect, it } from "vitest";
import { looksLikeIssueLink } from "./IssueMenu";

it("recognizes pasted GitHub and GitLab issue links without intercepting ordinary prompts", () => {
  expect(looksLikeIssueLink("https://github.com/acme/shop/issues/8")).toBe(true);
  expect(looksLikeIssueLink("https://gitlab.com/acme/shop/-/issues/8#note_4")).toBe(true);
  expect(looksLikeIssueLink("http://localhost:8929/acme/tools/shop/-/work_items/8")).toBe(true);
  expect(looksLikeIssueLink("#8")).toBe(false);
  expect(looksLikeIssueLink("Fix https://gitlab.com/acme/shop/-/work_items/8")).toBe(false);
});
