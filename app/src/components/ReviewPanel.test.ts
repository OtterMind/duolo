import { describe, expect, it } from "vitest";

import css from "../styles.css?raw";
import panel from "./ReviewPanel.tsx?raw";

/** The declarations of the rule written with exactly `selector`, e.g. `{ top: "auto" }`. */
function rule(selector: string): Record<string, string> {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const found = css.match(new RegExp(`(?:^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`, "m"));
  if (!found) return {};
  return Object.fromEntries(
    found[1]
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .split(";")
      .map((d) => d.split(":").map((s) => s.trim()))
      .filter(([name, value]) => name && value)
      .map(([name, ...value]) => [name, value.join(":")]),
  );
}

describe("review panel footer", () => {
  // The footer sits at the window's bottom edge, which clips everything below it: a menu opening downward from the
  // Re-review button was drawn off screen, so clicking the button seemed to do nothing.
  it("opens the reviewer menu upward, inside the panel", () => {
    expect(panel).toMatch(/className="review-foot"[\s\S]*<div className="dropdown-anchor">[\s\S]*<ReviewerPicker/);
    expect(rule(".dropdown").top).toBeDefined();
    const menu = rule(".review-foot .dropdown");
    expect(menu.top).toBe("auto");
    expect(menu.bottom).toBeDefined();
    expect(menu.left).toBeDefined();
    expect(menu.right).toBeDefined();
    expect(menu.width).toBe("auto");
    // Placed against the footer, not the button, so it spans the panel wherever the button is.
    expect(rule(".review-foot").position).toBe("relative");
    expect(rule(".review-foot .dropdown-anchor").position).toBe("static");
  });

  it("says why when no agent can review", () => {
    expect(panel).toContain('t("review.noReviewers")');
  });
});
