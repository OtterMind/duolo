// 可选的 Agent（谁写、谁审）和默认选择。
//
// 选项来自环境检查：每一种 Agent 插件都列出来，本机没装的标成"未安装"并给出安装命令。
// 默认值：上次的选择 → config.toml 的默认 → 任意一个装了的；审阅优先选和写代码不同的 Agent。

import type { Translate } from "../i18n";
import type { Check, SetupStep } from "./api";
import { agentEnabled, pluginOf } from "./plugins";

export interface AgentOption {
  id: string;
  name: string;
  installed: boolean;
  /** The command Duolo runs for it. */
  command: string;
  /** 能不能用来审阅。 */
  reviews: boolean;
  /** 安装命令，没装时显示给用户。 */
  install: string;
  /** 装了但太旧时：装的版本和最低要求。 */
  tooOld: { version: string; minimum: string } | null;
  /** 本机装了的、用同一个账号的桌面客户端（例如 ChatGPT），没有时为空。 */
  app: string;
  /** That desktop app can be opened from Duolo. */
  appOpens: boolean;
  /** `command` isn't installed, but another one of the same product (`part`) is. With `installed`, that is enough for chat. */
  part?: { part: string; command: string };
  /** Its command is there but can't be run. */
  broken?: boolean;
  /** 有没有登录；不知道时为 null。 */
  signedIn: boolean | null;
  /** 能一键安装、太旧时能一键升级、能一键登录。 */
  canInstall: boolean;
  canUpdate: boolean;
  canSignIn: boolean;
}

/** 新建任务时选的：谁来写。审阅不在这里选，要的时候在任务里随时叫（见 TaskView 的审阅按钮）。 */
export interface AgentChoice {
  writer: string;
}

const LAST_KEY = "duolo.lastAgents";

/** Where the environment check is: an empty list of agents means "none" only once it is `done`. */
export type EnvStatus = "checking" | "failed" | "done";

export function agentOptions(env: Check[] | null): AgentOption[] {
  return (env ?? [])
    .filter((c) => c.kind === "agent" && c.agent && agentEnabled(c.agent))
    .map((c) => ({
      id: c.agent,
      name: c.name,
      installed: c.ok,
      command: c.command,
      reviews: pluginOf(c.agent)?.reviews ?? true,
      install: c.install,
      tooOld: c.minimum ? { version: c.version, minimum: c.minimum } : null,
      app: c.app,
      appOpens: c.appOpens ?? false,
      part: c.part ? { part: c.part, command: c.command } : undefined,
      broken: c.broken,
      signedIn: c.signedIn,
      canInstall: c.canInstall,
      canUpdate: c.canUpdate,
      canSignIn: c.canSignIn,
    }));
}

/** 能一键装好（没装时安装，太旧时升级）。 */
export const canSetUp = (a: AgentOption) => (a.tooOld ? a.canUpdate : !a.installed && a.canInstall);

/** 一键装好时先做哪一步：太旧的升级，没装的安装，装了的登录。 */
export const firstSetupStep = (a: AgentOption): SetupStep => (a.tooOld ? "update" : a.installed ? "login" : "install");

/** 本机一个 Agent 都没装（环境检查还没结束时不算）。 */
export const noAgentInstalled = (env: Check[] | null) =>
  env !== null && agentOptions(env).every((a) => !a.installed);

export function isInstalled(env: Check[] | null, id: string) {
  const option = agentOptions(env).find((a) => a.id === id);
  // 环境检查还没结果时先当作可用，避免按钮闪一下变灰。
  return env === null || option?.installed === true;
}

/** Only agents with no sign of an installation may be folded into the missing group. */
export const agentRank = (a: AgentOption) => (a.installed ? 0 : a.tooOld || a.broken || a.part || a.app ? 1 : 2);

/** Explain why an agent is unavailable. The menu has room for a short label and a full tooltip. */
export function agentIssue(t: Translate, a: AgentOption, where: "menu" | "settings" | "onboarding" | "detail" = "detail") {
  if (a.tooOld) return t(where === "onboarding" ? "onboard.agentTooOld" : "newTask.tooOld", a.tooOld);
  if (a.broken) return t("env.cannotRun", { command: a.command });
  if (a.part) return t("env.partInstalled", a.part);
  if (a.app) {
    if (where === "menu") return t("env.partInstalled", { part: a.app, command: a.command });
    if (where === "settings") return t("newTask.appInstalled", { app: a.app, command: a.command });
    return t("setup.appFound", { app: a.app, agent: a.name, command: a.command });
  }
  return t(where === "onboarding" ? "onboard.agentMissing" : "newTask.notInstalled");
}

export function defaultChoice(env: Check[] | null, configured: { writer: string } | null): AgentChoice {
  const options = agentOptions(env);
  const installed = options.filter((a) => a.installed).map((a) => a.id);
  const usable = (id: string | undefined) => !!id && agentEnabled(id) && (env === null || installed.includes(id));
  const last = loadLast();
  // None installed: the one whose desktop app is (the user has its account), to install first.
  const fallback = options.find((a) => a.app && !a.tooOld && agentEnabled(a.id)) ?? options[0];
  const writer = [last?.writer, configured?.writer, installed[0]].find(usable) ?? fallback?.id ?? "";
  return { writer };
}

export function rememberChoice(choice: AgentChoice) {
  try {
    localStorage.setItem(LAST_KEY, JSON.stringify(choice));
  } catch {
    // 记不住就下次用默认。
  }
}

function loadLast(): AgentChoice | null {
  try {
    const raw = localStorage.getItem(LAST_KEY);
    return raw ? (JSON.parse(raw) as AgentChoice) : null;
  } catch {
    return null;
  }
}
