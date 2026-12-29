import { useState } from "react";

import { useT, type MessageKey } from "../i18n";
import { api, type AgentAccount, type UsageKey } from "../lib/api";

const LABEL: Record<UsageKey["kind"], MessageKey> = {
  apiKey: "account.keyApi",
  cookie: "account.keyCookie",
  group: "account.keyGroup",
  workspace: "account.keyWorkspace",
  region: "account.keyRegion",
};
const REGIONS = [["global", "account.regionGlobal"], ["china", "account.regionChina"]] as const;

/**
 * What the user saves for reading an account's usage, when its sign-in doesn't give it. The saved values can't be read
 * back here, only replaced or removed: a field left empty keeps what is saved.
 */
export function UsageKeys({ agent, account, keys, onSaved, onClose, onError }: {
  agent: string;
  account: AgentAccount;
  keys: UsageKey[];
  onSaved(): void;
  onClose(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [values, setValues] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState(false);
  const changed = Object.entries(values).filter(([, value]) => value === null || value.trim() !== "");
  const set = (name: string, value: string | null | undefined) =>
    setValues((all) => {
      const { [name]: _, ...rest } = all;
      return value === undefined ? rest : { ...rest, [name]: value };
    });
  const save = async () => {
    setBusy(true);
    try {
      await api.setUsageKeys(agent, account.id, Object.fromEntries(changed));
      onClose();
    } catch (error) {
      onError(error);
      setBusy(false);
    }
    // Also after an error: some of them may have been saved.
    onSaved();
  };
  return (
    <form
      className="usage-keys"
      onSubmit={(e) => {
        e.preventDefault();
        if (changed.length > 0 && !busy) void save();
      }}
    >
      <p className="settings-hint">{t("account.keysHint")}</p>
      <div className="usage-keys-fields">
        {keys.map(({ name, kind }) => {
          const saved = !!account.usageKeys?.includes(name);
          const value = values[name];
          const removing = value === null;
          return (
            <div key={name} className="usage-key">
              <label>
                <span className="usage-key-label">{t(LABEL[kind])}</span>
                {kind === "region" ? (
                  <select value={value ?? ""} disabled={busy} onChange={(e) => set(name, e.target.value || undefined)}>
                    <option value="">{saved && !removing ? t("account.keySaved") : "—"}</option>
                    {REGIONS.map(([region, text]) => (
                      <option key={region} value={region}>{t(text)}</option>
                    ))}
                  </select>
                ) : (
                  <input
                    className="text-input"
                    type={kind === "apiKey" || kind === "cookie" ? "password" : "text"}
                    autoComplete="off"
                    spellCheck={false}
                    disabled={busy}
                    value={value ?? ""}
                    placeholder={saved && !removing ? t("account.keySaved") : undefined}
                    onChange={(e) => set(name, e.target.value || undefined)}
                  />
                )}
              </label>
              {saved && (
                <button type="button" className="btn small" disabled={busy} onClick={() => set(name, removing ? undefined : null)}>
                  {t(removing ? "account.keyKeep" : "account.keyRemove")}
                </button>
              )}
            </div>
          );
        })}
      </div>
      <div className="usage-keys-actions">
        <button type="button" className="btn small" disabled={busy} onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button type="submit" className="btn small primary" disabled={busy || changed.length === 0}>
          {t("account.keysSave")}
        </button>
      </div>
    </form>
  );
}
