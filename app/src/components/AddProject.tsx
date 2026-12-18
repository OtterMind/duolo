import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowUp, Folder, FolderGit2, FolderOpen, FolderPlus, Github, Plus } from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { errorMessage, useT } from "../i18n";
import { useModalFocus } from "../lib/modal";
import { composing } from "../lib/platform";
import { api, type CloneProgress, type FolderListing } from "../lib/api";
import { cloneOverall, tildify, useProjectsHome, type ProjectAdder } from "../lib/projects";

const ICON = { size: 15, strokeWidth: 1.75 } as const;

interface Props {
  adder: ProjectAdder;
  onAdded(id: string): void;
  /** The sidebar dialog stays mounted while hidden. The welcome page uses the same form inline. */
  visible?: boolean;
  onClose?(): void;
}

export function AddProject({ adder, onAdded, visible = true, onClose }: Props) {
  const t = useT();
  const [mode, setMode] = useState<"list" | "browse" | "create" | "clone">("list");
  const [name, setName] = useState("");
  const [parent, setParent] = useState<string | null>(null);
  const [url, setUrl] = useState("");
  const dialog = useRef<HTMLDivElement>(null);
  const outside = useRef(false);
  const formRef = useRef<HTMLDivElement>(null);
  const selectedHost = adder.host ? adder.hostChoices.find((h) => h.id === adder.host) : null;
  useModalFocus(dialog, visible && !!onClose);
  // A disconnected or switched remote host must not silently redirect a pending creation to another host.
  useEffect(() => {
    setMode("list");
    setParent(null);
  }, [adder.host]);
  useEffect(() => {
    if (visible) formRef.current?.querySelector("input")?.focus();
  }, [visible, mode, adder.wslOffer]);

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
    setMode("list");
    setName("");
    setParent(null);
    setUrl("");
    destination.current(id);
  };

  if (!visible) return null;
  // The welcome page may remount while a clone is still running. Keep its cancel action reachable.
  const activeMode = adder.cloning ? "clone" : mode;
  const form = (
    <div
      ref={formRef}
      className="add-project"
      onKeyDown={(e) => {
        if (composing(e.nativeEvent)) {
          if (e.key === "Enter") e.preventDefault();
          return;
        }
        if (!onClose && !adder.busy && e.key === "Escape" && mode !== "list") {
          e.stopPropagation();
          setMode("list");
        }
      }}
    >
      {adder.hostChoices.length > 0 && (
        <label className="add-form-row add-host">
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
                {h.id.startsWith("wsl:") ? t("host.badge", { name: h.name }) : t("host.remoteBadge", { name: h.name })}
              </option>
            ))}
          </select>
        </label>
      )}
      <div className="add-options">
        <button
          className={`add-option ${activeMode === "browse" ? "is-active" : ""}`}
          disabled={adder.busy}
          onClick={() => {
            if (adder.host) {
              setMode(activeMode === "browse" ? "list" : "browse");
            } else {
              void submit(adder.choose());
            }
          }}
        >
          <FolderOpen {...ICON} />
          <span>{t("addProject.open")}</span>
        </button>
        <button
          className={`add-option ${activeMode === "create" ? "is-active" : ""}`}
          disabled={adder.busy}
          onClick={() => setMode(activeMode === "create" ? "list" : "create")}
        >
          <FolderPlus {...ICON} />
          <span>{t("addProject.create")}</span>
        </button>
        <button
          className={`add-option ${activeMode === "clone" ? "is-active" : ""}`}
          disabled={adder.busy}
          onClick={() => setMode(activeMode === "clone" ? "list" : "clone")}
        >
          <Github {...ICON} />
          <span>{t("addProject.clone")}</span>
        </button>
      </div>

      {activeMode === "browse" && adder.host && (
        <RemoteFolderBrowser
          host={adder.host}
          busy={adder.busy}
          actionLabel={t("addProject.openCurrentFolder")}
          onPick={(path) => void submit(adder.add(path, adder.host))}
          onCancel={() => setMode("list")}
        />
      )}
      {activeMode === "create" && (
        <CreateFolder
          adder={adder}
          name={name}
          setName={setName}
          parent={parent}
          setParent={setParent}
          submit={submit}
        />
      )}
      {activeMode === "clone" && <CloneRepo adder={adder} url={url} setUrl={setUrl} submit={submit} />}
      {activeMode === "list" && adder.repos.length > 0 && (
        <div className="repo-list">
          <div className="repo-list-head">
            {selectedHost ? t("addProject.foundOnHost", { host: selectedHost.name }) : t("addProject.found")}
          </div>
          {adder.repos.slice(0, 6).map((r) => (
            <button key={r.path} className="repo" disabled={adder.busy} onClick={() => void submit(adder.add(r.path))}>
              <Folder size={14} strokeWidth={1.75} className="dim" />
              <span className="repo-name">{r.name}</span>
              <span className="meta ellipsis">{tildify(r.path)}</span>
              <span className="grow" />
              <Plus size={14} strokeWidth={1.75} className="dim" />
            </button>
          ))}
        </div>
      )}
    </div>
  );
  if (!onClose) return form;
  return (
    <div
      className="scrim panel-scrim"
      onMouseDown={(e) => { outside.current = e.target === e.currentTarget; }}
      onClick={(e) => outside.current && e.target === e.currentTarget && onClose()}
      onKeyDown={(e) => e.key === "Escape" && !composing(e.nativeEvent) && onClose()}
    >
      <div ref={dialog} tabIndex={-1} className="dialog add-project-dialog" role="dialog" aria-label={t("addProject.title")}>
        <h2>{t("addProject.title")}</h2>
        {adder.wslOffer ? <WslOffer adder={adder} distro={adder.wslOffer.distro} submit={submit} /> : form}
      </div>
    </div>
  );
}

/** Browses directories on a remote host starting at its configured user workspace, while allowing arbitrary paths. */
function RemoteFolderBrowser({
  host,
  initialPath,
  busy,
  actionLabel,
  onPick,
  onCancel,
}: {
  host: string;
  initialPath?: string | null;
  busy: boolean;
  actionLabel: string;
  onPick(path: string): void;
  onCancel(): void;
}) {
  const t = useT();
  const [listing, setListing] = useState<FolderListing | null>(null);
  const [pathInput, setPathInput] = useState(initialPath ?? "");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestSeq = useRef(0);

  const load = (target?: string | null) => {
    const seq = ++requestSeq.current;
    setLoading(true);
    setError(null);
    api
      .listFolders(host, target ?? null)
      .then((res) => {
        if (seq !== requestSeq.current) return;
        setListing(res);
        setPathInput(res.path);
      })
      .catch((err) => {
        if (seq !== requestSeq.current) return;
        setError(errorMessage(t, err));
      })
      .finally(() => {
        if (seq === requestSeq.current) setLoading(false);
      });
  };

  useEffect(() => {
    load(initialPath ?? null);
    return () => {
      requestSeq.current += 1;
    };
    // Reload when the target host changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [host]);

  const currentPath = pathInput.trim() || listing?.path || "";

  return (
    <div className="add-form">
      <form
        className="add-form-row"
        onSubmit={(e) => {
          e.preventDefault();
          if (currentPath) load(currentPath);
        }}
      >
        {listing?.parent && (
          <button
            type="button"
            className="btn small"
            title={t("addProject.parentFolder")}
            aria-label={t("addProject.parentFolder")}
            disabled={loading}
            onClick={() => load(listing.parent)}
          >
            <ArrowUp size={13} strokeWidth={1.75} />
          </button>
        )}
        <input
          autoFocus
          className="text-input mono grow"
          value={pathInput}
          placeholder={t("addProject.browsePath")}
          aria-label={t("addProject.browsePath")}
          spellCheck={false}
          onChange={(e) => setPathInput(e.target.value)}
          onKeyDown={(e) => !composing(e.nativeEvent) && e.key === "Escape" && (e.stopPropagation(), onCancel())}
        />
      </form>

      {error && <div className="meta" style={{ color: "var(--danger, #ef4444)" }}>{error}</div>}

      {listing && (
        <div className="repo-list" style={{ maxHeight: 210, overflowY: "auto" }}>
          {listing.entries.length === 0 ? (
            <div className="meta" style={{ padding: "8px 4px" }}>{t("addProject.emptyFolder")}</div>
          ) : (
            listing.entries.map((entry) => (
              <button
                key={entry.path}
                type="button"
                className="repo"
                disabled={loading || busy}
                onClick={() => load(entry.path)}
              >
                {entry.isRepo ? (
                  <FolderGit2 size={14} strokeWidth={1.75} className="dim" />
                ) : (
                  <Folder size={14} strokeWidth={1.75} className="dim" />
                )}
                <span className="repo-name">{entry.name}</span>
                <span className="grow" />
              </button>
            ))
          )}
        </div>
      )}

      <div className="add-form-row">
        <span className="meta ellipsis grow">{currentPath}</span>
        <button type="button" className="btn small" onClick={onCancel}>
          {t("common.cancel")}
        </button>
        <button
          type="button"
          className="btn primary small"
          disabled={!currentPath || busy || loading}
          onClick={() => onPick(currentPath)}
        >
          {actionLabel}
        </button>
      </div>
    </div>
  );
}

/** Creates a new project folder inside the default workspace (or a chosen parent folder). */
function CreateFolder({
  adder, name, setName, parent, setParent, submit,
}: {
  adder: ProjectAdder;
  name: string;
  setName(name: string): void;
  parent: string | null;
  setParent(parent: string | null): void;
  submit(request: Promise<string | null>): void;
}) {
  const t = useT();
  const home = useProjectsHome(adder.host);
  const [browsingParent, setBrowsingParent] = useState(false);

  useEffect(() => {
    setParent(null);
    setBrowsingParent(false);
  }, [adder.host]);
  const where = tildify(parent ?? home);
  // A Windows folder is joined with `\`, a folder in WSL or on macOS / Linux with `/`.
  const sep = where.includes("\\") && !where.includes("/") ? "\\" : "/";

  if (browsingParent && adder.host) {
    return (
      <RemoteFolderBrowser
        host={adder.host}
        initialPath={parent}
        busy={adder.busy}
        actionLabel={t("addProject.useCurrentFolder")}
        onPick={(chosen) => {
          setParent(chosen);
          setBrowsingParent(false);
        }}
        onCancel={() => setBrowsingParent(false)}
      />
    );
  }

  return (
    <form
      className="add-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (!adder.busy && name.trim()) void submit(adder.create(name.trim(), parent));
      }}
    >
      <input
        readOnly={adder.busy}
        className="text-input"
        value={name}
        placeholder={t("addProject.folderName")}
        aria-label={t("addProject.folderName")}
        onChange={(e) => setName(e.target.value)}
      />
      <div className="add-form-row">
        <span className="meta ellipsis grow">
          {t("addProject.location", { path: name.trim() ? `${where}${sep}${name.trim()}` : where })}
        </span>
        <button
          type="button"
          className="link-btn"
          disabled={adder.busy}
          onClick={() => {
            if (adder.host) {
              setBrowsingParent(true);
            } else {
              void openDialog({ directory: true, title: t("addProject.chooseLocation") }).then(
                (dir) => typeof dir === "string" && setParent(dir),
              );
            }
          }}
        >
          {t("addProject.changeLocation")}
        </button>
        <button type="submit" className="btn primary small" disabled={!name.trim() || adder.busy}>
          {adder.busy ? <span className="status status-running" /> : t("addProject.createAction")}
        </button>
      </div>
    </form>
  );
}

/** Clones a Git repository into the local or remote host's default workspace folder. */
function CloneRepo({ adder, url, setUrl, submit }: {
  adder: ProjectAdder;
  url: string;
  setUrl(url: string): void;
  submit(request: Promise<string | null>): void;
}) {
  const t = useT();
  const home = useProjectsHome(adder.host);
  return (
    <form
      className="add-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (!adder.busy && url.trim()) void submit(adder.clone(url.trim()));
      }}
    >
      <input
        readOnly={adder.busy}
        className="text-input mono"
        value={url}
        placeholder="https://github.com/owner/repo.git"
        aria-label={t("addProject.clone")}
        onChange={(e) => setUrl(e.target.value)}
      />
      {adder.cloning ? (
        <CloneProgressRow progress={adder.cloning} onCancel={adder.cancelClone} />
      ) : (
        <div className="add-form-row">
          <span className="meta ellipsis grow">{t("addProject.cloneInto", { path: tildify(home) })}</span>
          <button type="submit" className="btn primary small" disabled={!url.trim() || adder.busy}>
            {t("addProject.cloneAction")}
          </button>
        </div>
      )}
    </form>
  );
}

const PHASE_LABEL = {
  connecting: "clone.connecting",
  preparing: "clone.preparing",
  receiving: "clone.receiving",
  resolving: "clone.resolving",
  checkingOut: "clone.checkingOut",
} as const satisfies Record<CloneProgress["phase"], string>;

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
