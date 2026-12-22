import { describe, expect, it } from "vitest";
import { buildWorktreeDetails, joinWorktreePath } from "./worktreeInfo";

describe("joinWorktreePath", () => {
  it("joins posix and windows paths cleanly", () => {
    expect(joinWorktreePath("/work/tasks/12-fix", "api")).toBe("/work/tasks/12-fix/api");
    expect(joinWorktreePath("/work/tasks/12-fix/", "/web")).toBe("/work/tasks/12-fix/web");
    expect(joinWorktreePath("C:\\work\\tasks\\12-fix\\", "api")).toBe("C:\\work\\tasks\\12-fix\\api");
  });
});

describe("buildWorktreeDetails", () => {
  it("returns in-place directory details", () => {
    expect(
      buildWorktreeDetails({
        inPlace: true,
        worktree: "/Users/me/scratch",
        repo: "",
        base: "",
        branch: "",
      }),
    ).toEqual({
      kind: "inPlace",
      path: "/Users/me/scratch",
    });
  });

  it("returns single-repo details with repo fallback to project name", () => {
    expect(
      buildWorktreeDetails({
        inPlace: false,
        worktree: "/Users/me/.duolo/worktrees/app/5-auth",
        repo: "backend",
        base: "main",
        branch: "duolo/5-auth",
      }),
    ).toEqual({
      kind: "single",
      repo: "backend",
      base: "main",
      branch: "duolo/5-auth",
      path: "/Users/me/.duolo/worktrees/app/5-auth",
    });

    expect(
      buildWorktreeDetails(
        {
          inPlace: false,
          worktree: "/Users/me/.duolo/worktrees/Duolo/5-auth",
          repo: "",
          base: "main",
          branch: "duolo/5-auth",
        },
        "Duolo",
      ),
    ).toEqual({
      kind: "single",
      repo: "Duolo",
      base: "main",
      branch: "duolo/5-auth",
      path: "/Users/me/.duolo/worktrees/Duolo/5-auth",
    });
  });

  it("returns multi-repo root and per-checkout paths", () => {
    expect(
      buildWorktreeDetails({
        inPlace: false,
        worktree: "/Users/me/.duolo/worktrees/shop/9-checkout",
        repo: "api",
        base: "main",
        branch: "duolo/9-checkout",
        checkouts: [
          { name: "api", branch: "duolo/9-checkout", base: "main" },
          { name: "web", branch: "duolo/9-checkout", base: "release" },
        ],
      }),
    ).toEqual({
      kind: "multi",
      root: "/Users/me/.duolo/worktrees/shop/9-checkout",
      checkouts: [
        {
          name: "api",
          base: "main",
          branch: "duolo/9-checkout",
          path: "/Users/me/.duolo/worktrees/shop/9-checkout/api",
          primary: true,
        },
        {
          name: "web",
          base: "release",
          branch: "duolo/9-checkout",
          path: "/Users/me/.duolo/worktrees/shop/9-checkout/web",
          primary: false,
        },
      ],
    });
  });
});
