import { useEffect, useState } from "react";
import { Check, ChevronDown } from "lucide-react";

import { useT } from "../i18n";
import type { LaunchSettings, Permission, Surface } from "../lib/api";
import {
  agentPermission,
  loadLaunchSettings,
  onLaunchSettings,
  PERMISSION_ICONS,
  permissionHint,
  permissionName,
  permissionsOf,
} from "../lib/permissions";
import { Popover } from "./AgentMenu";

/** 设置里的权限；设置改了跟着变。取不到时为 null。 */
export function useLaunchSettings() {
  const [settings, setSettings] = useState<LaunchSettings | null>(null);
  useEffect(() => {
    let alive = true;
    loadLaunchSettings().then((s) => alive && setSettings(s), () => {});
    const off = onLaunchSettings(setSettings);
    return () => {
      alive = false;
      off();
    };
  }, []);
  return settings;
}

/** Choose a permission supported on this surface. A null choice follows the agent's settings. */
export function PermissionMenu({
  agent,
  surface,
  chosen,
  settings,
  up,
  withLabel,
  onPick,
}: {
  agent: string;
  surface: Surface;
  chosen: Permission | null;
  settings: LaunchSettings;
  up?: boolean;
  withLabel?: boolean;
  onPick(permission: Permission | null): void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const byDefault = agentPermission(settings, agent);
  const levels = permissionsOf(agent, surface);
  // 选的这一档这种 Agent 设不了时，实际是按它自己的设置。
  const wanted = chosen ?? byDefault;
  const current = levels.includes(wanted) ? wanted : "own";
  const Icon = PERMISSION_ICONS[current];
  const pick = (permission: Permission | null) => {
    setOpen(false);
    onPick(permission);
  };

  return (
    <div className={`dropdown-anchor permission-anchor ${up ? "is-up" : ""}`}>
      <button
        className={`icon-btn ${current === "full" ? "permission-full" : ""} ${open ? "is-on" : ""}`}
        title={t("permission.title", { mode: permissionName(t, current) })}
        aria-label={t("permission.title", { mode: permissionName(t, current) })}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Icon size={withLabel ? 16 : 14} strokeWidth={1.75} />
        {withLabel && (
          <>
            <span className="ellipsis">{permissionName(t, current)}</span>
            <ChevronDown size={12} strokeWidth={1.75} />
          </>
        )}
      </button>
      {open && (
        <Popover onClose={() => setOpen(false)}>
          <div className="menu-title">{t("permission.menuTitle")}</div>
          <div className="menu-list">
            <button className="menu-item permission-item" onClick={() => pick(null)}>
              <span className="check">{chosen === null && <Check size={13} strokeWidth={2} />}</span>
              <span className="permission-text">
                <span>{t("permission.bySettings", { mode: permissionName(t, byDefault) })}</span>
                <span className="meta">{t("permission.bySettingsHint")}</span>
              </span>
            </button>
            <div className="menu-sep" />
            {levels.map((p) => {
              const LevelIcon = PERMISSION_ICONS[p];
              return (
                <button key={p} className="menu-item permission-item" onClick={() => pick(p)}>
                  <span className="check">{chosen === p && <Check size={13} strokeWidth={2} />}</span>
                  <span className="permission-text">
                    <span className="permission-name">
                      <LevelIcon size={13} strokeWidth={1.75} />
                      {permissionName(t, p)}
                    </span>
                    <span className="meta">{permissionHint(t, p)}</span>
                  </span>
                </button>
              );
            })}
          </div>
        </Popover>
      )}
    </div>
  );
}
