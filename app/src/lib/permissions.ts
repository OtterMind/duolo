// Agent 不问你能做多少事（见 `crates/duolo-engine/src/permissions.rs`）：每一档的名字、说明、图标，
// 和任务实际用哪一档。设置里、新建任务、聊天输入框旁边共用。

import { FilePen, Hand, ShieldCheck, Sparkles, Zap, type LucideIcon } from "lucide-react";

import type { MessageKey, Translate } from "../i18n";
import { api, type LaunchSettings, type Permission, type Surface } from "./api";
import { pluginOf } from "./plugins";

/** 从严到松。 */
export const PERMISSIONS: Permission[] = ["own", "ask", "edits", "auto", "full"];

export const PERMISSION_ICONS: Record<Permission, LucideIcon> = {
  own: ShieldCheck,
  ask: Hand,
  edits: FilePen,
  auto: Sparkles,
  full: Zap,
};

const NAMES: Record<Permission, [MessageKey, MessageKey]> = {
  own: ["permission.own", "permission.ownHint"],
  ask: ["permission.ask", "permission.askHint"],
  edits: ["permission.edits", "permission.editsHint"],
  auto: ["permission.auto", "permission.autoHint"],
  full: ["permission.full", "permission.fullHint"],
};

export const permissionName = (t: Translate, p: Permission) => t(NAMES[p][0]);
export const permissionHint = (t: Translate, p: Permission) => t(NAMES[p][1]);

/** 这种 Agent 能选的：在终端里、聊天模式下的；不说在哪里时两种合起来（设置里）。插件不在了时都能选。 */
export function permissionsOf(agent: string, surface?: Surface): Permission[] {
  const plugin = pluginOf(agent);
  if (!plugin) return PERMISSIONS;
  const terminal = surface !== "chat" ? plugin.permissions : [];
  const chat = surface !== "terminal" ? plugin.chatPermissions : [];
  return PERMISSIONS.filter((p) => terminal.includes(p) || chat.includes(p));
}

/** 这种 Agent 按设置用哪一档：单独设了的，否则所有 Agent 的。 */
export function agentPermission(settings: LaunchSettings, agent: string): Permission {
  return settings.agentPermissions[agent] ?? settings.permission;
}

/** 任务实际用哪一档：任务自己选的，否则按设置。 */
export function taskPermission(settings: LaunchSettings, agent: string, chosen: Permission | null | undefined) {
  return chosen ?? agentPermission(settings, agent);
}

const listeners = new Set<(settings: LaunchSettings) => void>();

/** 读设置里的权限。 */
export const loadLaunchSettings = () => api.launchSettings();

/** 保存，并告诉别处（新建任务、聊天输入框）。 */
export async function saveLaunchSettings(settings: LaunchSettings) {
  await api.setLaunchSettings(settings);
  for (const listener of listeners) listener(settings);
}

/** 设置里的权限改了时调用 `listener`，返回取消订阅的函数。 */
export function onLaunchSettings(listener: (settings: LaunchSettings) => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** 参数里的引号有没有配对（没配对时整段不带，见 `duolo_core::settings::split_args`）。 */
export function quotesClosed(text: string) {
  let quote: string | null = null;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quote) {
      if (c === quote) quote = null;
      else if (c === "\\" && quote === '"') i++;
    } else if (c === "'" || c === '"') quote = c;
    else if (c === "\\") i++;
  }
  return quote === null;
}
