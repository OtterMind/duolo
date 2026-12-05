// Settings → Plugins (docs/plugin-p0.md, "Desktop UI"): every plugin with a switch, filtered to all, the ones on,
// the ones in development, or the ones with problems; open one to see what it may do, its problems, crashes and
// log. Turning on a plugin that runs code asks for consent first. "Discover" searches the plugin catalogs
// (`PluginDiscover`).

import { useCallback, useEffect, useState } from "react";
import { ChevronRight, FolderOpen, Puzzle, RefreshCw, Trash2 } from "lucide-react";

import { useT } from "../i18n";
import { api, type InstalledPlugin, type PluginInfo, type PluginsView } from "../lib/api";
import { isMac } from "../lib/platform";
import { CapabilityList, PluginConsent } from "./PluginConsent";
import { PluginDiscover } from "./PluginDiscover";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

type Filter = "all" | "on" | "dev" | "problems";

/** Whether turning `plugin` on needs the consent dialog. */
export function needsConsent(plugin: PluginInfo) {
  return plugin.execution !== "data" && (plugin.consent === "needed" || plugin.consent === "changed");
}

const errorsOf = (plugin: PluginInfo) => plugin.problems.filter((p) => p.error).length;

export function PluginSettings({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [view, setView] = useState<PluginsView | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [section, setSection] = useState<"installed" | "discover">("installed");
  /** Switches flipped and not yet confirmed: shown as flipped meanwhile, and not flippable again. */
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const [asking, setAsking] = useState<PluginInfo | null>(null);
  const load = useCallback(() => api.plugins().then(setView, onError), [onError]);
  useEffect(() => void load(), [load]);
  // Running state and crashes change while the page is open.
  useEffect(() => {
    const timer = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(timer);
  }, [load]);

  const toggle = (plugin: PluginInfo, on: boolean) => {
    if (on && (needsConsent(plugin) || (plugin.needsNode && view?.node?.state !== "ready"))) {
      setAsking(plugin);
      return;
    }
    setPending((p) => ({ ...p, [plugin.id]: on }));
    const done = () =>
      setPending((p) => {
        const { [plugin.id]: _, ...rest } = p;
        return rest;
      });
    (on ? api.pluginEnable(plugin.id, plugin.fingerprint) : api.pluginDisable(plugin.id))
      .then(load, (err) => {
        onError(err);
        // It may have changed meanwhile (`pluginChanged`): show it as it is now.
        return load();
      })
      .finally(done);
  };

  // A plugin that runs code is installed off: ask right away, as turning it on would.
  const installed = (done: InstalledPlugin) =>
    api.plugins().then((next) => {
      setView(next);
      const plugin = next.plugins.find((p) => p.id === done.id && p.origin === "user");
      if (done.needsConsent && plugin) setAsking(plugin);
    }, onError);

  if (!view) return null;
  const { plugins } = view;
  const kept = (f: Filter) =>
    plugins.filter(
      (p) => f === "all" || (f === "on" ? p.enabled : f === "dev" ? p.origin === "dev" : errorsOf(p) > 0 || p.crashes > 0),
    );
  const filters = (
    [
      ["all", "plugin.filterAll"],
      ["on", "plugin.filterOn"],
      ["dev", "plugin.filterDev"],
      ["problems", "plugin.filterProblems"],
    ] as const
  ).filter(([id]) => id !== "dev" || kept("dev").length > 0);
  const sections = (
    <span className="settings-segmented plugin-sections" role="tablist">
      {(
        [
          ["installed", "plugin.sectionInstalled"],
          ["discover", "plugin.sectionDiscover"],
        ] as const
      ).map(([id, key]) => (
        <button key={id} role="tab" aria-selected={section === id} className={section === id ? "is-on" : ""} onClick={() => setSection(id)}>
          {t(key)}
        </button>
      ))}
    </span>
  );
  if (section === "discover" && !view.safe) {
    return (
      <>
        {sections}
        <PluginDiscover onInstalled={(done) => void installed(done)} onError={onError} />
        {asking && (
          <PluginConsent
            plugin={asking}
            node={view.node}
            onDone={() => {
              setAsking(null);
              void load();
            }}
            onError={onError}
          />
        )}
      </>
    );
  }
  return (
    <>
      {!view.safe && sections}
      {view.node?.state === "downloading" && (
        <p role="status" className="settings-hint">
          {t("plugin.node.downloading", {
            version: view.node.version,
            percent: Math.min(100, Math.floor((100 * view.node.done) / view.node.size)),
          })}
        </p>
      )}
      {view.node?.state === "failed" && (
        <p role="alert" className="settings-note">
          {view.node.error}{" "}
          <button className="btn small" onClick={() => void api.pluginInstallNode().then(load, onError)}>
            {t("plugin.node.retry")}
          </button>
        </p>
      )}
      {view.safe && <p className="settings-note plugin-safe">{t("plugin.safeMode")}</p>}
      {plugins.length === 0 && <p className="settings-hint">{t("plugin.empty", { dir: view.dir })}</p>}
      {plugins.length > 0 && (
        <>
          <div className="plugin-toolbar">
            <span className="settings-segmented" role="tablist">
              {filters.map(([id, key]) => (
                <button key={id} role="tab" aria-selected={filter === id} className={filter === id ? "is-on" : ""} onClick={() => setFilter(id)}>
                  {t(key, { count: kept(id).length })}
                </button>
              ))}
            </span>
            <span className="grow" />
            <button
              className="icon-btn"
              title={t("plugin.openFolder")}
              aria-label={t("plugin.openFolder")}
              onClick={() => void api.reveal(view.dir).catch(onError)}
            >
              <FolderOpen {...ICON} />
            </button>
          </div>
          <div className="settings-card settings-folds">
            {kept(filter).length === 0 && <div className="settings-row settings-hint">{t("settings.noMatch")}</div>}
            {kept(filter).map((plugin) => (
              <PluginRow
                key={`${plugin.origin}:${plugin.id}:${plugin.dir ?? ""}`}
                plugin={plugin}
                on={pending[plugin.id] ?? plugin.enabled}
                busy={plugin.id in pending}
                open={open === plugin.id}
                onOpen={() => setOpen((o) => (o === plugin.id ? null : plugin.id))}
                onToggle={(on) => toggle(plugin, on)}
                onRemoved={() => void load()}
                onError={onError}
              />
            ))}
          </div>
        </>
      )}
      {asking && (
        <PluginConsent
          plugin={asking}
          node={view.node}
          onDone={() => {
            setAsking(null);
            void load();
          }}
          onError={onError}
        />
      )}
    </>
  );
}

function PluginRow({
  plugin,
  on,
  busy,
  open,
  onOpen,
  onToggle,
  onRemoved,
  onError,
}: {
  plugin: PluginInfo;
  on: boolean;
  busy: boolean;
  open: boolean;
  onOpen(): void;
  onToggle(on: boolean): void;
  onRemoved(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const errors = errorsOf(plugin);
  const status = !on
    ? { text: t("plugin.statusOff"), tone: "off" }
    : errors > 0
      ? { text: t("plugin.statusProblems", { count: errors }), tone: "bad" }
      : plugin.running
        ? { text: t("plugin.running"), tone: "ok" }
        : null;
  return (
    <div className="settings-fold">
      <div className="plugin-row">
        <button className="settings-fold-head" onClick={onOpen} aria-expanded={open}>
          <span className="plugin-icon">
            <Puzzle {...ICON} />
          </span>
          <span className="grow plugin-title">
            <span className="plugin-name">
              {plugin.name}
              {status && <span className={`plugin-status is-${status.tone}`}>{status.text}</span>}
            </span>
            {plugin.description && <span className="settings-hint plugin-desc">{plugin.description}</span>}
          </span>
          <ChevronRight size={13} strokeWidth={2} className={open ? "is-open" : ""} />
        </button>
        <input
          type="checkbox"
          className="switch"
          title={plugin.ok ? t("plugin.toggle") : t("plugin.statusProblems", { count: errors })}
          aria-label={t("plugin.toggle")}
          checked={on}
          disabled={!plugin.ok || busy}
          onChange={(e) => onToggle(e.target.checked)}
        />
      </div>
      {open && <PluginDetails plugin={plugin} onRemoved={onRemoved} onError={onError} />}
    </div>
  );
}

function PluginDetails({
  plugin,
  onRemoved,
  onError,
}: {
  plugin: PluginInfo;
  onRemoved(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [removing, setRemoving] = useState(false);
  const [log, setLog] = useState<string[] | null>(null);
  const [showLog, setShowLog] = useState(false);
  const loadLog = useCallback(() => void api.pluginLog(plugin.id).then(setLog, onError), [plugin.id, onError]);
  useEffect(() => {
    if (showLog) loadLog();
  }, [showLog, loadLog]);
  const origin = {
    builtin: t("plugin.origin.builtin"),
    user: t("plugin.origin.user"),
    dev: t("plugin.origin.dev"),
  }[plugin.origin];
  return (
    <div className="settings-fold-body plugin-details">
      {plugin.consent === "changed" && <p className="settings-note">{t("plugin.consentChanged")}</p>}
      {plugin.crashes > 0 && <p className="settings-note is-danger">{t("plugin.crashes", { count: plugin.crashes })}</p>}
      {plugin.problems.length > 0 && (
        <>
          <div className="plugin-heading">{t("plugin.problems")}</div>
          <ul className="plugin-problems">
            {plugin.problems.map((p, i) => (
              <li key={i} className={p.error ? "is-error" : "is-warning"}>
                {t("plugin.problemLine", { severity: t(p.error ? "plugin.error" : "plugin.warning"), message: p.message })}
              </li>
            ))}
          </ul>
        </>
      )}
      {plugin.execution !== "data" && plugin.execution !== "" && (
        <>
          <div className="plugin-heading">{t("plugin.capabilities")}</div>
          <CapabilityList capabilities={plugin.capabilityInfo} />
        </>
      )}
      {showLog && (
        <>
          <div className="plugin-heading">
            <span className="grow">{t("plugin.log")}</span>
            <button className="icon-btn" title={t("plugin.refreshLog")} aria-label={t("plugin.refreshLog")} onClick={loadLog}>
              <RefreshCw {...ICON} />
            </button>
          </div>
          <pre className="plugin-log">{log && log.length > 0 ? log.join("\n") : t("plugin.logEmpty")}</pre>
        </>
      )}
      <div className="plugin-foot">
        {plugin.execution === "program" && (
          <button className="btn small" onClick={() => setShowLog(!showLog)}>
            {t(showLog ? "plugin.hideLog" : "plugin.showLog")}
          </button>
        )}
        {plugin.dir && (
          <button className="btn small" onClick={() => void api.reveal(plugin.dir!).catch(onError)}>
            <FolderOpen {...ICON} />
            {t(isMac ? "task.reveal" : "task.openFolder")}
          </button>
        )}
        {plugin.origin === "user" && (
          <button
            className="btn small"
            disabled={removing}
            onClick={() => {
              setRemoving(true);
              api
                .pluginRemove(plugin.id)
                .then(onRemoved, onError)
                .finally(() => setRemoving(false));
            }}
          >
            <Trash2 {...ICON} />
            {t("plugin.remove")}
          </button>
        )}
        <span className="grow" />
        <span className="meta mono">{[plugin.id, plugin.version, origin].filter(Boolean).join(" · ")}</span>
      </div>
    </div>
  );
}
