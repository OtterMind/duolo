import { useEffect, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { useT } from "../i18n";
import { api, type StorageLocation as Location } from "../lib/api";

/** Where new tasks and projects go: one folder for all of them, so there is nothing else to choose. */
export function StorageLocation({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [location, setLocation] = useState<Location | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.storageLocation().then(setLocation, onError);
  }, [onError]);

  const set = async (choose: () => Promise<string | null | undefined>) => {
    setBusy(true);
    try {
      const dir = await choose();
      if (dir !== undefined) setLocation(await api.setStorageLocation(dir));
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  };
  const pick = async () => {
    const dir = await openDialog({ directory: true, title: t("settings.storage") });
    return typeof dir === "string" ? dir : undefined;
  };

  return (
    <div className="settings-row">
      <span className="grow">
        {t("settings.storage")}
        <span className="settings-hint">{t("settings.storageHint")}</span>
        {location && (
          <span className="settings-hint storage-dir">
            {location.isDefault ? t("settings.storageDefault") : location.dir}
          </span>
        )}
      </span>
      {location && !location.isDefault && (
        <button className="btn small" disabled={busy} onClick={() => void set(async () => null)}>
          {t("settings.storageReset")}
        </button>
      )}
      <button className="btn small" disabled={busy || !location} onClick={() => void set(pick)}>
        {t("settings.storageChange")}
      </button>
    </div>
  );
}
