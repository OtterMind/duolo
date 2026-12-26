import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { CircleCheck, Download, FolderGit2, FolderOpen, Github, Lock, Search, Square, SquareCheck, Upload, X } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { errorMessage, useT } from "../i18n";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";
import { api, type AccountRepo, type CloneProgress, type Repo } from "../lib/api";
import { folderName } from "../lib/format";
import { isSsh } from "../lib/remoteLinks";
import {
  addPlanOf, cloneOverall, groupNameOf, repoNameOf, tildify, useProjectsHome, type AddPlan, type ProjectAdder,
} from "../lib/projects";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

interface Props {
  adder: ProjectAdder;
  onAdded(id: string): void;
  /** The sidebar dialog stays mounted while hidden. The welcome page uses the same form inline. */
  visible?: boolean;
  onClose?(): void;
  /** A folder dropped on the window: opens with it chosen, its repositories listed. Applied when `n` changes. */
  start?: { path: string; n: number };
  /** What the button says, whatever the project is made from. */
  finishLabel?: string;
  /** Show a clickable dropzone at the top instead of the footer Open Folder button (used in Onboarding). */
  dropzone?: boolean;
  /** A drag is hovering over the window; highlights the dropzone when shown. */
  dragging?: boolean;
}

/** A folder chosen to add. `repos`: null while looked for, or where they can't be looked for (a remote host). */
interface Picked {
  path: string;
  repos: Repo[] | null;
  /** Chosen on this computer (dropped or picked), whichever host projects are added on. */
  here: boolean;
  /** Keep the drop confirmation open until the user explicitly dismisses it. */
  dropped?: boolean;
}

const trimSlash = (p: string) => p.replace(/[\\/]+$/, "");
/** The folder is itself one git repository. */
const isRepo = (f: Picked) => f.repos?.length === 1 && trimSlash(f.repos[0].path) === trimSlash(f.path);

/**
 * Add a project from one box: paste repository URLs (one a line, several make one project) to clone them, type a
 * name to start an empty one, or choose or drop a folder already on this computer. The line under the box says what
 * will happen before anything is made.
 */
export function AddProject({ adder, onAdded, visible = true, onClose, start, finishLabel, dropzone = false, dragging = false }: Props) {
  const t = useT();
  const [text, setText] = useState("");
  // Folders chosen or dropped; several repositories make one project.
  const [folders, setFolders] = useState<Picked[]>([]);
  const [group, setGroup] = useState("");
  const [parent, setParent] = useState<string | null>(null);
  const [github, setGithub] = useState(false);
  const home = useProjectsHome(adder.host);
  const dialog = useRef<HTMLDivElement>(null);
  const outside = useRef(false);
  const formRef = useRef<HTMLFormElement>(null);
  useModalFocus(dialog, visible && !!onClose);
  // A disconnected remote host must not silently redirect a pending addition to this computer.
  useEffect(() => setFolders([]), [adder.host]);
  useEffect(() => {
    if (visible) formRef.current?.querySelector<HTMLElement>("textarea:not([readonly]), .add-primary")?.focus();
  }, [visible, folders.length === 0, adder.wslOffer]);

  // Each request owns its result. Reopening the same form changes where that result should land.
  const pending = useRef<Promise<string | null> | null>(null);
  const destination = useRef(onAdded);
  useLayoutEffect(() => {
    if (visible) destination.current = onAdded;
  }, [visible, onAdded]);
  const submit = async (request: Promise<string | null>) => {
    pending.current = request;
    const id = await request;
    if (pending.current !== request) return;
    pending.current = null;
    if (!id) return;
    setText("");
    setFolders([]);
    setGroup("");
    setParent(null);
    setGithub(false);
    destination.current(id);
  };

  /** Adds a chosen folder to those listed: one that isn't a repository is added on its own. */
  const pick = async (path: string, here: boolean) => {
    setGithub(false);
    const chosen: Picked = { path, repos: null, here };
    setFolders((had) => (had.length && had.every(isRepo) ? [...had.filter((f) => f.path !== path), chosen] : [chosen]));
    const repos = await adder.scan(path);
    const found = { ...chosen, repos: repos ?? (adder.host && !here ? null : []) };
    setFolders((had) => {
      const next = had.map((f) => (f.path === path ? found : f));
      return isRepo(found) ? next : next.filter((f) => f.path === path);
    });
  };
  // A dropped folder.
  const started = useRef(start?.n);
  useEffect(() => {
    if (!start || start.n === started.current) return;
    started.current = start.n;
    setFolders([{ path: start.path, repos: null, here: true, dropped: true }]);
    void api.folderRepos(start.path).then(
      (repos) => setFolders((had) => had.map((f) => (f.path === start.path ? { ...f, repos } : f))),
      () => setFolders((had) => had.map((f) => (f.path === start.path ? { ...f, repos: [] } : f))),
    );
  }, [start]);

  if (!visible) return null;
  const plan: AddPlan = folders.length ? { kind: "empty" } : addPlanOf(text);
  const urls = plan.kind === "clone" ? plan.urls : [];
  const groupName = group.trim() || (urls.length > 1 ? groupNameOf(urls) : "");
  const where = tildify(parent ?? home);
  // A Windows folder is joined with `\`, a folder in WSL or on macOS / Linux with `/`.
  const sep = where.includes("\\") && !where.includes("/") ? "\\" : "/";
  const cloneHere = plan.kind === "clone" && !!adder.host;
  const ready =
    !adder.busy &&
    (folders.length > 0
      ? folders.every((f) => f.repos !== null || (adder.host && !f.here))
      : plan.kind === "folder" || plan.kind === "scratch" || (plan.kind === "clone" && !cloneHere && (urls.length === 1 || !!groupName)));
  const finish = () => {
    if (!ready) return;
    if (folders.length > 1) void submit(adder.addTogether(folders.map((f) => f.path)));
    else if (folders.length === 1) {
      const f = folders[0];
      // One dropped on the window is on this computer, whatever host was chosen.
      void submit(adder.add(f.path, f.here ? null : undefined));
    } else if (plan.kind === "folder") void submit(adder.add(plan.path));
    else if (plan.kind === "scratch") void submit(adder.create(plan.name, adder.host ? null : parent));
    else if (plan.kind === "clone") {
      void submit(urls.length > 1 ? adder.cloneMany(urls, groupName) : adder.clone(urls[0]));
    }
  };
  const canAddMore = folders.length > 0 && folders.every(isRepo);
  const pickFromDialog = async () => {
    const path = await adder.pickFolder();
    if (path) await pick(path, !adder.host);
  };
  const label =
    finishLabel ??
    (plan.kind === "clone" ? t("addProject.cloneAction") : plan.kind === "scratch" ? t("addProject.createAction") : t("addProject.add"));
  /** Adds or takes away one of the user's GitHub repositories from the URLs in the box. */
  const toggleUrl = (url: string) => {
    const had = urls.some((u) => sameUrl(u, url));
    const rest = urls.filter((u) => !sameUrl(u, url));
    setText((had ? rest : [...rest, url]).join("\n"));
  };

  const form = (
    <form
      ref={formRef}
      className="add-project"
      onSubmit={(e) => {
        e.preventDefault();
        finish();
      }}
    >
      {dropzone && (
        <button
          type="button"
          className={`dropzone onboard-drop ${dragging ? "is-over" : ""}`}
          disabled={adder.busy || !!adder.cloning}
          onClick={() => void pickFromDialog()}
        >
          <Upload size={18} strokeWidth={1.75} />
          <span>{canAddMore ? t("onboard.dropAnother") : t("onboard.dropOrChoose")}</span>
        </button>
      )}

      {folders.length > 0 ? (
        <div className="add-box add-folders">
          {folders.map((f) => (
            <div key={f.path} className="add-folder">
              {isRepo(f) ? <FolderGit2 {...ICON} className="dim" /> : <FolderOpen {...ICON} className="dim" />}
              <span className="repo-name">{folderName(f.path)}</span>
              <span className="meta ellipsis grow">{tildify(f.path)}</span>
              {!adder.busy && (
                <button
                  type="button"
                  className="icon-btn"
                  title={t("addProject.removeUrl")}
                  onClick={() => setFolders(folders.filter((g) => g !== f))}
                >
                  <X size={13} strokeWidth={1.75} />
                </button>
              )}
            </div>
          ))}
        </div>
      ) : (
        <textarea
          className={`add-box add-input ${urls.length ? "mono" : ""}`}
          readOnly={adder.busy}
          rows={Math.min(6, Math.max(1, text.split("\n").length))}
          value={text}
          placeholder={adder.host ? t("addProject.inputPlaceholderHost") : t("addProject.inputPlaceholder")}
          aria-label={t("addProject.title")}
          spellCheck={false}
          // One URL a line, as pasted: a long one scrolls sideways rather than wrapping into what looks like two.
          wrap="off"
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (composing(e.nativeEvent)) {
              if (e.key === "Enter") e.preventDefault();
              return;
            }
            // Enter adds; Shift+Enter starts another line for another URL.
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              finish();
            }
          }}
        />
      )}

      <AddHint
        adder={adder}
        plan={plan}
        folders={folders}
        urls={urls}
        group={group}
        setGroup={setGroup}
        groupName={groupName}
        place={(name) => `${where}${sep}${name}`}
        cloneHome={(name) => `${tildify(home)}${sep}${name}`}
        dropzone={dropzone}
        onChangeLocation={() =>
          void openDialog({ directory: true, title: t("addProject.chooseLocation") }).then(
            (dir) => typeof dir === "string" && setParent(dir),
          )
        }
      />

      {github && !adder.host && folders.length === 0 && <GithubRepos chosen={urls} onToggle={toggleUrl} />}

      {adder.cloning && adder.cloneStep && (
        <span className="meta">{t("addProject.cloneStep", { at: adder.cloneStep.at, of: adder.cloneStep.of })}</span>
      )}
      {adder.cloning && <CloneProgressRow progress={adder.cloning} onCancel={adder.cancelClone} />}

      <div className="add-foot">
        {!adder.cloning && (
          <>
            {!dropzone && (
              <button
                type="button"
                className="link-btn"
                disabled={adder.busy}
                onClick={() => void pickFromDialog()}
              >
                <FolderOpen size={13} strokeWidth={1.75} />
                {canAddMore ? t("addProject.addFolder") : t("addProject.open")}
              </button>
            )}
            {!adder.host && folders.length === 0 && (
              <button type="button" className="link-btn" disabled={adder.busy} onClick={() => setGithub(!github)}>
                <Github size={13} strokeWidth={1.75} />
                {t("addProject.fromGithub")}
              </button>
            )}
          </>
        )}
        <HostChoice adder={adder} />
        <span className="grow" />
        {adder.cloning ? (
          onClose && (
            <button type="button" className="btn add-primary" onClick={onClose}>
              {t("addProject.background")}
            </button>
          )
        ) : (
          <button type="submit" className="btn primary add-primary" disabled={!ready}>
            {adder.busy ? <span className="status status-running" /> : label}
          </button>
        )}
      </div>
    </form>
  );
  if (!onClose) return form;
  const hasDrop = folders.some((folder) => folder.dropped);
  return (
    <div
      className="scrim panel-scrim"
      onMouseDown={(e) => {
        outside.current = e.target === e.currentTarget;
        if (outside.current && hasDrop) e.preventDefault();
      }}
      onClick={(e) => !hasDrop && outside.current && e.target === e.currentTarget && onClose()}
      onKeyDown={(e) => e.key === "Escape" && !composing(e.nativeEvent) && onClose()}
    >
      <div ref={dialog} tabIndex={-1} className="dialog add-project-dialog" role="dialog" aria-label={t("addProject.title")}>
        <div className="add-head">
          <h2>{t("addProject.title")}</h2>
          <button type="button" className="icon-btn" title={t("common.collapse")} onClick={onClose}>
            <X size={15} strokeWidth={1.75} />
          </button>
        </div>
        {adder.wslOffer ? <WslOffer adder={adder} distro={adder.wslOffer.distro} submit={submit} /> : form}
      </div>
    </div>
  );
}

/** The line under the box: what will be made from what is in it, and where. */
function AddHint({ adder, plan, folders, urls, group, setGroup, groupName, place, cloneHome, dropzone, onChangeLocation }: {
  adder: ProjectAdder;
  plan: AddPlan;
  folders: Picked[];
  urls: string[];
  group: string;
  setGroup(group: string): void;
  groupName: string;
  /** Where a new project named so goes. */
  place(name: string): string;
  /** Where a clone named so goes. */
  cloneHome(name: string): string;
  dropzone: boolean;
  onChangeLocation(): void;
}) {
  const t = useT();
  if (folders.length > 1) {
    return <p className="meta add-hint">{t("addProject.foldersTogether", { count: folders.length })}</p>;
  }
  if (folders.length === 1) {
    const f = folders[0];
    const text =
      f.repos === null ? t(f.here || !adder.host ? "addProject.reposScanning" : "addProject.reposLater")
      : isRepo(f) ? t("addProject.folderIsRepo")
      : f.repos.length === 0 ? t("addProject.noRepos")
      : t("addProject.folderRepos", { count: f.repos.length, names: f.repos.map((r) => r.name).join(", ") });
    return <p className="meta add-hint">{text}</p>;
  }
  if (plan.kind === "empty") {
    return (
      <p className="meta add-hint">
        {adder.host ? t("addProject.inputHintHost") : dropzone ? t("onboard.inputHint") : t("addProject.inputHint")}
      </p>
    );
  }
  if (plan.kind === "mixed") return <p className="meta add-hint is-warn">{t("addProject.hintMixed")}</p>;
  if (plan.kind === "folder") return <p className="meta add-hint">{t("addProject.hintFolder")}</p>;
  if (plan.kind === "scratch") {
    return (
      <div className="add-hint">
        <div className="add-form-row">
          <span className="meta ellipsis grow" title={place(plan.name)}>{t("addProject.hintNew", { path: place(plan.name) })}</span>
          {/* The folder picker shows this computer's folders; on a remote host it goes in its own projects folder. */}
          {!adder.host && (
            <button type="button" className="link-btn" disabled={adder.busy} onClick={onChangeLocation}>
              {t("addProject.changeLocation")}
            </button>
          )}
        </div>
      </div>
    );
  }
  // Cloning shows its progress from this computer; on a remote host, start from scratch and use git there.
  if (adder.host) return <p className="meta add-hint is-warn">{t("addProject.cloneHereOnly")}</p>;
  if (urls.length === 1) {
    return (
      <div className="add-hint">
        <span className="meta">{t("addProject.hintClone", { path: cloneHome(repoNameOf(urls[0])) })}</span>
        <CloneRows adder={adder} urls={urls} />
      </div>
    );
  }
  return (
    <div className="add-hint">
      <div className="add-form-row">
        <span className="meta">{t("addProject.hintCloneMany", { count: urls.length })}</span>
        <input
          className="text-input add-group"
          readOnly={adder.busy}
          value={group}
          placeholder={groupName}
          aria-label={t("addProject.name")}
          spellCheck={false}
          onChange={(e) => setGroup(e.target.value)}
        />
      </div>
      <span className="meta ellipsis" title={cloneHome(groupName)}>{t("addProject.place", { path: cloneHome(groupName) })}</span>
      <CloneRows adder={adder} urls={urls} />
    </div>
  );
}

/** While cloning: each repository and how far it is. */
function CloneRows({ adder, urls }: { adder: ProjectAdder; urls: string[] }) {
  if (!adder.cloning) return null;
  return (
    <div className="add-repos">
      {urls.map((url, i) => (
        <div key={url} className="add-repo">
          <FolderGit2 size={14} strokeWidth={1.75} className="dim" />
          <span className="repo-name">{repoNameOf(url)}</span>
          <span className="meta ellipsis grow">{url}</span>
          <CloneState adder={adder} index={i} />
        </div>
      ))}
    </div>
  );
}

/** Where projects are added: this computer or a connected host. Shown only with a host to choose. */
function HostChoice({ adder }: { adder: ProjectAdder }) {
  const t = useT();
  if (adder.hostChoices.length === 0) return null;
  return (
    <label className="add-host">
      <span className="meta">{t("addProject.runsOn")}</span>
      <select
        className="text-input"
        value={adder.host ?? ""}
        disabled={adder.busy}
        onChange={(e) => adder.setHost(e.target.value || null)}
      >
        <option value="">{t("addProject.thisComputer")}</option>
        {adder.hostChoices.map((h) => (
          <option key={h.id} value={h.id}>
            {t(isSsh(h.id) ? "host.badgeSsh" : "host.badge", { name: h.name })}
          </option>
        ))}
      </select>
    </label>
  );
}

const sameUrl = (a: string, b: string) => {
  const norm = (u: string) => u.trim().replace(/\/+$/, "").replace(/\.git$/, "").toLowerCase();
  return norm(a) === norm(b);
};

/** The signed-in user's GitHub repositories, asked for once when opened; searched and ticked here. */
function GithubRepos({ chosen, onToggle }: { chosen: string[]; onToggle(url: string): void }) {
  const t = useT();
  const [list, setList] = useState<AccountRepo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  useEffect(() => {
    let live = true;
    api.githubRepos().then(
      (repos) => live && setList(repos),
      (err) => live && setError(errorMessage(t, err)),
    );
    return () => { live = false; };
  }, []);
  const q = query.trim().toLowerCase();
  const shown = (list ?? []).filter((r) => !q || r.host?.toLowerCase().includes(q) || r.name.toLowerCase().includes(q) || r.description.toLowerCase().includes(q));
  return (
    <div className="github-repos">
      {error ? (
        <div className="meta add-empty" role="alert">{error}</div>
      ) : list === null ? (
        <div className="meta add-empty"><span className="status status-running" /> {t("addProject.githubLoading")}</div>
      ) : (
        <>
          <div className="menu-search">
            <Search size={14} strokeWidth={1.75} />
            <input
              value={query}
              placeholder={t("addProject.githubSearch")}
              aria-label={t("addProject.githubSearch")}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
            />
          </div>
          <div className="github-list">
            {shown.length === 0 && <div className="meta add-empty">{t("addProject.githubEmpty")}</div>}
            {shown.map((r) => {
              const on = chosen.some((u) => sameUrl(u, r.url));
              return (
                <button
                  type="button"
                  key={r.url}
                  className={`repo ${on ? "is-on" : ""}`}
                  role="checkbox"
                  aria-checked={on}
                  title={r.description || r.url}
                  onClick={() => onToggle(r.url)}
                >
                  {on ? <SquareCheck size={14} strokeWidth={1.75} /> : <Square size={14} strokeWidth={1.75} className="dim" />}
                  <span className="repo-name">{r.name}</span>
                  {r.host && <span className="meta">{r.host}</span>}
                  {r.private && <Lock size={12} strokeWidth={1.75} className="dim" />}
                  <span className="meta ellipsis">{r.description}</span>
                </button>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}

/** A repository's place in the clones: done, cloning now (how far), or waiting. */
function CloneState({ adder, index }: { adder: ProjectAdder; index: number }) {
  const t = useT();
  if (!adder.cloning) return null;
  const at = (adder.cloneStep?.at ?? 1) - 1;
  if (index < at) {
    return (
      <span className="meta add-state">
        <CircleCheck size={13} strokeWidth={1.75} className="ok" />
        {t("addProject.done")}
      </span>
    );
  }
  if (index > at) return <span className="meta add-state">{t("addProject.waiting")}</span>;
  return (
    <span className="meta add-state">
      <Download size={13} strokeWidth={1.75} />
      {cloneOverall(adder.cloning)}%
    </span>
  );
}

/** 克隆每一步的说明。 */
const PHASE_LABEL = {
  connecting: "clone.connecting",
  preparing: "clone.preparing",
  receiving: "clone.receiving",
  resolving: "clone.resolving",
  checkingOut: "clone.checkingOut",
} as const satisfies Record<CloneProgress["phase"], string>;

/** 克隆中：哪一步、整体进度条、下载的大小和速度，和取消按钮。 */
function CloneProgressRow({ progress, onCancel }: { progress: CloneProgress; onCancel(): void }) {
  const t = useT();
  const overall = cloneOverall(progress);
  const step = t(PHASE_LABEL[progress.phase]);
  const label = progress.percent != null && progress.phase !== "connecting" ? `${step} ${progress.percent}%` : step;
  return (
    <div className="clone-progress" role="status" aria-live="polite">
      <div className="add-form-row">
        <span className="ellipsis grow">{label}</span>
        {progress.detail && <span className="meta mono">{progress.detail}</span>}
        <button type="button" className="btn small" onClick={onCancel}>
          {t("common.cancel")}
        </button>
      </div>
      <div
        className={`clone-bar ${progress.phase === "connecting" ? "is-waiting" : ""}`}
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={overall}
      >
        <span style={{ width: `${overall}%` }} />
      </div>
    </div>
  );
}

function WslOffer({ adder, distro, submit }: {
  adder: ProjectAdder;
  distro: string;
  submit(request: Promise<string | null>): void;
}) {
  const t = useT();
  return (
    <div className="add-project">
      <div className="add-form">
        <strong>{t("addProject.wslOfferTitle")}</strong>
        <p className="meta">{t("addProject.wslOfferBody", { distro })}</p>
        <div className="add-form-row">
          <span className="grow" />
          <button className="btn small" disabled={adder.busy} onClick={() => void submit(adder.answerWslOffer(false))}>
            {t("addProject.keepOnWindows")}
          </button>
          <button
            autoFocus
            className="btn primary small"
            disabled={adder.busy}
            onClick={() => void submit(adder.answerWslOffer(true))}
          >
            {t("addProject.runInWsl")}
          </button>
        </div>
      </div>
    </div>
  );
}
