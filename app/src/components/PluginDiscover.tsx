// Settings → Plugins → Discover (docs/dispatch-bot.md, "Plugins: find, install, make"): search the plugin catalogs,
// install one (a plugin that runs code is installed off and the consent dialog follows), install from a git URL,
// or ask Duolo Bot to make one.

import { useEffect, useRef, useState } from "react";
import { ChevronRight, Download, RefreshCw, Search, Sparkles } from "lucide-react";

import { useT } from "../i18n";
import { api, type CatalogEntry, type CatalogView, type InstalledPlugin } from "../lib/api";
import { askBot } from "../lib/botHome";
import { pluginIcon } from "../lib/pluginIcons";
import { composing } from "../lib/platform";
import { CapabilityList } from "./PluginConsent";

const ICON = { size: 14, strokeWidth: 1.75 } as const;

export function PluginDiscover({
  onInstalled,
  onError,
}: {
  onInstalled(installed: InstalledPlugin): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const [view, setView] = useState<CatalogView | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [installing, setInstalling] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [source, setSource] = useState("");
  const [botOn, setBotOn] = useState(false);
  useEffect(() => void api.dispatchEnabled().then(setBotOn, () => {}), []);
  // Refresh and install can finish after the search changes. Only the latest read for this query can update the list.
  const read = useRef<((refresh?: boolean, fallback?: CatalogView) => Promise<void>) | null>(null);
  useEffect(() => {
    let revision = 0;
    const load = async (refresh = false, fallback?: CatalogView) => {
      window.clearTimeout(timer);
      const request = ++revision;
      try {
        const next = await api.pluginCatalog(query, refresh);
        if (request === revision) {
          // A cache hit doesn't repeat the download error. Keep its warning only for the same fetch time.
          const sameCache = fallback?.fetchedAt != null && fallback.fetchedAt === next.fetchedAt;
          setView(sameCache && !next.errors.length ? { ...next, errors: fallback.errors } : next);
        } else if (refresh) {
          // A newer search may have read the old index while the refresh was downloading.
          await read.current?.(false, next);
        }
      } catch (err) {
        if (request === revision) onError(err);
      }
    };
    const timer = window.setTimeout(() => void load(), 150);
    read.current = load;
    return () => {
      window.clearTimeout(timer);
      revision++;
      read.current = null;
    };
  }, [query, onError]);

  const refresh = () => {
    if (!read.current) return;
    setRefreshing(true);
    void read.current(true).finally(() => setRefreshing(false));
  };
  const install = (key: string, target: { id: string } | { source: string }) => {
    setInstalling(key);
    api
      .pluginAdd(target)
      .then((installed) => {
        onInstalled(installed);
        if ("source" in target) setSource("");
        return read.current?.();
      })
      .catch(onError)
      .finally(() => setInstalling(null));
  };

  return (
    <>
      {botOn && (
        <div className="plugin-make">
          <span className="plugin-icon">
            <Sparkles {...ICON} />
          </span>
          <span className="grow plugin-title">
            <span className="plugin-name">{t("plugin.makeTitle")}</span>
            <span className="settings-hint">{t("plugin.makeBody")}</span>
          </span>
          <button className="btn small" onClick={() => askBot(t("home.makePluginSay"))}>
            {t("plugin.makeAsk")}
          </button>
        </div>
      )}
      <div className="plugin-toolbar">
        <label className="settings-search grow plugin-search">
          <Search size={12} strokeWidth={2} />
          <input
            value={query}
            placeholder={t("plugin.searchPlaceholder")}
            aria-label={t("plugin.searchPlaceholder")}
            spellCheck={false}
            onChange={(e) => {
              setView(null);
              setQuery(e.target.value);
            }}
          />
        </label>
        <button
          className="icon-btn"
          title={t("plugin.catalogRefresh")}
          aria-label={t("plugin.catalogRefresh")}
          disabled={refreshing}
          onClick={refresh}
        >
          <RefreshCw {...ICON} className={refreshing ? "spin" : undefined} />
        </button>
      </div>
      {view && view.errors.length > 0 && (
        <p role="status" className="settings-note">
          {t(view.fetchedAt == null ? "plugin.catalogUnreachable" : "plugin.catalogStale")}
        </p>
      )}
      {view && (
        <div className="settings-card settings-folds">
          {view.entries.length === 0 && (
            <div className="settings-row settings-hint">
              {query.trim() ? t("plugin.searchNone") : t("plugin.catalogEmpty")}
            </div>
          )}
          {view.entries.map((entry) => (
            <CatalogRow
              key={entry.id}
              entry={entry}
              open={open === entry.id}
              busy={installing === entry.id}
              disabled={installing != null}
              onOpen={() => setOpen((o) => (o === entry.id ? null : entry.id))}
              onInstall={() => install(entry.id, { id: entry.id })}
            />
          ))}
        </div>
      )}
      <div className="plugin-toolbar plugin-from-url">
        <input
          className="text-input mono grow"
          value={source}
          placeholder={t("plugin.fromUrlPlaceholder")}
          aria-label={t("plugin.fromUrlPlaceholder")}
          spellCheck={false}
          onChange={(e) => setSource(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !composing(e.nativeEvent) && source.trim() && !installing) install("source", { source: source.trim() });
          }}
        />
        <button
          className="btn small"
          disabled={!source.trim() || installing != null}
          onClick={() => install("source", { source: source.trim() })}
        >
          {installing === "source" ? t("plugin.installing") : t("plugin.install")}
        </button>
      </div>
      <p className="settings-hint">{t("plugin.fromUrlHint")}</p>
    </>
  );
}

function CatalogRow({
  entry,
  open,
  busy,
  disabled,
  onOpen,
  onInstall,
}: {
  entry: CatalogEntry;
  open: boolean;
  busy: boolean;
  disabled: boolean;
  onOpen(): void;
  onInstall(): void;
}) {
  const t = useT();
  const Icon = pluginIcon(entry.icon);
  const current = entry.installed != null && entry.installed === entry.version;
  const label = busy
    ? t("plugin.installing")
    : current
      ? t("plugin.installed")
      : entry.installed != null
        ? t("plugin.update")
        : t("plugin.install");
  return (
    <div className="settings-fold">
      <div className="plugin-row">
        <button className="settings-fold-head" onClick={onOpen} aria-expanded={open}>
          <span className="plugin-icon">
            <Icon {...ICON} />
          </span>
          <span className="grow plugin-title">
            <span className="plugin-name">{entry.name}</span>
            {entry.description && <span className="settings-hint plugin-desc">{entry.description}</span>}
          </span>
          <ChevronRight size={13} strokeWidth={2} className={open ? "is-open" : ""} />
        </button>
        <button className="btn small plugin-install" disabled={current || disabled} onClick={onInstall}>
          {!current && !busy && <Download size={12} strokeWidth={2} />}
          {label}
        </button>
      </div>
      {open && (
        <div className="settings-fold-body plugin-details">
          {entry.description && <p>{entry.description}</p>}
          {entry.execution !== "data" && (
            <>
              <div className="plugin-heading">{t("plugin.capabilities")}</div>
              <CapabilityList capabilities={entry.capabilityInfo} />
            </>
          )}
          <div className="plugin-foot">
            {entry.tags.map((tag) => (
              <span key={tag} className="chip plugin-tag">
                {tag}
              </span>
            ))}
            <span className="grow" />
            <span className="meta mono">{[entry.id, entry.version, entry.author].filter(Boolean).join(" · ")}</span>
          </div>
        </div>
      )}
    </div>
  );
}
