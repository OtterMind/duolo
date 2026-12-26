// The ways of adding a project, shared by the Add Project dialog and the welcome page: a folder already on this
// computer (a git repository or not, or several repositories as one project), a new folder in ~/DuoloProjects,
// or repositories cloned from GitHub.

import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { api, type CloneProgress, type Repo } from "./api";
import { folderOnHost, fromUnc, hostCall, hosts, remoteProject, useHosts, whenConnected, type HostInfo } from "./hosts";
import { useT } from "../i18n";

export interface ProjectAdder {
  busy: boolean;
  /** 添加 `path` 指向的文件夹，成功时返回项目 id（出错时已经提示过，返回 null）。 */
  add(path: string, target?: string | null): Promise<string | null>;
  /** 弹出选文件夹的对话框再添加。 */
  choose(): Promise<string | null>;
  /** Asks for a folder, without adding it: its path, or null when none was chosen. */
  pickFolder(): Promise<string | null>;
  /** The git repositories in `path` (the folder itself when it is one); null where they can't be looked for here. */
  scan(path: string): Promise<Repo[] | null>;
  /** 新建文件夹 `name`（放在 `parent`，默认 ~/DuoloProjects）并加为项目。 */
  create(name: string, parent: string | null): Promise<string | null>;
  clone(url: string): Promise<string | null>;
  /** Clones several repositories into the folder `group` under ~/DuoloProjects and adds it as one project. */
  cloneMany(urls: string[], group: string): Promise<string | null>;
  /** Which of several clones runs now (1-based), null when not cloning several. */
  cloneStep: { at: number; of: number } | null;
  /** Adds the first repository as a project and the others to it: one project whose tasks can change them all. */
  addTogether(paths: string[]): Promise<string | null>;
  /** 正在克隆时的进度，不在克隆时为 null。 */
  cloning: CloneProgress | null;
  /** The project being cloned: its folder's name, while cloning. */
  cloneName: string | null;
  /** 取消正在进行的克隆。 */
  cancelClone(): void;
  /** The remote host projects are added on (a WSL distro, a server), null for this computer. */
  host: string | null;
  setHost(host: string | null): void;
  /** Connected remote hosts to choose from; empty without any, and then nothing about hosts shows. */
  hostChoices: HostInfo[];
  /** A folder chosen on this computer that is in a WSL distro: asks whether to run it there. */
  wslOffer: { path: string; distro: string } | null;
  dismissWslOffer(): void;
  answerWslOffer(runInWsl: boolean): Promise<string | null>;
}

/** 克隆的每一步在整个进度条上占多少：下载占大头。 */
const PHASE_SPAN: Record<CloneProgress["phase"], [number, number]> = {
  connecting: [0, 0],
  preparing: [0, 5],
  receiving: [5, 85],
  resolving: [85, 95],
  checkingOut: [95, 100],
};

/** 整个克隆完成了百分之多少。 */
export function cloneOverall(p: CloneProgress): number {
  const [from, to] = PHASE_SPAN[p.phase];
  return Math.round(from + ((to - from) * (p.percent ?? 0)) / 100);
}

export function useProjectAdder(onAdded: () => Promise<unknown>, onError: (err: unknown) => void): ProjectAdder {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [cloning, setCloning] = useState<CloneProgress | null>(null);
  const [cloneStep, setCloneStep] = useState<{ at: number; of: number } | null>(null);
  const [cloneName, setCloneName] = useState<string | null>(null);

  const [host, setHost] = useState<string | null>(null);
  const [wslOffer, setWslOffer] = useState<{ path: string; distro: string } | null>(null);
  const hostChoices = useHosts().filter((h) => h.status.state === "connected");
  // A host that went away isn't where projects are added any more.
  const on = host && hostChoices.some((h) => h.id === host) ? host : null;

  const run = useCallback(
    async (job: () => Promise<string>): Promise<string | null> => {
      setBusy(true);
      try {
        const id = await job();
        await onAdded();
        return id;
      } catch (err) {
        // 自己点的取消不算出错。
        if ((err as { code?: string } | null)?.code !== "cancelled") onError(err);
        return null;
      } finally {
        setBusy(false);
      }
    },
    [onAdded, onError],
  );

  /** Adds `path` on the remote host `target`: a path in its distro, or a Windows one through the mounted drive. */
  const addOn = useCallback(
    (target: string, path: string) =>
      run(async () => {
        const linux = await folderOnHost(target, path);
        return remoteProject(target, await hostCall<string>(target, "add_project", { path: linux }));
      }),
    [run],
  );
  const add = useCallback(
    (path: string, target = on) => {
      // A folder in a WSL distro chosen on this computer: much faster run there, so ask first.
      const unc = fromUnc(path);
      if (unc && target?.toLowerCase() !== `wsl:${unc.distro.toLowerCase()}`) {
        setWslOffer({ path, distro: unc.distro });
        return Promise.resolve(null);
      }
      return target ? addOn(target, path) : run(() => api.addProject(path));
    },
    [on, addOn, run],
  );
  const answerWslOffer = useCallback(
    async (runInWsl: boolean) => {
      const offer = wslOffer;
      setWslOffer(null);
      if (!offer) return null;
      if (!runInWsl) return run(() => api.addProject(offer.path));
      const target = `wsl:${offer.distro}`;
      try {
        if (!hosts().some((h) => h.id === target)) await api.hostAddWsl(offer.distro);
        await whenConnected(target);
      } catch (err) {
        onError(err);
        return null;
      }
      return addOn(target, offer.path);
    },
    [wslOffer, run, addOn, onError],
  );
  const choose = useCallback(async () => {
    const chosen = await openDialog({ directory: true, title: t("addProject.open") });
    return typeof chosen === "string" ? add(chosen) : null;
  }, [add, t]);
  const pickFolder = useCallback(async () => {
    const chosen = await openDialog({ directory: true, title: t("addProject.pickOther") });
    return typeof chosen === "string" ? chosen : null;
  }, [t]);
  // A remote host's folders are named as this computer sees them: looked for once added, not here.
  const scan = useCallback(
    (path: string) => (on ? Promise.resolve(null) : api.folderRepos(path).catch(() => null)),
    [on],
  );
  const create = useCallback(
    (name: string, parent: string | null) =>
      run(async () =>
        on
          ? remoteProject(on, await hostCall<string>(on, "create_project_folder", { name, parent }))
          : api.createProjectFolder(name, parent),
      ),
    [on, run],
  );
  const clone = useCallback(
    (url: string) => {
      setCloning({ phase: "connecting", percent: null, detail: "" });
      setCloneName(repoNameOf(url));
      return run(() => api.cloneProject(url, setCloning)).finally(() => {
        setCloning(null);
        setCloneName(null);
      });
    },
    [run],
  );
  const cloneMany = useCallback(
    (urls: string[], group: string) => {
      setCloning({ phase: "connecting", percent: null, detail: "" });
      setCloneName(group);
      return run(async () => {
        let first = "";
        for (const [i, url] of urls.entries()) {
          setCloneStep({ at: i + 1, of: urls.length });
          setCloning({ phase: "connecting", percent: null, detail: "" });
          const path = await api.cloneIntoGroup(url, group, setCloning);
          first ||= path;
        }
        // The folder the clones went into: the first one's parent, `/` or `\` alike.
        return api.addProject(first.replace(/[\\/][^\\/]+$/, ""));
      }).finally(() => {
        setCloning(null);
        setCloneStep(null);
        setCloneName(null);
      });
    },
    [run],
  );
  const addTogether = useCallback(
    (paths: string[]) =>
      run(async () => {
        const id = await api.addProject(paths[0]);
        for (const path of paths.slice(1)) await api.addExistingRepo(id, path);
        return id;
      }),
    [run],
  );
  const cancelClone = useCallback(() => void api.cancelClone(), []);

  return {
    busy,
    add,
    choose,
    pickFolder,
    scan,
    create,
    clone,
    cloneMany,
    cloneStep,
    addTogether,
    cloning,
    cloneName,
    cancelClone,
    host: on,
    setHost,
    hostChoices,
    wslOffer,
    dismissWslOffer: () => setWslOffer(null),
    answerWslOffer,
  };
}

/** 新建文件夹和克隆默认放在哪里（完整路径）；on a remote `host`, its own. */
export function useProjectsHome(host: string | null = null) {
  const [dir, setDir] = useState("");
  useEffect(() => {
    let current = true;
    const ask = () => {
      (host ? hostCall<string>(host, "projects_home") : api.projectsHome()).then((d) => current && setDir(d), () => {});
    };
    ask();
    // Changed in Settings, or picked by Duolo at its first start, while the form is there.
    const unlisten = host ? null : listen("storage-changed", ask);
    return () => {
      current = false;
      void unlisten?.then((stop) => stop());
    };
  }, [host]);
  return dir;
}

/** Writes the home folder as `~`: `/Users/me` (macOS), `/home/me` (Linux), `C:\\Users\\me` (Windows). */
export const tildify = (path: string) =>
  path.replace(/^(?:\/Users\/[^/]+|\/home\/[^/]+|[a-z]:\\Users\\[^\\]+)(?=$|[\\/])/i, "~");

/** The folder git clones `url` into (`duolo_git::repo_name_from_url`): its last part, a trailing `/` and `.git` left out. */
export function repoNameOf(url: string): string {
  return url.trim().replace(/\/+$/, "").replace(/\.git$/, "").split(/[/:]/).pop() ?? "";
}

/** What the Add Project box holds: repository URLs (one a line), a folder's path, or the name of a new project. */
export type AddPlan =
  | { kind: "empty" }
  | { kind: "clone"; urls: string[] }
  | { kind: "folder"; path: string }
  | { kind: "scratch"; name: string }
  /** Several lines that are not all URLs. */
  | { kind: "mixed" };

const URL_LIKE = /^(?:(?:https?|ssh|git|file):\/\/\S+|[\w.-]+@[\w.-]+:\S+|[\w-]+(?:\.[\w-]+)+(?::\d+)?(?:\/[^\s/]+){2,}\/?)$/i;
const PATH_LIKE = /^(?:\/|[a-z]:[\\/]|\\\\)/i;

/** Reads the Add Project box: a URL without its scheme (`github.com/owner/repo`) is cloned over https. */
export function addPlanOf(text: string): AddPlan {
  const lines = text.split(/\s*\n\s*/).map((l) => l.trim()).filter(Boolean);
  if (lines.length === 0) return { kind: "empty" };
  if (lines.every((l) => URL_LIKE.test(l))) {
    return { kind: "clone", urls: lines.map((l) => (/^[\w-]+(?:\.[\w-]+)+(?::\d+)?\//.test(l) ? `https://${l}` : l)) };
  }
  if (lines.length > 1) return { kind: "mixed" };
  if (PATH_LIKE.test(lines[0])) return { kind: "folder", path: lines[0] };
  return { kind: "scratch", name: lines[0] };
}

/**
 * The name of a project cloned from several repositories: their owner when they share one (`acme/api`, `acme/web` →
 * `acme`; not for local `file://` ones), else the start their names share (`shop-api`, `shop-web` → `shop`), else the first one's with `-workspace`.
 */
export function groupNameOf(urls: string[]): string {
  const parts = urls.map((u) => u.trim().replace(/\/+$/, "").replace(/\.git$/, "").split(/[/:]/).filter(Boolean));
  // A local clone's parent folder is no owner.
  const owners = parts.map((p, i) => (p.length >= 3 && !/^file:/i.test(urls[i].trim()) ? p[p.length - 2] : ""));
  const owner = owners[0];
  if (owner && !owner.includes(".") && !owner.includes("@") && owners.every((o) => o.toLowerCase() === owner.toLowerCase())) {
    return owner;
  }
  const names = urls.map(repoNameOf);
  const words = names.map((n) => n.split(/[-_.]/));
  const shared: string[] = [];
  for (let i = 0; words.every((w) => i < w.length - 1 && w[i].toLowerCase() === words[0][i].toLowerCase()); i++) {
    shared.push(words[0][i]);
  }
  return shared.length ? shared.join("-") : `${names[0]}-workspace`;
}
