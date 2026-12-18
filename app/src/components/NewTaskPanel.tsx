import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  ArrowUp,
  Check,
  ChevronDown,
  CircleDot,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  History,
  MessagesSquare,
  Mic,
  Paperclip,
  Pencil,
  Plus,
  Search,
  Sparkles,
  SquareTerminal,
  TriangleAlert,
  X,
} from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { isImagePath, pastedImages, useImageDraft } from "../lib/images";
import { DraftImages } from "./Images";

import { useT } from "../i18n";
import { useNative, useNativePlugin } from "../lib/bundledPlugins";
import { panelContext } from "../lib/pluginContext";
import { looksLikeIssue, IssueMenu } from "../plugins/views";
import {
  api,
  type AgentAccount,
  type BaseBranch,
  type Check as EnvCheck,
  type IssueDraft,
  type NewTaskOptions,
  type Permission,
  type Repo,
  type Snapshot,
  type Surface,
} from "../lib/api";
import {
  agentOptions,
  canSetUp,
  defaultChoice,
  noAgentInstalled,
  rememberChoice,
  type AgentChoice,
  type AgentOption,
} from "../lib/agents";
import type { Voice, VoiceTarget } from "../lib/voice";
import { PermissionMenu, useLaunchSettings } from "./PermissionMenu";
import { useModalFocus } from "../lib/modal";
import { agentEnabled, checksOn, loadHostAgents, pluginName, pluginOf, usePluginsRevision } from "../lib/plugins";
import { AgentIcon } from "./AgentIcon";
import { AgentList, CopyCommand, Popover } from "./AgentMenu";
import { BranchMenu } from "./BranchMenu";
import { onSetupReady, requestSetup } from "../lib/setup";
import { Waveform } from "./VoiceBar";
import { useTalkKey } from "../lib/voiceSwitch";
import { userProjects } from "../lib/format";
import { projectOn } from "../lib/hosts";
import { AccountPicker } from "./AccountPicker";
import { ModelMenu, type ModelChoice } from "./ModelMenu";
import { newTaskDraftKey, readNewTaskDraft, saveNewTaskDraft, takeNewTaskDraft, type NewTaskDraft } from "../lib/newTaskDraft";
import { composing } from "../lib/platform";

interface Props {
  visible?: boolean;
  onProjectChange(id: string, root: string): void;
  snap: Snapshot;
  project: string | null;
  voice: Voice;
  /** 面板打开期间，语音文字插到面板的输入框里。 */
  setVoiceTarget(target: VoiceTarget | null): void;
  /** 环境检查结果：哪些 Agent 装了。 */
  env: EnvCheck[] | null;
  /** 配置里默认的写代码和审阅 Agent。 */
  defaults: AgentChoice | null;
  /** 重新检查环境（用户可能刚装好 Agent）。 */
  onRefreshEnv(): void;
  /** Resolves to whether the task was created (a failure is reported by the caller). */
  onCreate(project: string, prompt: string, opts: NewTaskOptions): Promise<boolean>;
  /** 打开"添加项目"弹窗。 */
  onAddProject(): void;
  onHistory?(project: string, kind: string, repo: string | null): void;
  onError(err: unknown): void;
  onClose(): void;
}

const ICON = { size: 14, strokeWidth: 1.75 } as const;
/** 停止输入多久后让 AI 起分支名。 */
const NAMING_DELAY_MS = 900;
const LAST_REPO_KEY = "duolo.lastRepo";

function lastModel(key: string | null): ModelChoice | null {
  try {
    const value = key && JSON.parse(localStorage.getItem(key) ?? "null");
    if (typeof value?.id === "string" && value.id.trim() && typeof value.typed === "boolean") return value;
  } catch {
    // Unavailable storage or an unreadable preference leaves the agent in charge.
  }
  return null;
}

function rememberModel(key: string, model: ModelChoice | null) {
  try {
    if (model) localStorage.setItem(key, JSON.stringify(model));
    else localStorage.removeItem(key);
  } catch {
    // The task already has its model even if the next one cannot remember it.
  }
}

type Menu = "project" | "repo" | "base" | "writer" | "issue" | null;


/**
 * 新建任务（项目后面的 +，或 ⌘N）。写一句需求、回车就开始，其他都有默认值：
 * 第一行是"在哪里改"——项目 / 仓库 / 基于哪个分支 → 新分支名（AI 根据需求起名，可以改）；
 * 第二行是谁写谁审。什么都不写直接回车，就开一个空白任务。
 */
export function NewTaskPanel(props: Props) {
  const { snap, voice, setVoiceTarget, defaults, onCreate, onClose } = props;
  const t = useT();
  const talkKey = useTalkKey();
  const project = props.project ?? userProjects(snap)[0]?.id ?? null;
  usePluginsRevision();
  // A remote project's agents are those on its host, checked there.
  const host = project ? projectOn(project)?.host : undefined;
  const env = checksOn(host, props.env);
  const current = snap.projects.find((p) => p.id === project);
  const draftKey = current ? newTaskDraftKey(current) : null;
  // In this window the live form stays mounted. Only a fresh mount needs the saved text and issue.
  const [saved] = useState(() => {
    const draft = readNewTaskDraft();
    return draft && draft.project === draftKey ? draft : null;
  });
  const [prompt, setPrompt] = useState(saved?.text ?? "");
  const [creating, setCreating] = useState(false);
  const visible = (props.visible ?? true) && !creating;
  const [open, setOpen] = useState<Menu>(null);
  const outside = useRef(false);
  useEffect(() => {
    if (!visible) setOpen(null);
  }, [visible]);
  const input = useRef<HTMLTextAreaElement>(null);
  const promptRef = useRef(prompt);
  promptRef.current = prompt;

  const { repos, repo, setRepo, reload: reloadRepos } = useRepos(project, visible, props.onError);
  const [base, setBase] = useState<string | null>(null);
  useEffect(() => setBase(null), [repo]);

  // Local task-source plugins read repositories on this computer's disk: hidden for remote hosts' projects.
  const issuesPlugin = useNativePlugin("task_sources", "github_issues");
  const issuesEnabled = issuesPlugin != null && !host;
  const namingEnabled = useNative("naming_providers", "branch_names");
  const issueRequest = useRef(0);
  const [issue, setIssue] = useState<IssueDraft | null>(null);
  const filled = useRef<string | null>(null);
  // The issue a restored draft was filled from: linked again once its repo is the one picked.
  const savedIssue = useRef(saved?.issue ?? null);
  useEffect(() => {
    setIssue(null);
    setLoadingIssue(false);
    const back = savedIssue.current;
    if (repo !== null) savedIssue.current = null;
    if (back && back.repo === repo && issuesEnabled) {
      filled.current = back.filled;
      setIssue(back.draft);
    }
    return () => { issueRequest.current++; };
  }, [repo, issuesEnabled]);
  const applyIssue = (draft: IssueDraft) => {
    const own = promptRef.current.trim() === filled.current?.trim() ? "" : promptRef.current.trim();
    const text = own ? `${draft.prompt.trimEnd()}\n\n${own}` : draft.prompt;
    filled.current = text;
    setIssue(draft);
    setPrompt(text);
    refocus();
  };
  const dropIssue = () => {
    if (promptRef.current === filled.current) setPrompt("");
    filled.current = null;
    setIssue(null);
    input.current?.focus();
  };
  const [loadingIssue, setLoadingIssue] = useState(false);
  const loadIssue = async (ref: string) => {
    if (!repo || !issuesEnabled) return;
    const request = ++issueRequest.current;
    setLoadingIssue(true);
    try {
      const result = await api.githubIssue(repo, ref);
      if (request === issueRequest.current) applyIssue(result);
    } catch (err) {
      if (request === issueRequest.current) props.onError(err);
    } finally {
      if (request === issueRequest.current) setLoadingIssue(false);
    }
  };
  const branch = useBranchName(prompt, issue !== null || !namingEnabled, visible, host);

  const draft = (project: string): NewTaskDraft => ({
    project,
    text: promptRef.current,
    issue: issue && repo && filled.current ? { repo, draft: issue, filled: filled.current } : savedIssue.current,
  });
  // Kept as it's written, for the project picked. Another project's draft stays until something is written here.
  const owns = useRef(saved !== null);
  useEffect(() => {
    if (!draftKey) return;
    if (prompt.trim()) owns.current = true;
    if (owns.current) saveNewTaskDraft(draft(draftKey));
  }, [prompt, issue, repo, draftKey]);

  const [choice, setChoice] = useState<AgentChoice>(() => defaultChoice(env, defaults));
  // 环境检查晚于面板打开时，按检查结果重新挑一次默认值（之前挑的可能没装）。
  const pickedAgents = useRef(false);
  const writerEnabled = agentEnabled(choice.writer);
  // Another host's project may not have the agent picked: then the default there.
  const writerHere =
    env === null || choice.writer === "shell" || agentOptions(env).some((a) => a.id === choice.writer);
  useEffect(() => {
    if (!pickedAgents.current || !writerEnabled || !writerHere) setChoice(defaultChoice(env, defaults));
  }, [env, defaults, writerEnabled, writerHere]);
  useEffect(() => {
    if (visible) props.onRefreshEnv();
  }, [visible]);
  const agents = agentOptions(env);
  const noAgent = noAgentInstalled(env);
  const pickWriter = (id: string) => {
    pickedAgents.current = true;
    setChoice((c) => ({ ...c, writer: id }));
  };
  // The account is for one kind of agent, and chosen each time: not remembered, so one choice doesn't pin every task.
  const [account, setAccount] = useState<string | null>(null);
  useEffect(() => setAccount(null), [choice.writer, host]);
  // The model too: a model id means something to one kind of agent (and one account may not have another's models).
  // The cache read resolves Auto immediately, before the slower sign-in checks finish.
  const [automatic, setAutomatic] = useState<{ agent: string; id: string | null } | null>(null);
  const onAutoAccount = useCallback((id: string | null) => setAutomatic({ agent: choice.writer, id }), [choice.writer]);
  const [loaded, setLoaded] = useState<{ agent: string; accounts: AgentAccount[] } | null>(null);
  const onAccounts = useCallback((accounts: AgentAccount[]) => {
    setLoaded({ agent: choice.writer, accounts });
    setAccount((id) => accounts.some((a) => a.id === id) ? id : null);
  }, [choice.writer]);
  // The pickers unsubscribe while hidden. Resolve Auto again before using account-specific choices.
  useEffect(() => {
    if (!visible) {
      setLoaded(null);
      setAutomatic(null);
    }
  }, [visible]);
  const accounts = loaded?.agent === choice.writer ? loaded.accounts : null;
  const checkedAuto = accounts?.find((a) => a.chosen)?.id ?? null;
  const listedAuto = automatic?.agent === choice.writer ? automatic.id : null;
  const owner = host ? null : account ?? checkedAuto ?? listedAuto;
  // A switch reported by the live account picker also invalidates the previous account's list.
  const listAccount = account ?? (checkedAuto !== listedAuto ? checkedAuto : null);
  const signedIn = accounts?.find((a) => a.id === owner)?.signedIn ??
    (account === null ? agents.find((a) => a.id === choice.writer)?.signedIn : null);
  const modelKey = owner === null ? null : "duolo.lastModel." + JSON.stringify([choice.writer, owner]);
  const remembered = useMemo(() => lastModel(modelKey), [modelKey]);
  const [selection, setSelection] = useState<{ owner: string | null; model: ModelChoice | null }>();
  const picked = selection && (selection.owner === null || selection.owner === owner) ? selection.model : undefined;
  useEffect(() => {
    if (owner !== null) {
      setSelection((s) => s?.owner === null ? { ...s, owner } : s?.owner === owner ? s : undefined);
    }
  }, [owner]);
  useEffect(() => setSelection(undefined), [choice.writer, host, account]);
  // 一键装好、登录好的 Agent 顺手选上。
  useEffect(() => visible ? onSetupReady(pickWriter) : undefined, [visible]);
  /** 在输入框里按 ⇥ / ⇧⇥ 轮换写代码的 Agent（只在装了的里面换）。 */
  const cycleWriter = (delta: number) => {
    const installed = agents.filter((a) => a.installed);
    if (installed.length < 2) return;
    const at = installed.findIndex((a) => a.id === choice.writer);
    pickWriter(installed[(at + delta + installed.length) % installed.length].id);
  };

  // Defaults can change in another task while this draft is hidden. Explicit choices stay with the draft.
  const [surface, setSurface] = useState<Surface>("terminal");
  const pickedSurface = useRef(false);
  useEffect(() => {
    if (!visible || pickedSurface.current) return;
    let active = true;
    void api.agentDefaults().then((d) => {
      if (active && !pickedSurface.current) setSurface(d.surface);
    }, () => {});
    return () => { active = false; };
  }, [visible]);
  const chatCapable = pluginOf(choice.writer)?.chat === true;
  // An ACP agent without a terminal interface: always chat mode, nothing to switch.
  const chatOnly = pluginOf(choice.writer)?.chatOnly === true;
  // Where the writer will run, as far as the panel can tell.
  const runSurface: Surface = chatOnly ? "chat" : chatCapable ? surface : "terminal";
  // 这个任务的权限，null 时按设置。
  const [permission, setPermission] = useState<Permission | null>(null);
  const launchSettings = useLaunchSettings();

  useModalFocus(input, visible);
  // A restored draft is written on from its end, in view (after the focus above and the height below).
  useEffect(() => {
    const el = input.current;
    if (!el) return;
    el.setSelectionRange(el.value.length, el.value.length);
    el.scrollTop = el.scrollHeight;
  }, [visible]);
  const refocus = () => {
    setOpen(null);
    input.current?.focus();
  };

  // 语音文字插到光标处。
  useEffect(() => {
    if (!visible) return;
    setVoiceTarget({
      kind: "text",
      insert: (text) => {
        const el = input.current;
        const at = el?.selectionStart ?? promptRef.current.length;
        const before = promptRef.current.slice(0, at);
        const glue = before && !/\s$/.test(before) ? " " : "";
        setPrompt(before + glue + text + promptRef.current.slice(at));
        el?.focus();
      },
      replace: (old, next) => {
        const i = promptRef.current.lastIndexOf(old);
        if (i >= 0) setPrompt(promptRef.current.slice(0, i) + next + promptRef.current.slice(i + old.length));
      },
    });
    return () => setVoiceTarget(null);
  }, [setVoiceTarget, visible]);

  // 输入框随内容长高。
  useLayoutEffect(() => {
    const el = input.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 220)}px`;
  }, [prompt, visible]);

  // 选「终端」不需要装任何 Agent。
  const shell = choice.writer === "shell";
  // A model can be chosen where it runs: in chat mode always, in the terminal when the agent says how.
  const picksModel = !shell && (runSurface === "chat" || pluginOf(choice.writer)?.models === true);
  const selected = picked === undefined ? remembered : picked;
  const model = runSurface === "terminal" && selected?.chatOnly ? null : selected;
  // Over everything while open: images dropped anywhere come here, unless the task is a plain terminal.
  const pics = useImageDraft(props.onError, { modal: true, enabled: !shell, hidden: !visible });
  // 项目里没有 git 仓库时也能建：任务直接在项目文件夹里运行（git 是可选的）。
  const resolvingAuto = picksModel && !host && owner === null && automatic?.agent !== choice.writer;
  const canStart = !!current && repos !== null && !resolvingAuto &&
    (shell || (!noAgent && !!choice.writer && writerEnabled)) && !creating;
  const submit = async () => {
    if (!canStart || !project || !pics.ready) return;
    setCreating(true);
    let restore: (() => void) | undefined;
    const images = shell ? [] : pics.take();
    let created = false;
    try {
      // Match the mode shown in the picker, including when the global default changed.
      const chosen = chatCapable && !chatOnly ? runSurface : undefined;
      // Back unless the task was made, whatever went wrong. Another project's draft isn't this one's to take.
      if (draftKey && owns.current) restore = takeNewTaskDraft(draft(draftKey));
      created = await onCreate(project, prompt.trim(), {
        repo,
        base,
        branch: branch.value,
        ...choice,
        surface: chosen,
        issue: issuesEnabled ? issue?.issue ?? null : null,
        permission: shell ? null : permission,
        // A remote host's accounts are its own: this computer's folder means nothing there.
        account: shell || projectOn(project) ? null : account,
        // One picked in chat mode isn't kept after switching to a terminal that can't take it.
        model: picksModel ? model?.id ?? null : null,
        // Taken off the draft: the panel closing doesn't delete them.
        images,
      });
      if (created) {
        rememberChoice(choice);
        if (picksModel && modelKey && picked !== undefined) rememberModel(modelKey, model);
      }
    } finally {
      if (!created) {
        restore?.();
        if (images.length) pics.restore(images);
      }
      setCreating(false);
    }
  };

  const attach = async () => {
    const remoteServer = !!host && !host.startsWith("wsl:");
    if (remoteServer && shell) return;
    const files = await openDialog({
      multiple: true,
      ...(remoteServer
        ? { filters: [{ name: t("chat.image"), extensions: ["png", "jpg", "jpeg", "webp", "gif"] }] }
        : { defaultPath: repo ?? current?.root }),
    });
    const list = Array.isArray(files) ? files : typeof files === "string" ? [files] : [];
    // Images go with the request as images (when the agent isn't a plain terminal); other files by their path on local/WSL.
    const images = shell ? [] : list.filter(isImagePath);
    if (images.length > 0) pics.addPaths(images);
    const others = remoteServer ? [] : list.filter((f) => !images.includes(f));
    if (others.length > 0) {
      const refs = others.map((f) => `@${f}`).join(" ");
      setPrompt((p) => (p && !/\s$/.test(p) ? `${p} ${refs} ` : `${p}${refs} `));
    }
    input.current?.focus();
  };

  if (!visible) return null;

  const listening = voice.targetKind === "text" && voice.phase.kind !== "idle";
  const recording = listening && (voice.phase.kind === "connecting" || voice.phase.kind === "recording");
  const repoLabel = (r: Repo) => r.name || current?.name || "";
  const currentRepo = repos?.find((r) => r.path === repo);

  return (
    <div
      className="scrim panel-scrim"
      onMouseDown={(e) => { outside.current = e.target === e.currentTarget; }}
      onClick={(e) => outside.current && e.target === e.currentTarget && onClose()}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || composing(e.nativeEvent)) return;
        if (open) setOpen(null);
        else if (!branch.editing && voice.phase.kind === "idle") onClose();
      }}
    >
      <div className="new-task" role="dialog" aria-label={t("sidebar.newTask")}>
        <textarea
          ref={input}
          className="new-task-input"
          rows={2}
          value={prompt}
          placeholder={shell ? t("newTask.shellPlaceholder") : t("newTask.placeholder", { agent: pluginName(choice.writer) })}
          onChange={(e) => setPrompt(e.target.value)}
          onPaste={(e) => {
            const text = e.clipboardData.getData("text/plain").trim();
            const files = shell ? [] : pastedImages(e.clipboardData);
            if (files.length > 0 && !text) {
              e.preventDefault();
              pics.addFiles(files);
              return;
            }
            // 空的输入框里粘贴 issue 链接：直接读出这个 issue。
            if (!issuesEnabled || issue || !repo || prompt.trim() || !text.includes("/issues/") || !looksLikeIssue(text)) return;
            e.preventDefault();
            void loadIssue(text);
          }}
          onKeyDown={(e) => {
            if (composing(e.nativeEvent)) return;
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void submit();
            } else if (e.key === "Tab" && !e.altKey && !e.metaKey && !e.ctrlKey) {
              e.preventDefault();
              cycleWriter(e.shiftKey ? -1 : 1);
            }
          }}
        />
        {listening && (
          <div className="new-task-voice">
            {voice.phase.kind === "connecting" ? (
              <>
                <span className="rec-dot" />
                <span className="grow">{t("voice.recordingConnecting")}</span>
              </>
            ) : voice.phase.kind === "recording" ? (
              <>
                <span className="rec-dot" />
                <Waveform levels={voice.levels} silent={voice.notice === "silent"} />
                <span className="grow ellipsis">{voice.notice === "silent" ? t("voice.silent") : voice.heard}</span>
              </>
            ) : (
              <>
                <span className="status status-running" />
                <span className="grow">{t(voice.phase.kind === "starting" ? "common.pleaseWait" : "voice.processing")}</span>
              </>
            )}
          </div>
        )}

        {!shell && <DraftImages images={pics.images} onRemove={pics.remove} />}

        {/* 在哪里改：项目 / 仓库 / 基于哪个分支 → 新分支 */}
        <div className="new-task-where">
          {issuesEnabled && issue && (
            <span className="chip issue-chip" title={issue.issue.url}>
              <CircleDot size={13} strokeWidth={1.75} className="issue-open" />
              <span className="ellipsis">
                #{issue.issue.number} {issue.issue.title}
              </span>
              <button className="chip-x" title={t("issue.remove")} onClick={dropIssue}>
                <X size={12} strokeWidth={1.75} />
              </button>
            </span>
          )}
          <div className="dropdown-anchor">
            <button
              className={`chip ${open === "project" ? "is-open" : ""}`}
              title={current ? `${t("newTask.project")} · ${current.root}` : undefined}
              onClick={() => setOpen(open === "project" ? null : "project")}
            >
              <Folder size={13} strokeWidth={1.75} />
              <span className="ellipsis">{current?.name ?? t("newTask.chooseProject")}</span>
            </button>
            {open === "project" && (
              <ProjectMenu
                snap={snap}
                selected={project}
                onPick={(id) => {
                  const next = snap.projects.find((p) => p.id === id);
                  if (next) props.onProjectChange(id, next.root);
                  refocus();
                }}
                onAddProject={() => {
                  setOpen(null);
                  props.onAddProject();
                }}
                onClose={() => setOpen(null)}
              />
            )}
          </div>

          {project && repos && repos.length !== 1 && (
            <div className="dropdown-anchor">
              <button
                className={`chip ${open === "repo" ? "is-open" : ""}`}
                title={repos.length === 0 ? t("newTask.noRepoHint") : t("newTask.repo")}
                onClick={() => setOpen(open === "repo" ? null : "repo")}
              >
                {repos.length === 0 ? (
                  <Folder size={13} strokeWidth={1.75} />
                ) : (
                  <FolderGit2 size={13} strokeWidth={1.75} />
                )}
                <span className="ellipsis">{currentRepo ? repoLabel(currentRepo) : t("newTask.noRepo")}</span>
              </button>
              {open === "repo" && (
                <RepoMenu
                  project={project}
                  repos={repos}
                  selected={repo}
                  label={repoLabel}
                  onPick={(path) => {
                    setRepo(path);
                    refocus();
                  }}
                  onCreated={(path) => {
                    void reloadRepos(path);
                    refocus();
                  }}
                  onError={props.onError}
                  onClose={() => setOpen(null)}
                />
              )}
            </div>
          )}

          {repos && repo && (
            <>
              <div className="dropdown-anchor">
                <button
                  className={`chip mono ${open === "base" ? "is-open" : ""}`}
                  title={t("newTask.baseBranch")}
                  onClick={() => setOpen(open === "base" ? null : "base")}
                >
                  <GitBranch size={12} strokeWidth={1.75} />
                  <BranchName repo={repo} project={project} base={base} />
                </button>
                {open === "base" && (
                  <RepoBranchMenu
                    repo={repo}
                    project={project}
                    selected={base}
                    onPick={(b) => {
                      setBase(b);
                      refocus();
                    }}
                    onClose={() => setOpen(null)}
                  />
                )}
              </div>
              <ArrowRight size={12} strokeWidth={1.75} className="dim" />
              <BranchField branch={branch} namingEnabled={namingEnabled} auto={issue ? `duolo/…-${issue.branchLabel}` : null} />
            </>
          )}
        </div>

        {/* 谁来写，以及附件、语音、开始 */}
        <div className="new-task-bar">
          <AgentPicker
            agents={agents}
            selected={choice.writer}
            menuOpen={open === "writer"}
            onMenu={(show) => setOpen(show ? "writer" : null)}
            onPick={(id) => {
              pickWriter(id);
              refocus();
            }}
          />
          {chatCapable && !chatOnly && (
            <div className="segmented" role="group">
              <button
                className={`icon-btn ${surface === "terminal" ? "is-on" : ""}`}
                title={t("newTask.surfaceTerminal", { agent: pluginName(choice.writer) })}
                onClick={() => {
                  pickedSurface.current = true;
                  setSurface("terminal");
                  refocus();
                }}
              >
                <SquareTerminal {...ICON} />
              </button>
              <button
                className={`icon-btn ${surface === "chat" ? "is-on" : ""}`}
                title={t("newTask.surfaceChat", { agent: pluginName(choice.writer) })}
                onClick={() => {
                  pickedSurface.current = true;
                  setSurface("chat");
                  refocus();
                }}
              >
                <MessagesSquare {...ICON} />
              </button>
            </div>
          )}
          {!shell && launchSettings && (
            <PermissionMenu
              agent={choice.writer}
              surface={runSurface}
              chosen={permission}
              settings={launchSettings}
              onPick={(p) => {
                setPermission(p);
                refocus();
              }}
            />
          )}
          {picksModel && project && (
            <ModelMenu
              key={JSON.stringify([choice.writer, account, host])}
              agent={choice.writer}
              account={listAccount}
              host={host}
              onAutoAccount={onAutoAccount}
              signedOut={signedIn === false}
              surface={runSurface}
              listed={true}
              value={model}
              onPick={(m) => {
                pickedAgents.current = true;
                setSelection({ owner, model: m });
                refocus();
              }}
            />
          )}
          {/* A remote host's accounts are its own: picked there. */}
          {!shell && project && !projectOn(project) && (
            <AccountPicker
              agent={choice.writer}
              value={account}
              onAccounts={onAccounts}
              onPick={(id) => {
                pickedAgents.current = true;
                setAccount(id);
                refocus();
              }}
            />
          )}
          <span className="grow" />
          {repo && issuesEnabled && (
            <div className="dropdown-anchor issue-anchor">
              <button
                className={`icon-btn ${open === "issue" ? "is-on" : ""}`}
                title={t("issue.fromIssue")}
                onClick={() => setOpen(open === "issue" ? null : "issue")}
              >
                {loadingIssue ? <span className="status status-running" /> : <CircleDot {...ICON} />}
              </button>
              {open === "issue" && issuesPlugin && (
                <IssueMenu
                  ctx={panelContext(issuesPlugin)}
                  repo={repo}
                  onPick={(ref) => {
                    setOpen(null);
                    void loadIssue(ref);
                  }}
                  onClose={() => setOpen(null)}
                />
              )}
            </div>
          )}
          {project && props.onHistory && (
            <button
              className="icon-btn"
              title={t("history.title")}
              disabled={listening}
              onClick={() => props.onHistory?.(project, choice.writer, repo)}
            >
              <History {...ICON} />
            </button>
          )}
          {(!host || host.startsWith("wsl:") || !shell) && (
            <button className="icon-btn" title={t("newTask.attach")} onClick={() => void attach()}>
              <Paperclip {...ICON} />
            </button>
          )}
          {voice.enabled && <button
            className={`icon-btn ${recording ? "is-recording" : ""}`}
            disabled={voice.phase.kind === "stopping" || voice.phase.kind === "processing"}
            title={voice.phase.kind === "starting" ? t("voice.discard") : t(recording ? "voice.insert" : "voice.title", { key: talkKey })}
            onClick={voice.toggle}
          >
            <Mic {...ICON} />
          </button>}
          <button
            className="send-btn"
            title={prompt.trim() ? t("newTask.start") : t("newTask.startBlank")}
            disabled={!canStart}
            onClick={() => void submit()}
          >
            {creating ? <span className="status status-running" /> : <ArrowUp size={15} strokeWidth={2.2} />}
          </button>
        </div>
      </div>
      {noAgent ? (
        <NoAgentNotice
          agents={agents}
          onRecheck={host ? () => void loadHostAgents(host).catch(() => {}) : props.onRefreshEnv}
        />
      ) : (
        <SetupHint agents={agents} writer={choice.writer} />
      )}
    </div>
  );
}

/** 项目里的仓库，记住每个项目上次选的那个。 */
function useRepos(project: string | null, visible: boolean, onError: (err: unknown) => void) {
  const [repos, setRepos] = useState<Repo[] | null>(null);
  const [repo, setRepoState] = useState<string | null>(null);
  // Only the latest answer counts: one for a project picked before arriving late would put its repo here.
  const request = useRef(0);
  /** Reads the project's repos; `select` (one just added) is picked once they're in. */
  const load = async (select?: string, keep?: string | null) => {
    if (!project) return;
    const mine = ++request.current;
    try {
      const list = await api.projectRepos(project);
      if (mine !== request.current) return;
      setRepos(list);
      if (select) writeLastRepo(project, select);
      const last = keep ?? readLastRepo(project);
      setRepoState(list.find((r) => r.path === last)?.path ?? list[0]?.path ?? null);
    } catch (err) {
      if (mine !== request.current) return;
      onError(err);
      setRepoState(null);
      setRepos([]);
    }
  };
  const previousProject = useRef(project);
  useEffect(() => {
    const changed = previousProject.current !== project;
    previousProject.current = project;
    if (changed) setRepoState(null);
    // Invalidate the old list, keeping the base and issue if the selected repo is still present.
    setRepos(null);
    if (visible) void load(undefined, changed ? null : repo);
    return () => { request.current++; };
  }, [project, visible]);
  const setRepo = (path: string) => {
    setRepoState(path);
    if (project) writeLastRepo(project, path);
  };
  const sameProject = previousProject.current === project;
  return { repos: sameProject ? repos : null, repo: sameProject ? repo : null, setRepo, reload: load };
}

function readLastRepo(project: string): string | null {
  try {
    return (JSON.parse(localStorage.getItem(LAST_REPO_KEY) ?? "{}") as Record<string, string>)[project] ?? null;
  } catch {
    return null;
  }
}

function writeLastRepo(project: string, path: string) {
  try {
    const all = JSON.parse(localStorage.getItem(LAST_REPO_KEY) ?? "{}") as Record<string, string>;
    localStorage.setItem(LAST_REPO_KEY, JSON.stringify({ ...all, [project]: path }));
  } catch {
    // 记不住就下次用第一个仓库。
  }
}

interface BranchNameState {
  /** 新建时用的分支名（AI 起的或用户改的）；null 表示用默认名字。 */
  value: string | null;
  naming: boolean;
  edited: boolean;
  editing: boolean;
  setEditing(editing: boolean): void;
  /** 用户自己定名字；空字符串表示交回给 AI。 */
  set(name: string): void;
}

/** 新分支名：用户停止输入一会儿后让 AI 根据需求起名；用户自己改过、或者从 issue 建（`fixed`）就不再自动起。 */
function useBranchName(prompt: string, fixed: boolean, visible: boolean, host?: string): BranchNameState {
  const suggestedFor = useRef<string | null>(null);
  const [suggested, setSuggested] = useState<string | null>(null);
  const [edited, setEdited] = useState<string | null>(null);
  const [naming, setNaming] = useState(false);
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    suggestedFor.current = null;
    setSuggested(null);
  }, [host]);
  useEffect(() => {
    let active = true;
    const text = prompt.trim();
    setNaming(false);
    if (text.length < 4 || fixed) {
      suggestedFor.current = null;
      setSuggested(null);
    }
    if (!visible || edited !== null || fixed || text.length < 4 || suggestedFor.current === text) return;
    const timer = window.setTimeout(() => {
      setNaming(true);
      (host ? api.suggestBranch(text, host) : api.suggestBranch(text))
        .then((name) => {
          if (active && name) {
            suggestedFor.current = text;
            setSuggested(name);
          }
        })
        .catch(() => {})
        .finally(() => active && setNaming(false));
    }, NAMING_DELAY_MS);
    return () => { active = false; window.clearTimeout(timer); };
  }, [prompt, edited, fixed, visible, host]);

  return {
    value: edited ?? (fixed ? null : suggested),
    naming: naming && edited === null,
    edited: edited !== null,
    editing,
    setEditing,
    set: (name) => setEdited(name.trim() ? name.trim() : null),
  };
}

/** 新分支名：显示 AI 起的名字（起名中有个小动画），点一下可以自己改。 */
function BranchField({ branch, auto, namingEnabled }: { branch: BranchNameState; auto: string | null; namingEnabled: boolean }) {
  const t = useT();
  const [draft, setDraft] = useState("");
  if (branch.editing) {
    const finish = (save: boolean) => {
      if (save) branch.set(draft);
      branch.setEditing(false);
    };
    return (
      <input
        autoFocus
        className="branch-input"
        value={draft}
        placeholder={t("newTask.branchPlaceholder")}
        aria-label={t("newTask.newBranch")}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={() => finish(true)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (composing(e.nativeEvent)) return;
          if (e.key === "Enter") finish(true);
          if (e.key === "Escape") finish(false);
        }}
      />
    );
  }
  return (
    <button
      className={`chip mono branch-chip ${branch.value ? "" : "is-auto"}`}
      title={t(namingEnabled ? "newTask.newBranchTitle" : "newTask.newBranch")}
      onClick={() => {
        setDraft(branch.value ?? "");
        branch.setEditing(true);
      }}
    >
      {branch.naming ? (
        <span className="status status-running" />
      ) : (
        namingEnabled && !branch.edited && <Sparkles size={12} strokeWidth={1.75} />
      )}
      <span className="ellipsis">{branch.value ?? auto ?? t("newTask.branchAuto")}</span>
      <Pencil size={11} strokeWidth={1.75} className="dim" />
    </button>
  );
}

function ProjectMenu({
  snap,
  selected,
  onPick,
  onAddProject,
  onClose,
}: {
  snap: Snapshot;
  selected: string | null;
  onPick(id: string): void;
  onAddProject(): void;
  onClose(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const all = userProjects(snap);
  const projects = all.filter((p) => !q || p.name.toLowerCase().includes(q));
  return (
    <Popover onClose={onClose}>
      {all.length > 6 && (
        <div className="menu-search">
          <Search {...ICON} />
          <input
            autoFocus
            value={query}
            placeholder={t("newTask.searchProjects")}
            aria-label={t("newTask.searchProjects")}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && !composing(e.nativeEvent) && projects[0] && onPick(projects[0].id)}
          />
        </div>
      )}
      <div className="menu-list">
        {projects.map((p) => (
          <button key={p.id} className="menu-item" title={p.root} onClick={() => onPick(p.id)}>
            <Folder {...ICON} className="dim" />
            <span className="ellipsis">{p.name}</span>
            <span className="grow" />
            {p.id === selected && <Check size={13} strokeWidth={2} />}
          </button>
        ))}
      </div>
      <div className="menu-foot column">
        <button className="menu-item" onClick={onAddProject}>
          <FolderPlus {...ICON} className="dim" />
          <span>{t("addProject.title")}…</span>
        </button>
      </div>
    </Popover>
  );
}

/** 选仓库：项目里的仓库；可以新建一个仓库，项目文件夹本身还不是仓库时也可以直接把它变成仓库。 */
function RepoMenu({
  project,
  repos,
  selected,
  label,
  onPick,
  onCreated,
  onError,
  onClose,
}: {
  project: string;
  repos: Repo[];
  selected: string | null;
  label(r: Repo): string;
  onPick(path: string): void;
  onCreated(path: string): void;
  onError(err: unknown): void;
  onClose(): void;
}) {
  const t = useT();
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const create = async (repoName: string | null) => {
    setBusy(true);
    try {
      onCreated(await api.addRepo(project, repoName));
    } catch (err) {
      onError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Popover onClose={onClose}>
      <div className="menu-title">{t("newTask.repo")}</div>
      <div className="menu-list">
        {repos.map((r) => (
          <button key={r.path} className="menu-item" title={r.path} onClick={() => onPick(r.path)}>
            <FolderGit2 {...ICON} className="dim" />
            <span className="ellipsis">{label(r)}</span>
            <span className="grow" />
            {r.path === selected && <Check size={13} strokeWidth={2} />}
          </button>
        ))}
        {repos.length === 0 && <div className="menu-empty">{t("newTask.noRepoHint")}</div>}
      </div>
      <div className="menu-foot column">
        {naming ? (
          <form
            className="menu-search"
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) void create(name.trim());
            }}
          >
            <Plus {...ICON} />
            <input
              autoFocus
              value={name}
              placeholder={t("newTask.repoName")}
              aria-label={t("newTask.repoName")}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={(e) => e.key === "Escape" && (e.stopPropagation(), composing(e.nativeEvent) || setNaming(false))}
            />
            {busy && <span className="status status-running" />}
          </form>
        ) : (
          <button className="menu-item" onClick={() => setNaming(true)}>
            <Plus {...ICON} className="dim" />
            <span>{t("newTask.newRepo")}</span>
          </button>
        )}
        {repos.length === 0 && (
          <button className="menu-item" disabled={busy} onClick={() => void create(null)}>
            <FolderGit2 {...ICON} className="dim" />
            <span>{t("newTask.initFolder")}</span>
          </button>
        )}
      </div>
    </Popover>
  );
}

/** 当前选的基准分支；没选时显示仓库当前分支。 */
function BranchName({ repo, project, base }: { repo: string; project: string; base: string | null }) {
  const [current, setCurrent] = useState<string | null>(null);
  useEffect(() => {
    setCurrent(null);
    api.branches(repo, project).then((list) => setCurrent(list[0]?.name ?? null), () => {});
  }, [repo, project]);
  return <span className="ellipsis">{base ?? current ?? "…"}</span>;
}

/** 新任务从哪个本地分支开始。 */
function RepoBranchMenu({
  repo,
  project,
  selected,
  onPick,
  onClose,
}: {
  repo: string;
  /** The repository's project: a remote host's repository is read and fetched there. */
  project: string;
  selected: string | null;
  onPick(branch: string): void;
  onClose(): void;
}) {
  const t = useT();
  const [branches, setBranches] = useState<BaseBranch[] | null>(null);
  const [fetching, setFetching] = useState(true);
  // What is known at once; then again once the remotes are fetched, so a branch just pushed by someone else shows up.
  useEffect(() => {
    let live = true;
    setFetching(true);
    api.branches(repo, project).then((list) => live && setBranches((had) => had ?? list), () => live && setBranches((had) => had ?? []));
    api
      .fetchBranches(repo, project)
      .then((list) => live && setBranches(list), () => {})
      .finally(() => live && setFetching(false));
    return () => {
      live = false;
    };
  }, [repo, project]);
  return (
    <BranchMenu
      title={t("newTask.baseBranch")}
      branches={branches?.map((b) => b.name) ?? null}
      remote={new Set(branches?.filter((b) => b.remote).map((b) => b.name))}
      fetching={fetching}
      selected={selected}
      onPick={onPick}
      onClose={onClose}
    />
  );
}

/** 本机一个 Agent 都没装：说明要装什么，给出可以复制的安装命令。 */
function NoAgentNotice({ agents, onRecheck }: { agents: AgentOption[]; onRecheck(): void }) {
  const t = useT();
  return (
    <div className="panel-notice no-agent" role="alert">
      <div className="no-agent-head">
        <TriangleAlert size={15} strokeWidth={1.75} className="warn" />
        <span className="grow">{t(agents.length ? "newTask.noAgent" : "agentSettings.noneAvailable")}</span>
        <button className="btn small" onClick={onRecheck}>
          {t("newTask.recheck")}
        </button>
      </div>
      {/* 装了同一个账号的桌面客户端的排在前面：这些用户已经有账号，装上登录就能用。 */}
      {agents
        .filter((a) => a.install)
        .sort((a, b) => Number(!!b.app) - Number(!!a.app))
        .map((a) => (
          <div key={a.id} className="install-row">
            <AgentIcon kind={a.id} size={14} />
            <div className="grow install-what">
              {a.app && <span className="install-app">{t("setup.appFound", { app: a.app, agent: a.name })}</span>}
              <code>{a.install}</code>
            </div>
            <CopyCommand command={a.install} />
            {canSetUp(a) && (
              <button className="btn small primary" onClick={() => requestSetup(a.id)}>
                {t(a.tooOld ? "setup.update" : a.canSignIn ? "setup.installAndSignIn" : "setup.install")}
              </button>
            )}
          </div>
        ))}
    </div>
  );
}

/**
 * 有 Agent 可用时的提示（最多一条）：选中的 Agent 还没登录；或者装了某个桌面客户端（ChatGPT、Claude），
 * 对应的 CLI 却没装——用户已经有这个账号，一键装上、登录就能用，不另外收费。
 * 两种都能关掉：查登录的命令也会误报（例如 Codex 配了别家的模型服务，不用 OpenAI 账号，T3 Code 也提到这一点）。
 */
function SetupHint({ agents, writer }: { agents: AgentOption[]; writer: string }) {
  const t = useT();
  const [dismissed, setDismissed] = useState(readDismissed);
  const selected = agents.find(
    (a) => a.id === writer && a.installed && a.signedIn === false && a.canSignIn && !dismissed.includes(`login:${a.id}`),
  );
  const fromApp = agents.find((a) => !a.installed && !a.tooOld && a.app && a.canInstall && !dismissed.includes(a.id));
  const agent = selected ?? fromApp;
  if (!agent) return null;
  const key = selected ? `login:${agent.id}` : agent.id;
  return (
    <div className="panel-notice setup-hint" role="status">
      <AgentIcon kind={agent.id} size={14} />
      <span className="grow">
        {selected
          ? t("setup.notSignedInHint", { agent: agent.name })
          : t("setup.appFound", { app: agent.app, agent: agent.name })}
      </span>
      <button className="btn small primary" onClick={() => requestSetup(agent.id)}>
        {t(selected ? "setup.signIn" : agent.canSignIn ? "setup.installAndSignIn" : "setup.install")}
      </button>
      <button
        className="icon-btn"
        title={t("setup.dismiss")}
        onClick={() => {
          const next = [...dismissed, key];
          setDismissed(next);
          writeDismissed(next);
        }}
      >
        <X size={13} strokeWidth={1.75} />
      </button>
    </div>
  );
}

const DISMISSED_KEY = "duolo.setupHintDismissed";

function readDismissed(): string[] {
  try {
    return JSON.parse(localStorage.getItem(DISMISSED_KEY) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function writeDismissed(ids: string[]) {
  try {
    localStorage.setItem(DISMISSED_KEY, JSON.stringify(ids));
  } catch {
    // 记不住就下次再提示。
  }
}

/**
 * Who writes: a dropdown with the chosen agent; installed agents come first, the rest show how to install them, and
 * "Terminal" (no AI) is last. ⇥ / ⇧⇥ in the request box switches between the installed ones.
 */
export function AgentPicker({
  agents,
  selected,
  menuOpen,
  onMenu,
  onPick,
}: {
  agents: AgentOption[];
  selected: string;
  menuOpen: boolean;
  onMenu(open: boolean): void;
  onPick(id: string): void;
}) {
  const t = useT();
  const shell = selected === "shell";
  const name = shell ? t("agent.shell") : (agents.find((a) => a.id === selected)?.name ?? pluginName(selected));
  const sorted = [...agents.filter((a) => a.installed), ...agents.filter((a) => !a.installed)];
  const pick = (id: string) => {
    onPick(id);
    onMenu(false);
  };
  return (
    <div className="dropdown-anchor agent-picker">
      <button
        className={`chip ${menuOpen ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        title={t("newTask.writerHint")}
        onClick={() => onMenu(!menuOpen)}
      >
        <AgentIcon kind={selected} size={14} />
        <span className="ellipsis">{name}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="dim" />
      </button>
      {menuOpen && (
        <Popover onClose={() => onMenu(false)}>
          <AgentList title={t("newTask.writerTitle")} agents={sorted} selected={selected} onPick={pick} />
          <div className="menu-sep" />
          {/* 不用 AI：在任务的工作目录里运行一条命令，或者只开一个终端。 */}
          <button className="menu-item" title={t("newTask.shell")} onClick={() => pick("shell")}>
            <AgentIcon kind="shell" size={14} />
            <span>{t("agent.shell")}</span>
            <span className="grow" />
            {shell && <Check size={13} strokeWidth={2} />}
          </button>
        </Popover>
      )}
    </div>
  );
}
