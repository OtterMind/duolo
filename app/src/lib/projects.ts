// 添加项目的几种方式，"添加项目"弹窗和首次打开页共用：
// 打开一个现有文件夹（不要求是 git 仓库）、在 ~/DuoloProjects 里新建文件夹、从 GitHub 克隆，
// 或者点这台 Mac 上找到的仓库。

import { useCallback, useEffect, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { api, type CloneProgress, type Repo } from "./api";
import { folderOnHost, fromUnc, hostCall, hosts, remoteProject, useHosts, whenConnected, type HostInfo } from "./hosts";
import { useT } from "../i18n";

export interface ProjectAdder {
  /** 常见代码目录里找到、还没添加的仓库。 */
  repos: Repo[];
  busy: boolean;
  /** 添加 `path` 指向的文件夹，成功时返回项目 id（出错时已经提示过，返回 null）。 */
  add(path: string, target?: string | null): Promise<string | null>;
  /** 弹出选文件夹的对话框再添加。 */
  choose(): Promise<string | null>;
  /** 新建文件夹 `name`（放在 `parent`，默认 ~/DuoloProjects）并加为项目。 */
  create(name: string, parent: string | null): Promise<string | null>;
  clone(url: string): Promise<string | null>;
  /** 正在克隆时的进度，不在克隆时为 null。 */
  cloning: CloneProgress | null;
  /** 取消正在进行的克隆。 */
  cancelClone(): void;
  /** The remote host projects are added on (a WSL distro), null for this computer. */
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
  const [repos, setRepos] = useState<Repo[]>([]);
  const [busy, setBusy] = useState(false);
  const [cloning, setCloning] = useState<CloneProgress | null>(null);

  const [host, setHost] = useState<string | null>(null);
  const [wslOffer, setWslOffer] = useState<{ path: string; distro: string } | null>(null);
  const hostChoices = useHosts().filter((h) => h.status.state === "connected");
  // A host that went away isn't where projects are added any more.
  const on = host && hostChoices.some((h) => h.id === host) ? host : null;

  const loadRepos = useCallback(
    () =>
      (on ? hostCall<Repo[]>(on, "discover_repos") : api.discoverRepos()).then(setRepos, () => setRepos([])),
    [on],
  );
  useEffect(() => void loadRepos(), [loadRepos]);

  const run = useCallback(
    async (job: () => Promise<string>): Promise<string | null> => {
      setBusy(true);
      try {
        const id = await job();
        await onAdded();
        void loadRepos();
        return id;
      } catch (err) {
        // 自己点的取消不算出错。
        if ((err as { code?: string } | null)?.code !== "cancelled") onError(err);
        return null;
      } finally {
        setBusy(false);
      }
    },
    [onAdded, onError, loadRepos],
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
      return run(async () =>
        on ? remoteProject(on, await api.hostCloneProject(on, url)) : api.cloneProject(url, setCloning),
      ).finally(() => setCloning(null));
    },
    [on, run],
  );
  const cancelClone = useCallback(
    () => void (on ? api.hostCancelClone(on) : api.cancelClone()),
    [on],
  );

  return {
    repos,
    busy,
    add,
    choose,
    create,
    clone,
    cloning,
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
    (host ? hostCall<string>(host, "projects_home") : api.projectsHome()).then(setDir, () => {});
  }, [host]);
  return dir;
}

/** Writes the home folder as `~`: `/Users/me` (macOS), `/home/me` (Linux), `C:\\Users\\me` (Windows). */
export const tildify = (path: string) =>
  path.replace(/^(?:\/Users\/[^/]+|\/home\/[^/]+|[a-z]:\\Users\\[^\\]+)(?=$|[\\/])/i, "~");
