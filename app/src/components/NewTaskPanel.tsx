import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowUpToLine,
  Check,
  ChevronDown,
  CircleDot,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  GripVertical,
  MessagesSquare,
  Mic,
  Paperclip,
  Pencil,
  Search,
  Settings2,
  Sparkles,
  Square,
  SquareCheck,
  SquareTerminal,
  TriangleAlert,
  X,
  Zap,
} from "lucide-react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { isImagePath, pastedImages, useImageDraft } from "../lib/images";
import { DraftImages } from "./Images";

import { useI18n, useT } from "../i18n";
import { useNative, useNativePlugin } from "../lib/bundledPlugins";
import { panelContext } from "../lib/pluginContext";
import { looksLikeIssueLink, IssueMenu } from "../plugins/views";
import {
  api,
  type AgentAccount,
  type Check as EnvCheck,
  type DirectBranch,
  type IssueDraft,
  type NewTaskOptions,
  type Permission,
  type Repo,
  type Snapshot,
  type Surface,
} from "../lib/api";
import {
  agentIssue,
  agentOptions,
  agentRank,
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
import { BranchName, RepoBranchMenu } from "./BranchMenu";
import { ProjectReposDialog } from "./ProjectReposDialog";
import { onSetupReady, requestSetup } from "../lib/setup";
import { Waveform } from "./VoiceBar";
import { useTalkKey } from "../lib/voiceSwitch";
import { folderName, listOf, userProjects } from "../lib/format";
import { projectOn } from "../lib/hosts";
import { AccountPicker, accountLabel } from "./AccountPicker";
import { agentPermission, permissionName, permissionsOf } from "../lib/permissions";
import { ModelMenu, type ModelChoice } from "./ModelMenu";
import { newTaskDraftKey, readNewTaskDraft, saveNewTaskDraft, takeNewTaskDraft, type NewTaskDraft } from "../lib/newTaskDraft";
import { composing } from "../lib/platform";
import { QUICK, isQuick, projectFor } from "../lib/quick";

interface Props {
  visible?: boolean;
  /** Text to start the request with; applied each time `n` changes (search's "New task: …"). */
  seed?: { text: string; n: number };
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
  /** Opens Add project. */
  onAddProject(): void;
  onError(err: unknown): void;
  onClose(): void;
}

const ICON = { size: 14, strokeWidth: 1.75 } as const;
/** 停止输入多久后让 AI 起分支名。 */
const NAMING_DELAY_MS = 900;
const LAST_REPO_KEY = "duolo.lastRepo";
/** The other repositories chosen last time, per project: a multi-repo project's tasks often change the same ones. */
const LAST_EXTRA_KEY = "duolo.lastExtraRepos";
/** A project's folder with this many repositories or fewer is taken as one group: a new task changes them all. */
const ALL_REPOS_UP_TO = 4;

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

/**
 * `scope`: the repositories the task changes; `manage`: adding them to the project; `base:<path>`: the branch one of
 * them starts from, back to the repositories once picked; `branch`: the same for the task's only repository, from its row.
 */
type Menu = "project" | "scope" | "branch" | "manage" | "writer" | "issue" | `base:${string}` | null;


/**
 * New task (a project's +, or ⌘N), top to bottom: what to do (the request, with files, voice or an issue), where (one
 * sentence: the project, the repositories it changes, the branches they start from and the task's branch), and who
 * (the agent and its model, the rest under "More settings"). Everything has a default: write the request and press ↵;
 * ↵ with nothing written starts a blank task.
 */
export function NewTaskPanel(props: Props) {
  const { snap, voice, setVoiceTarget, defaults, onCreate, onClose } = props;
  const t = useT();
  const talkKey = useTalkKey();
  const project = props.project ?? userProjects(snap)[0]?.id ?? null;
  // A quick task: no project to choose, no git; it runs in a folder of its own (or one picked).
  const quick = isQuick(snap, project);
  const [dir, setDir] = useState<string | null>(null);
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
  const [prompt, setPrompt] = useState(props.seed?.text || saved?.text || "");
  // A later seed into the open panel: added to what is written, not over it.
  const seeded = useRef(props.seed?.n);
  useEffect(() => {
    const seed = props.seed;
    if (!seed || seed.n === seeded.current) return;
    seeded.current = seed.n;
    setPrompt((had) => (had.trim() ? `${had}\n${seed.text}` : seed.text));
  }, [props.seed]);
  const [creating, setCreating] = useState(false);
  const [more, setMore] = useState(false);
  const visible = (props.visible ?? true) && !creating;
  // New tasks without a worktree of their own (Settings → General): there is no repository or branch to pick.
  const [worktreeOn, setWorktreeOn] = useState<boolean | null>(null);
  useEffect(() => {
    if (!visible) return;
    let active = true;
    void api.worktreeForNewTasks().then(
      (on) => {
        if (active) setWorktreeOn(on);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [visible]);
  const [open, setOpen] = useState<Menu>(null);
  const outside = useRef(false);
  useEffect(() => {
    if (!visible) setOpen(null);
  }, [visible]);
  const input = useRef<HTMLTextAreaElement>(null);
  const promptRef = useRef(prompt);
  promptRef.current = prompt;

  const { repos, repo, setRepo, reload: reloadRepos } = useRepos(quick ? null : project, visible, props.onError);
  // The other repositories the task changes too (a multi-repo task): only those still in the project, not the main.
  const [extraChosen, setExtraChosen] = useState<string[]>(() => (project ? readLastExtra(project) ?? [] : []));
  useEffect(() => setExtraChosen(project ? readLastExtra(project) ?? [] : []), [project]);
  const extra = quick ? [] : extraChosen.filter((p) => p !== repo && (repos ?? []).some((r) => r.path === p));
  // The repositories the task changes, in order: the first is the main one (issues, the title's repository).
  const chosen = repo ? [repo, ...extra] : [];
  const choose = (paths: string[]) => {
    if (paths.length === 0) return;
    if (paths[0] !== repo) setRepo(paths[0]);
    setExtraChosen(paths.slice(1));
    if (project) writeLastExtra(project, paths.slice(1));
  };
  // At least one stays chosen: a task in a project with repositories changes one of them.
  const toggleRepo = (path: string) =>
    chosen.includes(path) ? choose(chosen.filter((p) => p !== path)) : choose([...chosen, path]);
  // A project first used here: every repository of a multi-repo project, or of a small group found in its folder.
  // A folder of many unrelated repositories keeps only the first.
  const defaulted = useRef<string | null>(null);
  useEffect(() => {
    if (!project || quick || !repos || !repo || defaulted.current === project) return;
    defaulted.current = project;
    if (readLastExtra(project) !== null) return;
    if (repos.some((r) => r.extra) || (repos.length >= 2 && repos.length <= ALL_REPOS_UP_TO)) {
      setExtraChosen(repos.map((r) => r.path).filter((p) => p !== repo));
    }
  }, [project, quick, repos, repo]);
  // The branch each repository starts from, chosen here; unchosen, the project's default for it (applied by the
  // engine, shown here), else the one checked out in it. Kept by repository, so reordering them keeps each one's.
  const [chosenBases, setBases] = useState<Record<string, string>>({});
  // The repository to work right on that branch of, instead of making one from it. For a task of only that one.
  const [directRepo, setDirectRepo] = useState<string | null>(null);
  useEffect(() => {
    setBases({});
    setDirectRepo(null);
  }, [project]);
  const direct = chosen.length === 1 && directRepo === repo;
  const bases: Record<string, string> = {
    ...Object.fromEntries((repos ?? []).filter((r) => r.base).map((r) => [r.path, r.base!])),
    ...chosenBases,
  };
  const base = repo ? bases[repo] ?? null : null;

  // Offered while a plugin providing them is on: issues as tasks, and branch names from the request.
  const issuesPlugin = useNativePlugin("task_sources", "github_issues");
  const issuesEnabled = issuesPlugin != null;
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
  // A task that reviews a pull or merge request: its prompt only. Not linked as the task's issue, so publishing
  // this task never says it fixes that review.
  const loadReview = async (number: number) => {
    if (!repo || !issuesPlugin) return;
    const request = ++issueRequest.current;
    setLoadingIssue(true);
    try {
      const result = await panelContext(issuesPlugin).run<{ prompt: string }>("review", [repo, String(number)]);
      if (request === issueRequest.current) {
        setPrompt((had) => (had.trim() ? `${result.prompt.trimEnd()}\n\n${had.trim()}` : result.prompt));
        refocus();
      }
    } catch (err) {
      if (request === issueRequest.current) props.onError(err);
    } finally {
      if (request === issueRequest.current) setLoadingIssue(false);
    }
  };
  // A quick task has no branch to name, nor has one that works on a branch already there.
  const branch = useBranchName(prompt, issue !== null || quick || direct || !namingEnabled || worktreeOn === false, visible);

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
  const toQuick = () => {
    if (!quick) props.onProjectChange(QUICK, "");
    refocus();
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
  const canStart = (!!current || project === QUICK) && (quick || repos !== null) && !resolvingAuto &&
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
      let target: string;
      try {
        target = await projectFor(project);
      } catch (err) {
        props.onError(err);
        return;
      }
      created = await onCreate(target, prompt.trim(), {
        repo: quick ? null : repo,
        repos: extra,
        bases: Object.fromEntries(extra.filter((p) => chosenBases[p]).map((p) => [p, chosenBases[p]])),
        dir: quick ? dir : null,
        base: repo ? chosenBases[repo] ?? null : null,
        branch: direct ? null : branch.value,
        onBase: direct,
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
    const files = await openDialog({ multiple: true, defaultPath: repo ?? current?.root });
    const list = Array.isArray(files) ? files : typeof files === "string" ? [files] : [];
    // Images go with the request as images (when the agent isn't a plain terminal); other files by their path.
    const images = shell ? [] : list.filter(isImagePath);
    if (images.length > 0) pics.addPaths(images);
    const others = list.filter((f) => !images.includes(f));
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
  const toggle = (menu: Menu) => setOpen(open === menu ? null : menu);
  const autoBranch = issue ? `duolo/…-${issue.branchLabel}` : null;

  const projectSlot = (
    <div className="dropdown-anchor">
      <button
        className={`chip project-chip ${open === "project" ? "is-open" : ""}`}
        title={quick ? t("quick.hint") : current ? `${t("newTask.project")} · ${current.root}` : undefined}
        onClick={() => toggle("project")}
      >
        {quick ? <Zap size={13} strokeWidth={1.75} /> : <Folder size={13} strokeWidth={1.75} />}
        <span className="ellipsis">{quick ? t("newTask.modeQuick") : current?.name ?? t("newTask.chooseProject")}</span>
        <ChevronDown size={12} strokeWidth={1.75} className="chip-caret" />
      </button>
      {open === "project" && (
        <ProjectMenu
          snap={snap}
          selected={quick ? QUICK : project}
          onPick={(id) => {
            const next = snap.projects.find((p) => p.id === id);
            if (next) props.onProjectChange(id, next.root);
            refocus();
          }}
          onQuick={toQuick}
          // The project's repositories, to add one (cloned from GitHub or already here) or set where tasks start.
          onManage={!quick && repos ? () => setOpen("manage") : undefined}
          onAddProject={() => {
            setOpen(null);
            props.onAddProject();
          }}
          onClose={() => setOpen(null)}
        />
      )}
    </div>
  );
  // The repositories the task changes, each with the branch it starts from; they open the repositories menu.
  const chosenRepos = chosen.map((p) => repos?.find((r) => r.path === p)).filter((r): r is Repo => !!r);
  const reposSlot = (
    <button className={`chip repos-chip ${open === "scope" ? "is-open" : ""}`} title={t("newTask.scopeRepos")} onClick={() => toggle("scope")}>
      {chosenRepos.slice(0, 3).map((r) => (
        <span key={r.path} className="repo-pill">
          <span className="ellipsis">{repoLabel(r)}</span>
          <span className="repo-pill-base mono">
            <BranchName repo={r.path} project={project!} base={bases[r.path] ?? null} />
          </span>
        </span>
      ))}
      {chosenRepos.length > 3 && <span className="dim">+{chosenRepos.length - 3}</span>}
      <ChevronDown size={12} strokeWidth={1.75} className="chip-caret" />
    </button>
  );
  const baseSlot = (
    <button
      className={`chip mono base-chip ${open === "branch" ? "is-open" : ""}`}
      title={t(direct ? "newTask.branchToWorkOn" : "newTask.baseBranch")}
      onClick={() => toggle("branch")}
    >
      <GitBranch size={12} strokeWidth={1.75} />
      {repo && <BranchName repo={repo} project={project!} base={base} />}
      <ChevronDown size={12} strokeWidth={1.75} className="chip-caret" />
    </button>
  );
  const branchSlot = <BranchField branch={branch} namingEnabled={namingEnabled} auto={autoBranch} slot="where" />;
  // Whether the task gets a new branch or works right on the one picked: chosen where the branch is.
  const branchMode = chosen.length === 1 && (
    <div className="segmented branch-mode" role="group">
      <button className={direct ? "" : "is-on"} aria-pressed={!direct} onClick={() => setDirectRepo(null)}>
        {t("newTask.newBranch")}
      </button>
      <button
        className={direct ? "is-on" : ""}
        aria-pressed={direct}
        title={t("newTask.workDirectlyHint")}
        onClick={() => setDirectRepo(repo)}
      >
        {t("newTask.workDirectly")}
      </button>
    </div>
  );
  const baseMenu = (path: string, done: () => void) => project && (
    <RepoBranchMenu
      repo={path}
      project={project}
      title={direct ? t("newTask.branchToWorkOn") : undefined}
      mode={branchMode}
      selected={bases[path] ?? null}
      onPick={(b) => {
        setBases((had) => ({ ...had, [path]: b }));
        done();
      }}
      onClose={() => setOpen(null)}
    />
  );
  // The branch it starts from (with several repositories, shown where they are) and the new one, or the one it works
  // right on.
  const branchRow = (withBase: boolean) => (
    <>
      {(withBase || direct) && baseSlot}
      {withBase && !direct && <span className="dim field-arrow">→</span>}
      {!direct && branchSlot}
      {open === "branch" && repo && baseMenu(repo, refocus)}
    </>
  );
  const folderSlot = (
    <>
      <button
        className="chip"
        title={dir ?? t("quick.newFolderHint")}
        onClick={async () => {
          const picked = await openDialog({ directory: true, defaultPath: dir ?? undefined });
          if (typeof picked === "string") setDir(picked);
          input.current?.focus();
        }}
      >
        <FolderPlus size={13} strokeWidth={1.75} />
        <span className="ellipsis">{dir ? folderName(dir) : t("newTask.newEmptyFolder")}</span>
      </button>
      {dir && (
        <button className="chip-x" title={t("quick.useNewFolder")} onClick={() => setDir(null)}>
          <X size={12} strokeWidth={1.75} />
        </button>
      )}
    </>
  );
  const setupSlot = (
    <button className={`chip ${open === "manage" ? "is-open" : ""}`} title={t("newTask.noRepoHint")} onClick={() => toggle("manage")}>
      <FolderGit2 size={13} strokeWidth={1.75} />
      <span className="ellipsis">{t("newTask.setUpGit")}</span>
    </button>
  );
  // The menus a row opens, shown under it.
  const scopeMenus = (
    <>
      {open === "scope" && project && repos && (
        <ScopeMenu
          project={project}
          repos={repos}
          chosen={chosen}
          bases={bases}
          label={repoLabel}
          branch={branch}
          namingEnabled={namingEnabled}
          autoBranch={autoBranch}
          direct={direct}
          onToggle={toggleRepo}
          onOrder={choose}
          onBase={(path) => setOpen(`base:${path}`)}
          onManage={() => setOpen("manage")}
          onClose={() => setOpen(null)}
        />
      )}
      {open?.startsWith("base:") && baseMenu(open.slice("base:".length), () => setOpen("scope"))}
    </>
  );
  // Not in a row: adding or taking off a repository changes which rows there are, and it would open again from the start.
  const manageDialog = (
    <>
      {open === "manage" && project && (
        <ProjectReposDialog
          project={{ id: project, name: current?.name ?? "" }}
          label={repoLabel}
          locked={chosen}
          onAdded={(path) => {
            // The project's first: the one the task changes. Another: also changed by it, the main one kept.
            if (!repo) void reloadRepos(path);
            else void reloadRepos(undefined, repo).then(() => {
              if (path !== repo && !extra.includes(path)) choose([...chosen, path]);
            });
          }}
          onDone={() => {
            // Its default branches may have changed.
            void reloadRepos(undefined, repo ?? undefined);
            setOpen(null);
            refocus();
          }}
          onError={props.onError}
        />
      )}
    </>
  );
  // Where, a row each and only those that apply: several repositories show which, one its branch, none setting up git.
  const whereRows: [string, ReactNode][] = quick
    ? [[t("newTask.fieldFolder"), folderSlot]]
    : worktreeOn === false
      ? [[t("newTask.fieldGit"), <span className="dim">{t("newTask.inPlaceHint")}</span>]]
      : !repos
      ? []
      : repos.length === 0
        ? [[t("newTask.fieldGit"), setupSlot]]
        : repos.length === 1
          ? [[t("newTask.fieldBranch"), branchRow(true)]]
          : [[t("newTask.fieldRepos"), <>{reposSlot}{scopeMenus}</>], [t("newTask.fieldBranch"), branchRow(false)]];

  // Who: the agent and its model; the rest folded under the settings at the row's end, summed up there.
  const showSurface = chatCapable && !chatOnly;
  const showPermission = !shell && !!launchSettings;
  const showAccount = !shell && !!project && !projectOn(project);
  const accountsShown = showAccount && accounts !== null && accounts.length >= 2;
  const permissionNow = (() => {
    if (!launchSettings) return null;
    const wanted = permission ?? agentPermission(launchSettings, choice.writer);
    return permissionsOf(choice.writer, runSurface).includes(wanted) ? wanted : "own";
  })();
  const accountAt = accounts && account ? accounts.findIndex((a) => a.id === account) : -1;
  const summary = [
    showSurface && t(runSurface === "chat" ? "newTask.surfaceChatShort" : "newTask.surfaceTerminalShort"),
    showPermission && permissionNow && permissionName(t, permissionNow),
    accountsShown && (accountAt >= 0 ? accountLabel(t, accounts![accountAt], accountAt) : t("accountPick.auto")),
  ].filter((x): x is string => !!x);
  const hasMore = showSurface || showPermission || showAccount;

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
        <div className="new-task-head">
          {projectSlot}
          <span className="grow" />
          <button className="icon-btn" title={t("common.collapse")} onClick={onClose}>
            <X size={15} strokeWidth={1.75} />
          </button>
        </div>

        {issuesEnabled && issue && (
          <div className="new-task-issue">
            <span className="chip issue-chip" title={issue.issue.url}>
              <CircleDot size={13} strokeWidth={1.75} className="issue-open" />
              <span className="ellipsis">
                #{issue.issue.number} {issue.issue.title}
              </span>
              <button className="chip-x" title={t("issue.remove")} onClick={dropIssue}>
                <X size={12} strokeWidth={1.75} />
              </button>
            </span>
          </div>
        )}

        <textarea
          ref={input}
          className="new-task-input"
          rows={3}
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
            // An issue link pasted into the empty box: the issue is read in.
            if (!issuesEnabled || issue || !repo || prompt.trim() || !looksLikeIssueLink(text)) return;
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

        {/* Where and who: a row each, a short label and what's chosen, which opens its menu under it. */}
        <section className="new-task-fields">
          {whereRows.map(([label, value]) => (
            <Field key={label} label={label}>
              {value}
            </Field>
          ))}
          {direct && !quick && worktreeOn !== false && repo && project && (
            <DirectNote repo={repo} project={project} branch={base} />
          )}
          <Field label={t("newTask.fieldAgent")}>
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
            {picksModel && project && (
              <ModelMenu
                key={JSON.stringify([choice.writer, account, host])}
                agent={choice.writer}
                account={listAccount}
                onAutoAccount={onAutoAccount}
                signedOut={signedIn === false}
                surface={runSurface}
                // A remote host lists its agents' models there: typed in only.
                listed={!projectOn(project)}
                value={model}
                onPick={(m) => {
                  pickedAgents.current = true;
                  setSelection({ owner, model: m });
                  refocus();
                }}
              />
            )}
            <span className="grow" />
            {hasMore && (
              <button
                className={`chip more-chip ${more ? "is-open" : ""}`}
                aria-expanded={more}
                title={t(more ? "newTask.fewerSettings" : "newTask.moreSettings")}
                onClick={() => setMore(!more)}
              >
                <Settings2 size={13} strokeWidth={1.75} />
                <span className="ellipsis">{summary.length > 0 ? summary.join(" · ") : t("newTask.moreSettings")}</span>
                <ChevronDown size={12} strokeWidth={1.75} className={more ? "is-flipped" : ""} />
              </button>
            )}
          </Field>
          {/* Hidden, not unmounted: the account picker resolves which account Auto is, for the model above. */}
          <div className="new-task-more" hidden={!more}>
            {showSurface && (
              <div className="more-row">
                <span className="more-label">{t("newTask.surface")}</span>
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
                <span className="dim">{t(runSurface === "chat" ? "newTask.surfaceChatShort" : "newTask.surfaceTerminalShort")}</span>
              </div>
            )}
            {showPermission && launchSettings && (
              <div className="more-row">
                <span className="more-label">{t("newTask.permission")}</span>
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
                {permissionNow && <span className="dim">{permissionName(t, permissionNow)}</span>}
              </div>
            )}
            {/* A remote host's accounts are its own: picked there. Shown with two accounts or more. */}
            {showAccount && (
              <div className="more-row" hidden={!accountsShown}>
                <span className="more-label">{t("newTask.account")}</span>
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
              </div>
            )}
          </div>
        </section>

        {/* What goes with the request (files, the voice, an issue), then starting. */}
        <div className="new-task-foot">
          <button className="tool-btn" title={t("newTask.attach")} aria-label={t("newTask.attach")} onClick={() => void attach()}>
            <Paperclip size={14} strokeWidth={1.75} />
          </button>
          {voice.enabled && (
            <button
              className={`tool-btn ${recording ? "is-recording" : ""}`}
              disabled={voice.phase.kind === "stopping" || voice.phase.kind === "processing"}
              title={voice.phase.kind === "starting" ? t("voice.discard") : t(recording ? "voice.insert" : "voice.title", { key: talkKey })}
              onClick={voice.toggle}
            >
              <Mic size={14} strokeWidth={1.75} />
            </button>
          )}
          {repo && issuesEnabled && (
            <div className="dropdown-anchor issue-anchor">
              <button className={`tool-btn ${open === "issue" ? "is-on" : ""}`} title={t("issue.fromIssue")} onClick={() => toggle("issue")}>
                {loadingIssue ? <span className="status status-running" /> : <CircleDot size={14} strokeWidth={1.75} />}
              </button>
              {open === "issue" && issuesPlugin && (
                <IssueMenu
                  ctx={panelContext(issuesPlugin)}
                  repo={repo}
                  onPick={(ref) => {
                    setOpen(null);
                    void loadIssue(ref);
                  }}
                  onReview={(number) => {
                    setOpen(null);
                    void loadReview(number);
                  }}
                  onClose={() => setOpen(null)}
                />
              )}
            </div>
          )}
          <span className="grow" />
          <button
            className="send-btn"
            title={prompt.trim() ? t("newTask.start") : t("newTask.startBlank")}
            disabled={!canStart}
            onClick={() => void submit()}
          >
            {creating && <span className="status status-running" />}
            <span>{t(prompt.trim() ? "newTask.startButton" : "newTask.startBlankButton")}</span>
            <kbd className="send-key">↵</kbd>
          </button>
        </div>
      </div>
      {manageDialog}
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

/** The other repositories chosen last time in `project`; null when none were ever chosen there. */
function readLastExtra(project: string): string[] | null {
  try {
    const all = JSON.parse(localStorage.getItem(LAST_EXTRA_KEY) ?? "{}") as Record<string, unknown>;
    const list = all[project];
    return Array.isArray(list) ? list.filter((p): p is string => typeof p === "string") : null;
  } catch {
    return null;
  }
}

function writeLastExtra(project: string, paths: string[]) {
  try {
    const all = JSON.parse(localStorage.getItem(LAST_EXTRA_KEY) ?? "{}") as Record<string, string[]>;
    localStorage.setItem(LAST_EXTRA_KEY, JSON.stringify({ ...all, [project]: paths }));
  } catch {
    // Not remembered: the next task starts with the main repository only.
  }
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
  /** The branch name the task is made with (the AI's or one typed); null: the default name. */
  value: string | null;
  naming: boolean;
  edited: boolean;
  /**
   * Which of its fields is being edited (the sentence's, or the one in the repositories menu shown over it); null when
   * none. One at a time: both mounted as inputs, each would take the focus from the other and close.
   */
  editing: string | null;
  setEditing(editing: string | null): void;
  /** A name typed by the user; an empty one hands naming back to the AI. */
  set(name: string): void;
}

/**
 * The new branch's name: the AI names it from the request a moment after typing stops; not once the user has named it,
 * or for a task from an issue (`fixed`).
 */
function useBranchName(prompt: string, fixed: boolean, visible: boolean): BranchNameState {
  const suggestedFor = useRef<string | null>(null);
  const [suggested, setSuggested] = useState<string | null>(null);
  const [edited, setEdited] = useState<string | null>(null);
  const [naming, setNaming] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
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
      api
        .suggestBranch(text)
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
  }, [prompt, edited, fixed, visible]);

  return {
    value: edited ?? (fixed ? null : suggested),
    naming: naming && edited === null,
    edited: edited !== null,
    editing,
    setEditing,
    set: (name) => setEdited(name.trim() ? name.trim() : null),
  };
}

/**
 * What working right on `branch` (null: the one checked out) means: in a folder of its own, or, checked out in the
 * repository's folder, there and without the changes; one checked out elsewhere can't be worked on.
 */
function DirectNote({ repo, project, branch }: { repo: string; project: string; branch: string | null }) {
  const t = useT();
  const [found, setFound] = useState<DirectBranch | null>(null);
  useEffect(() => {
    let live = true;
    setFound(null);
    api.directBranch(repo, project, branch).then((b) => live && setFound(b), () => {});
    return () => {
      live = false;
    };
  }, [repo, project, branch]);
  if (!found) return <div className="branch-note">…</div>;
  const { name, here, folder } = found;
  return (
    <div className={`branch-note ${!name || folder ? "is-warning" : ""}`}>
      {!name
        ? t("newTask.directNoBranch")
        : folder
          ? t("newTask.directInUse", { branch: name, path: folder })
          : t(here ? "newTask.directHere" : "newTask.directNote", { branch: name })}
    </div>
  );
}

/** The new branch's name: the AI's (animated while it names it); a click lets the user change it. */
function BranchField({ branch, auto, namingEnabled, slot }: {
  branch: BranchNameState;
  auto: string | null;
  namingEnabled: boolean;
  /** Which field this is: see `BranchNameState.editing`. */
  slot: string;
}) {
  const t = useT();
  const [draft, setDraft] = useState("");
  if (branch.editing === slot) {
    const finish = (save: boolean) => {
      if (save) branch.set(draft);
      branch.setEditing(null);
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
        branch.setEditing(slot);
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

/** The projects to start the task in, then a quick task (in a folder of its own), then adding a project. */
function ProjectMenu({
  snap,
  selected,
  onPick,
  onQuick,
  onManage,
  onAddProject,
  onClose,
}: {
  snap: Snapshot;
  selected: string | null;
  onPick(id: string): void;
  onQuick(): void;
  /** Opens the chosen project's repositories; absent for a quick task. */
  onManage?(): void;
  onAddProject(): void;
  onClose(): void;
}) {
  const t = useT();
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  // Quick tasks are offered on their own below, not as a project.
  const all = userProjects(snap).filter((p) => p.id !== snap.scratchProject);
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
            onKeyDown={(e) => {
              if (e.key !== "Enter" || composing(e.nativeEvent) || !projects[0]) return;
              // The request box takes the focus back: this Enter must not become a new line in it.
              e.preventDefault();
              onPick(projects[0].id);
            }}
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
        {onManage && (
          <button className="menu-item" onClick={onManage}>
            <Settings2 {...ICON} className="dim" />
            <span>{t("newTask.manageRepos")}</span>
          </button>
        )}
        <button className="menu-item" title={t("quick.hint")} onClick={onQuick}>
          <Zap {...ICON} className="dim" />
          <span>{t("newTask.modeQuick")}</span>
          <span className="grow" />
          {selected === QUICK && <Check size={13} strokeWidth={2} />}
        </button>
        <button className="menu-item" onClick={onAddProject}>
          <FolderPlus {...ICON} className="dim" />
          <span>{t("addProject.title")}…</span>
        </button>
      </div>
    </Popover>
  );
}

/**
 * Where the task changes things: the project's repositories with a box each, the chosen ones first and in order (the
 * first is the main one), each with the branch it starts from; the task's branch below. "Manage repositories" holds
 * adding and removing them.
 */
function ScopeMenu({
  project,
  repos,
  chosen,
  bases,
  label,
  branch,
  namingEnabled,
  autoBranch,
  direct,
  onToggle,
  onOrder,
  onBase,
  onManage,
  onClose,
}: {
  project: string;
  repos: Repo[];
  /** The repositories the task changes, the main one first. */
  chosen: string[];
  bases: Record<string, string>;
  label(r: Repo): string;
  branch: BranchNameState;
  namingEnabled: boolean;
  autoBranch: string | null;
  /** The task works right on the branch picked: there is no new one to name. */
  direct: boolean;
  onToggle(path: string): void;
  onOrder(paths: string[]): void;
  /** Opens the menu of the branch `path` starts from. */
  onBase(path: string): void;
  /** Opens the project's repositories, to add or take off some. */
  onManage(): void;
  onClose(): void;
}) {
  const t = useT();
  const { locale } = useI18n();
  const [dragging, setDragging] = useState<{ path: string; before: string | null } | null>(null);
  const rows = [...chosen.flatMap((p) => repos.filter((r) => r.path === p)), ...repos.filter((r) => !chosen.includes(r.path))];
  const names = chosen.map((p) => repos.find((r) => r.path === p)).filter((r): r is Repo => !!r).map(label);
  const allChosen = repos.length > 0 && repos.every((r) => chosen.includes(r.path));
  /** Hold a chosen repository's handle and drag: dropped before the chosen row whose middle is under the pointer. */
  const startDrag = (e: React.MouseEvent, path: string) => {
    if (e.button !== 0) return;
    e.preventDefault();
    let before: string | null = null;
    const move = (ev: MouseEvent) => {
      const heads = [...document.querySelectorAll<HTMLElement>("[data-chosen-repo]")];
      before = heads.find((row) => {
        const r = row.getBoundingClientRect();
        return ev.clientY < r.top + r.height / 2;
      })?.dataset.chosenRepo ?? null;
      setDragging({ path, before });
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      setDragging(null);
      if (before === path) return;
      const rest = chosen.filter((p) => p !== path);
      const at = before === null ? rest.length : rest.indexOf(before);
      onOrder([...rest.slice(0, at), path, ...rest.slice(at)]);
    };
    setDragging({ path, before: null });
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  return (
    <Popover onClose={onClose}>
      <div className="scope-menu">
        <div className="menu-title row">
          <span className="grow">{t("newTask.scopeRepos")}</span>
          {repos.length > 1 && (
            <button
              className="link-btn"
              onClick={() =>
                onOrder(allChosen ? [chosen[0]] : [...chosen, ...repos.filter((r) => !chosen.includes(r.path)).map((r) => r.path)])
              }
            >
              {t(allChosen ? "newTask.keepFirstRepo" : "newTask.selectAllRepos")}
            </button>
          )}
        </div>
        <div className={`menu-list scope-repos ${dragging ? "is-dragging" : ""}`}>
          {rows.map((r) => {
            const on = chosen.includes(r.path);
            const first = chosen[0] === r.path;
            return (
              <div
                key={r.path}
                className={`scope-repo ${on ? "is-on" : ""} ${dragging?.before === r.path ? "drop-before" : ""}`}
                data-chosen-repo={on ? r.path : undefined}
              >
                {on && chosen.length > 1 ? (
                  <span className="scope-grip" title={t("newTask.dragRepo")} onMouseDown={(e) => startDrag(e, r.path)}>
                    <GripVertical size={13} strokeWidth={1.75} />
                  </span>
                ) : (
                  <span className="scope-grip" />
                )}
                <button
                  className="scope-check"
                  role="checkbox"
                  aria-checked={on}
                  // The last one chosen stays: a task changes at least one repository.
                  disabled={on && chosen.length === 1}
                  title={r.path}
                  onClick={() => onToggle(r.path)}
                >
                  {on ? <SquareCheck {...ICON} /> : <Square {...ICON} />}
                  <span className="ellipsis">{label(r)}</span>
                </button>
                {first && chosen.length > 1 && (
                  <span className="scope-first" title={t("newTask.scopeFirstHint")}>
                    {t("newTask.scopeFirst")}
                  </span>
                )}
                {on && !first && (
                  <button
                    className="icon-btn scope-up"
                    title={t("newTask.moveFirst")}
                    onClick={() => onOrder([r.path, ...chosen.filter((p) => p !== r.path)])}
                  >
                    <ArrowUpToLine size={13} strokeWidth={1.75} />
                  </button>
                )}
                <span className="grow" />
                {on && (
                  <>
                    <span className="dim scope-from">{t("newTask.scopeFrom")}</span>
                    <button
                      className="chip mono scope-base"
                      title={t("newTask.repoBaseBranch", { repo: label(r) })}
                      onClick={() => onBase(r.path)}
                    >
                      <GitBranch size={12} strokeWidth={1.75} />
                      <BranchName repo={r.path} project={project} base={bases[r.path] ?? null} />
                      <ChevronDown size={12} strokeWidth={1.75} className="dim" />
                    </button>
                  </>
                )}
              </div>
            );
          })}
          {/* Dropped after the last chosen one. */}
          {dragging && dragging.before === null && <div className="scope-drop-end" />}
        </div>
        {!direct && (
          <>
            <div className="menu-title">{t("newTask.taskBranch")}</div>
            <div className="scope-branch">
              <BranchField branch={branch} namingEnabled={namingEnabled} auto={autoBranch} slot="scope" />
            </div>
          </>
        )}
        {chosen.length > 1 && (
          <div className="menu-hint">{t("newTask.scopeResult", { repos: listOf(locale, names) })}</div>
        )}
      </div>
      <div className="menu-foot column">
        <button className="menu-item" onClick={onManage}>
          <Settings2 {...ICON} className="dim" />
          <span>{t("newTask.manageRepos")}</span>
        </button>
      </div>
    </Popover>
  );
}

/** One choice in the new-task panel: a short label, then what is chosen (which opens its menu). */
function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="field-row">
      <span className="field-label">{label}</span>
      <div className="field-value">{children}</div>
    </div>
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
      {agents
        .filter((a) => a.install)
        .sort((a, b) => agentRank(a) - agentRank(b))
        .map((a) => (
          <div key={a.id} className="install-row">
            <AgentIcon kind={a.id} size={14} />
            <div className="grow install-what">
              {agentRank(a) === 1 && <span className="install-app">{agentIssue(t, a)}</span>}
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
        {selected ? t("setup.notSignedInHint", { agent: agent.name }) : agentIssue(t, agent)}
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
