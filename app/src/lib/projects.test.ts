import { expect, it } from "vitest";
import { addPlanOf, groupNameOf, tildify } from "./projects";

it("writes the home folder as ~ on every system", () => {
  expect(tildify("/Users/me/DuoloProjects")).toBe("~/DuoloProjects");
  expect(tildify("/home/me/code/shop")).toBe("~/code/shop");
  expect(tildify("C:\\Users\\me\\DuoloProjects")).toBe("~\\DuoloProjects");
  expect(tildify("/Users/me")).toBe("~");
  expect(tildify("D:\\code\\shop")).toBe("D:\\code\\shop");
  expect(tildify("/srv/home/me")).toBe("/srv/home/me");
});

it("reads the Add Project box as URLs to clone, a folder, or a new project's name", () => {
  expect(addPlanOf("  \n ")).toEqual({ kind: "empty" });
  expect(addPlanOf("git.corp.example:8443/tools/team/sub/service.git")).toEqual({
    kind: "clone", urls: ["https://git.corp.example:8443/tools/team/sub/service.git"],
  });
  expect(addPlanOf("notes")).toEqual({ kind: "scratch", name: "notes" });
  expect(addPlanOf("/Users/me/code/shop")).toEqual({ kind: "folder", path: "/Users/me/code/shop" });
  expect(addPlanOf("C:\\code\\shop")).toEqual({ kind: "folder", path: "C:\\code\\shop" });
  expect(addPlanOf("https://github.com/acme/api\n\n git@github.com:acme/web.git \ngithub.com/acme/docs")).toEqual({
    kind: "clone",
    urls: ["https://github.com/acme/api", "git@github.com:acme/web.git", "https://github.com/acme/docs"],
  });
  expect(addPlanOf("https://github.com/acme/api\nnotes")).toEqual({ kind: "mixed" });
});

it("names a project cloned from several repositories after their owner or the start of their names", () => {
  expect(groupNameOf(["https://github.com/acme/api", "git@github.com:Acme/web.git"])).toBe("acme");
  expect(groupNameOf(["https://github.com/a/shop-api", "https://github.com/b/shop-web"])).toBe("shop");
  expect(groupNameOf(["https://github.com/a/my-shop-api", "https://github.com/b/my-shop-web"])).toBe("my-shop");
  expect(groupNameOf(["https://github.com/a/api", "https://github.com/b/web"])).toBe("api-workspace");
  expect(groupNameOf(["https://github.com/api", "https://github.com/web"])).toBe("api-workspace");
  expect(groupNameOf(["file:///tmp/remotes/api.git", "file:///tmp/remotes/web.git"])).toBe("api-workspace");
});
