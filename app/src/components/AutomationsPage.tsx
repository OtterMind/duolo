import { useEffect, useRef, useState } from "react";
import { ArrowUpRight, ChevronLeft, Clock, Folder, MessageSquare, Pencil, Play, Plus, Trash2 } from "lucide-react";

import { useI18n, type Translate } from "../i18n";
import type { AgentOption } from "../lib/agents";
import { api, type Automation, type AutomationRun, type Snapshot } from "../lib/api";
import {
  automationKind,
  latestRun,
  needsLook,
  runCounts,
  runDuration,
  runKind,
  runsByDay,
  runTime,
} from "../lib/automations";
import { findTask, plainLine, userProjects } from "../lib/format";
import {
  describeSchedule,
  formatWhen,
  fromCron,
  PRESET_KINDS,
  switchPreset,
  toCron,
  weekdayName,
  type Preset,
} from "../lib/schedule";
import { AgentIcon } from "./AgentIcon";
import { AccountPicker } from "./AccountPicker";
import { RunKindIcon } from "./StatusIcon";
import { projectOn, taskOn } from "../lib/hosts";
import { duration } from "../lib/usage";
import { composing } from "../lib/platform";

const ICON = { size: 14, strokeWidth: 1.75 };

const PRESET_LABEL = {
  daily: "schedule.daily",
  weekdays: "schedule.weekdays",
  weekly: "schedule.weekly",
  hourly: "schedule.hourly",
  custom: "schedule.custom",
} as const;

/** Starter schedules with editable names and prompts. */
const TEMPLATES: { id: "audit" | "tests" | "weekly" | "todos"; preset: Preset }[] = [
  { id: "audit", preset: { kind: "weekdays", hour: 9, minute: 0 } },
  { id: "tests", preset: { kind: "daily", hour: 2, minute: 0 } },
  { id: "weekly", preset: { kind: "weekly", day: 5, hour: 17, minute: 0 } },
  { id: "todos", preset: { kind: "weekly", day: 1, hour: 10, minute: 0 } },
];

/** A standalone job, a new task in a project, or a message in an existing task. */
type Place = { kind: "none" } | { kind: "project"; project: string } | { kind: "task"; task: number };

const placeValue = (p: Place) => (p.kind === "none" ? "none" : p.kind === "project" ? `p:${p.project}` : `t:${p.task}`);

/** The host of the place's project or task, "" for this computer. */
const placeHost = (p: Place) =>
  p.kind === "project" ? (projectOn(p.project)?.host ?? "") : p.kind === "task" ? (taskOn(p.task)?.host ?? "") : "";

function parsePlace(value: string): Place {
  if (value.startsWith("p:")) return { kind: "project", project: value.slice(2) };
  if (value.startsWith("t:")) return { kind: "task", task: Number(value.slice(2)) };
  return { kind: "none" };
}

/** Keep the UI threshold aligned with duolo_engine::automation::FAILURES_TO_PAUSE. */
const FAILURES_TO_PAUSE = 3;
/** Keep aligned with duolo_core::model::Automation::KEEP_RUNS. */
const KEEP_RUNS = 20;
/** Runs drawn as dots on a row of the list. */
const LIST_RUNS = 10;

/** How many runs came to each kind, in this order. */
const COUNT_KEY = {
  ok: "automation.count.ok",
  attention: "automation.count.attention",
  failed: "automation.count.failed",
  running: "automation.count.running",
  stopped: "automation.count.stopped",
  skipped: "automation.count.skipped",
} as const;

/** Which automations the list shows. */
type Show = "all" | "look" | "paused";

/**
 * The automations: a list that shows each one's state, and a page per automation with its settings and run history.
 * A schedule can send a prompt to an existing task or start a new one.
 * The desktop app executes schedules while it is running.
 */
export function AutomationsPage({
  snap,
  filter,
  currentProject,
  agents,
  onFilter,
  onOpenTask,
  onError,
}: {
  snap: Snapshot;
  /** A null filter includes all projects. */
  filter: string | null;
  /** Project selected by default for a new schedule. */
  currentProject: string | null;
  agents: AgentOption[];
  onFilter(project: string | null): void;
  onOpenTask(task: number): void;
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const [editing, setEditing] = useState<Automation | "new" | null>(null);
  const [open, setOpen] = useState<number | null>(null);
  const [show, setShow] = useState<Show>("all");
  // An automation without its own agent runs the default writer: show that one, not an empty icon.
  const [writer, setWriter] = useState("");
  useEffect(() => {
    void api.agentDefaults().then((d) => setWriter(d.writer), () => {});
  }, []);
  const scratch = snap.automationsProject;
  const projectName = (id: string) =>
    id === scratch ? t("automation.noProject") : (snap.projects.find((p) => p.id === id)?.name ?? id);
  const opened = open == null ? undefined : snap.automations.find((a) => a.id === open);
  // Another project picked from the sidebar shows its list, not the page of one from the project before.
  useEffect(() => setOpen(null), [filter]);

  useEffect(() => {
    if (!editing && open == null) return;
    const onKey = (e: KeyboardEvent) => {
      // A dialog or menu above the page takes Esc; while composing with an input method, Esc only ends the composition.
      if (e.key !== "Escape" || composing(e) || document.querySelector(".context-menu, .dialog")) return;
      e.preventDefault();
      if (editing) setEditing(null);
      else setOpen(null);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [editing, open]);

  // Standalone jobs first, then the projects in sidebar order.
  const order = [scratch, ...userProjects(snap).map((p) => p.id)].filter((id): id is string => id != null);
  const rank = (project: string) => (order.indexOf(project) + order.length + 1) % (order.length + 1);
  const inProject = snap.automations
    .filter((a) => filter == null || a.project === filter)
    .sort((a, b) => rank(a.project) - rank(b.project));
  const looking = inProject.filter(needsLook);
  const paused = inProject.filter((a) => !a.enabled);
  const shown = show === "look" ? looking : show === "paused" ? paused : inProject;
  // The projects with automations, and the one filtered to (opened from its menu) even without any.
  const filters = [...new Set([...snap.automations.map((a) => a.project), ...(filter == null ? [] : [filter])])];

  const run = (id: number) =>
    api.runAutomation(id).then((tasks) => tasks[0] != null && onOpenTask(tasks[0]), onError);

  const defaultPlace = (): Place => {
    const project = opened?.project ?? filter ?? currentProject;
    return project == null || project === scratch ? { kind: "none" } : { kind: "project", project };
  };

  /** Where its runs go: a new task in a project each time, or a message in one task. */
  const whereOf = (a: Automation) => {
    if (a.task != null) {
      const task = findTask(snap, a.task)?.task;
      return task ? t("automation.inTask", { task: task.title }) : t("automation.taskGone");
    }
    return a.project === scratch ? t("automation.noProject") : t("automation.everyNewTask", { project: projectName(a.project) });
  };

  const segment = (value: Show, label: string, count?: number) => (
    <button className={`automation-seg ${show === value ? "is-on" : ""}`} aria-pressed={show === value} onClick={() => setShow(value)}>
      {value === "look" && count != null && count > 0 && <span className="automation-seg-dot" />}
      {label}
      {count != null && <span className="automation-seg-count">{count}</span>}
    </button>
  );

  return (
    <div className="automations-page">
      <div className="topbar" data-tauri-drag-region />
      <div className="automations-scroll">
        <div className="automations-body">
          {editing ? (
            <>
              <div className="automations-head">
                <h1 className="grow">{editing === "new" ? t("automation.new") : editing.name}</h1>
              </div>
              <Editor
                key={editing === "new" ? "new" : editing.id}
                snap={snap}
                automation={editing === "new" ? null : editing}
                initialPlace={defaultPlace()}
                agents={agents}
                onDone={() => setEditing(null)}
                onError={onError}
              />
            </>
          ) : opened ? (
            <Detail
              automation={opened}
              snap={snap}
              where={whereOf(opened)}
              agent={agents.find((x) => x.id === (opened.agent ?? writer))?.name ?? opened.agent ?? writer}
              agentKind={opened.agent ?? writer}
              onBack={() => setOpen(null)}
              onEdit={() => setEditing(opened)}
              onRun={() => void run(opened.id)}
              onOpenTask={onOpenTask}
              onError={onError}
            />
          ) : (
            <>
              <div className="automations-head">
                <h1 className="grow">{t("automation.title")}</h1>
                <button className="btn small" onClick={() => setEditing("new")}>
                  <Plus {...ICON} />
                  {t("automation.new")}
                </button>
              </div>
              {snap.automations.length > 0 && (
                <div className="automations-toolbar">
                  <div className="automation-segments">
                    {segment("all", t("automation.all"), inProject.length)}
                    {segment("look", t("automation.filterLook"), looking.length)}
                    {segment("paused", t("automation.paused"), paused.length)}
                  </div>
                  <span className="grow" />
                  {filters.length >= 2 && (
                    <select
                      className="text-input automation-project-filter"
                      value={filter ?? ""}
                      onChange={(e) => onFilter(e.target.value || null)}
                    >
                      <option value="">{t("automation.allProjects")}</option>
                      {filters.map((id) => (
                        <option key={id} value={id}>
                          {projectName(id)}
                        </option>
                      ))}
                    </select>
                  )}
                </div>
              )}
              {snap.automations.length === 0 ? (
                <div className="automations-empty">
                  <p>{t("automation.empty")}</p>
                  <p className="dim">{t("automation.askAgent")}</p>
                </div>
              ) : shown.length === 0 ? (
                <div className="automations-empty">
                  <p>{t("automation.noneShown")}</p>
                </div>
              ) : (
                <div className="automation-table" role="list">
                  <div className="automation-table-head" aria-hidden>
                    <span />
                    <span>{t("automation.name")}</span>
                    <span>{t("automation.schedule")}</span>
                    <span>{t("automation.nextRun")}</span>
                    <span>{t("automation.lastRuns")}</span>
                    <span />
                  </div>
                  {shown.map((a) => (
                    <Row
                      key={a.id}
                      automation={a}
                      where={whereOf(a)}
                      onOpen={() => setOpen(a.id)}
                      onRun={() => void run(a.id)}
                      onError={onError}
                    />
                  ))}
                </div>
              )}
              <p className="automation-note">{t("automation.note")}</p>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/** The automation's state: paused, or what its latest run came to. */
function StateOf({ automation: a, size = 14 }: { automation: Automation; size?: number }) {
  const { t } = useI18n();
  const kind = automationKind(a);
  const label =
    kind === "paused"
      ? t("automation.paused")
      : kind === "idle"
        ? t("automation.noRuns")
        : !a.enabled
          ? t("automation.autoPaused", { count: FAILURES_TO_PAUSE })
          : runLabel(t, latestRun(a)!);
  return <RunKindIcon kind={kind} label={label} size={size} />;
}

/** What a run came to, in a word or two; for a run that started no task, why. */
function runLabel(t: Translate, run: AutomationRun): string {
  const kind = runKind(run);
  if (kind === "skipped") return t("automation.skipped");
  if (run.result) return t(`automation.result.${run.result.status}`);
  if (kind === "stopped") return t("automation.result.stopped");
  return run.outcome === "failed" ? startFailure(t, run) : t("automation.result.running");
}

/** Why a run started no task, the same wherever it shows. */
const startFailure = (t: Translate, run: AutomationRun) =>
  run.code && run.code !== "internal"
    ? t("automation.runFailed", { reason: t(`error.${run.code}` as never, run.params) })
    : t("automation.runFailedUnknown");

/** When it runs next, or why it doesn't. */
function nextText(t: Translate, locale: string, a: Automation): string {
  if (!a.enabled) return a.autoPaused ? t("automation.autoPaused", { count: FAILURES_TO_PAUSE }) : t("automation.paused");
  return a.nextRunAt != null ? formatWhen(locale, a.nextRunAt) : t("automation.never");
}

/** One automation on the list: its state only; clicking it opens its page. */
function Row({
  automation: a,
  where,
  onOpen,
  onRun,
  onError,
}: {
  automation: Automation;
  where: string;
  onOpen(): void;
  onRun(): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  return (
    <div
      role="listitem"
      tabIndex={0}
      className={`automation-row ${a.enabled ? "" : "is-paused"}`}
      onClick={onOpen}
      onKeyDown={(e) => {
        if (e.key === "Enter" && e.target === e.currentTarget) onOpen();
      }}
    >
      <StateOf automation={a} />
      <span className="automation-cell">
        <span className="automation-name ellipsis" title={a.prompt}>
          {a.name}
        </span>
        <span className="automation-where ellipsis">{where}</span>
      </span>
      <span className="automation-schedule">{describeSchedule(t, locale, a.cron)}</span>
      <span className={`automation-next ellipsis ${a.autoPaused && !a.enabled ? "is-bad" : ""}`}>{nextText(t, locale, a)}</span>
      <span className="automation-dots">
        {a.runs
          .slice(0, LIST_RUNS)
          .reverse()
          .map((r) => (
            <span
              key={runKey(r)}
              className={`automation-dot is-${runKind(r)}`}
              title={`${formatWhen(locale, runTime(r))} · ${runLabel(t, r)}`}
            />
          ))}
      </span>
      <span className="automation-row-actions" onClick={(e) => e.stopPropagation()}>
        <button className="icon-btn automation-run-now" title={t("automation.runNow")} disabled={a.runRequested} onClick={onRun}>
          <Play {...ICON} />
        </button>
        <input
          type="checkbox"
          className="switch"
          checked={a.enabled}
          title={t(a.enabled ? "automation.pause" : "automation.resume")}
          onChange={(e) => api.setAutomationEnabled(a.id, e.target.checked).catch(onError)}
        />
      </span>
    </div>
  );
}

/** One automation's page: what it does, where and when, and its runs by day. */
function Detail({
  automation: a,
  snap,
  where,
  agent,
  agentKind,
  onBack,
  onEdit,
  onRun,
  onOpenTask,
  onError,
}: {
  automation: Automation;
  snap: Snapshot;
  where: string;
  agent: string;
  agentKind: string;
  onBack(): void;
  onEdit(): void;
  onRun(): void;
  onOpenTask(task: number): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const [removing, setRemoving] = useState(false);
  const [skipped, setSkipped] = useState(true);
  // The latest run that has something to read opens by itself.
  const [expanded, setExpanded] = useState<number | null>(() => {
    const i = a.runs.findIndex((r) => r.result != null);
    return i < 0 ? null : runKey(a.runs[i]);
  });
  const counts = runCounts(a.runs);
  const stats = (Object.keys(COUNT_KEY) as (keyof typeof COUNT_KEY)[])
    .filter((k) => counts[k] > 0)
    .map((k) => t(COUNT_KEY[k], { count: counts[k] }))
    .join(" · ");
  const visible = skipped ? a.runs : a.runs.filter((r) => runKind(r) !== "skipped");
  const kind = automationKind(a);
  const task = a.task != null ? findTask(snap, a.task)?.task : undefined;

  return (
    <>
      <div className="automations-head">
        <button className="icon-btn" title={t("automation.title")} onClick={onBack}>
          <ChevronLeft {...ICON} />
        </button>
        <StateOf automation={a} size={16} />
        <h1 className="grow ellipsis">{a.name}</h1>
        {removing ? (
          <>
            <button className="btn small" onClick={() => setRemoving(false)}>
              {t("common.cancel")}
            </button>
            <button
              className="btn small primary danger"
              onClick={() => {
                onBack();
                api.removeAutomation(a.id).catch(onError);
              }}
            >
              {t("automation.remove")}
            </button>
          </>
        ) : (
          <>
            <button className="btn small" disabled={a.runRequested} onClick={onRun}>
              <Play {...ICON} />
              {t("automation.runNow")}
            </button>
            <button className="icon-btn" title={t("automation.edit")} onClick={onEdit}>
              <Pencil {...ICON} />
            </button>
            <button className="icon-btn" title={t("automation.remove")} onClick={() => setRemoving(true)}>
              <Trash2 {...ICON} />
            </button>
            <input
              type="checkbox"
              className="switch"
              checked={a.enabled}
              title={t(a.enabled ? "automation.pause" : "automation.resume")}
              onChange={(e) => api.setAutomationEnabled(a.id, e.target.checked).catch(onError)}
            />
          </>
        )}
      </div>

      <div className={`automation-meta ${kind === "failed" && !a.enabled ? "is-bad" : ""}`}>
        <span>
          <Clock {...ICON} />
          {describeSchedule(t, locale, a.cron)}
          {" · "}
          {a.enabled && a.nextRunAt != null ? t("automation.next", { when: formatWhen(locale, a.nextRunAt) }) : nextText(t, locale, a)}
        </span>
        <span>
          {a.task != null ? <MessageSquare {...ICON} /> : <Folder {...ICON} />}
          {task ? (
            <button className="link-btn" onClick={() => onOpenTask(task.id)}>
              {where}
            </button>
          ) : (
            where
          )}
        </span>
        {a.task == null && (
          <span>
            <AgentIcon kind={agentKind} size={13} />
            {agent}
          </span>
        )}
      </div>

      <div className="automation-section">
        <span className="automation-section-label">{t("automation.prompt")}</span>
        <div className="automation-prompt-text">{a.prompt}</div>
      </div>

      <div className="automation-section">
        <div className="automation-history-head">
          <h2>{t("automation.history")}</h2>
          {a.runs.length > 0 && <span className="dim">{t("automation.runStats", { count: a.runs.length, stats })}</span>}
          <span className="grow" />
          {counts.skipped > 0 && (
            <label className="automation-skip-toggle">
              <input type="checkbox" checked={skipped} onChange={(e) => setSkipped(e.target.checked)} />
              {t("automation.showSkipped")}
            </label>
          )}
        </div>
        {a.runs.length === 0 ? (
          <p className="automation-preview">{t("automation.noRuns")}</p>
        ) : (
          <>
            <div className="automation-strip">
              {[...a.runs].reverse().map((r) => (
                <span
                  key={runKey(r)}
                  className={`automation-bar is-${runKind(r)}`}
                  title={`${formatWhen(locale, runTime(r))} · ${runLabel(t, r)}`}
                />
              ))}
            </div>
            {runsByDay(visible).map((day) => (
              <section key={day.day} className="automation-day">
                <h3>{dayLabel(t, locale, day.day)}</h3>
                <ul className="automation-runs">
                  {day.runs.map((r) => (
                    <RunItem
                      key={runKey(r)}
                      run={r}
                      snap={snap}
                      open={expanded === runKey(r)}
                      onToggle={() => setExpanded(expanded === runKey(r) ? null : runKey(r))}
                      onOpenTask={onOpenTask}
                    />
                  ))}
                </ul>
              </section>
            ))}
          </>
        )}
        <p className="automation-note">{t("automation.keepsRuns", { count: KEEP_RUNS })}</p>
      </div>
    </>
  );
}

/** Tells runs apart: no two have the same time and start. */
const runKey = (r: AutomationRun) => r.scheduledFor * 1_000_003 + r.at;

/** Today, yesterday, or the date. */
function dayLabel(t: Translate, locale: string, day: number): string {
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() / 1000;
  if (day === today) return t("automation.today");
  // Not today minus 24 hours: a day changing the clocks is 23 or 25 hours long.
  if (day === new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime() / 1000) return t("automation.yesterday");
  return new Date(day * 1000).toLocaleDateString(locale, { month: "short", day: "numeric", weekday: "short" });
}

/** One run: its time and result in a line; opened, the whole summary and its task. */
function RunItem({
  run,
  snap,
  open,
  onToggle,
  onOpenTask,
}: {
  run: AutomationRun;
  snap: Snapshot;
  open: boolean;
  onToggle(): void;
  onOpenTask(task: number): void;
}) {
  const { t, locale } = useI18n();
  const kind = runKind(run);
  const task = findTask(snap, run.task)?.task;
  let text: string;
  switch (run.outcome) {
    case "starting":
      text = t("automation.runStarting");
      break;
    case "started":
      text = task ? task.title : t("automation.runClosed");
      break;
    case "skipped":
      text = t(`automation.skip.${run.code ?? "missed"}` as never);
      break;
    case "failed":
      text = startFailure(t, run);
      break;
  }
  const summary = run.result ? plainLine(run.result.summary) : "";
  const took = runDuration(run);
  const opens = run.result != null || task != null;
  return (
    <li className={`automation-run is-${kind} ${open ? "is-open" : ""}`}>
      <button className="automation-run-line" disabled={!opens} aria-expanded={opens ? open : undefined} onClick={onToggle}>
        <span className="automation-run-time">
          {new Date(runTime(run) * 1000).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" })}
        </span>
        {kind !== "skipped" && (
          <span className={`automation-chip is-${kind}`}>
            {run.outcome === "failed" ? t("automation.runFailedUnknown") : runLabel(t, run)}
          </span>
        )}
        {run.manual && <span className="dim">{t("automation.manual")}</span>}
        <span className="grow ellipsis">{open ? "" : summary || text}</span>
        {took != null && <span className="dim">{t("automation.took", { duration: duration(t, took) })}</span>}
      </button>
      {open && (
        <div className="automation-run-body">
          {run.result?.summary ? <div className="automation-run-summary">{run.result.summary}</div> : <div>{text}</div>}
          <div className="automation-run-foot">
            {task ? (
              <button className="btn small" onClick={() => onOpenTask(task.id)}>
                {t("automation.openTask", { task: task.title })}
                <ArrowUpRight {...ICON} />
              </button>
            ) : (
              run.outcome === "started" && <span className="dim">{t("automation.taskGone")}</span>
            )}
            {run.result && <span className="dim">{t(run.result.reported ? "automation.reported" : "automation.recorded")}</span>}
          </div>
        </div>
      )}
    </li>
  );
}

function Editor({
  snap,
  automation,
  initialPlace,
  agents,
  onDone,
  onError,
}: {
  snap: Snapshot;
  automation: Automation | null;
  initialPlace: Place;
  agents: AgentOption[];
  onDone(): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const scratch = snap.automationsProject;
  const [name, setName] = useState(automation?.name ?? "");
  const [prompt, setPrompt] = useState(automation?.prompt ?? "");
  const [place, setPlace] = useState<Place>(() =>
    !automation
      ? initialPlace
      : automation.task != null
        ? { kind: "task", task: automation.task }
        : automation.project === scratch
          ? { kind: "none" }
          : { kind: "project", project: automation.project },
  );
  const [agent, setAgent] = useState<string | null>(automation?.agent ?? null);
  const [account, setAccount] = useState<string | null>(automation?.account ?? null);
  const [preset, setPreset] = useState<Preset>(() =>
    automation ? fromCron(automation.cron) : { kind: "weekdays", hour: 9, minute: 0 },
  );
  const [next, setNext] = useState<{ at: number | null } | { invalid: true } | null>(null);
  const [saving, setSaving] = useState(false);
  const promptBox = useRef<HTMLTextAreaElement>(null);
  const cron = toCron(preset);
  // Where it is saved and runs, "" for this computer: an existing one stays on its host (saving goes there by its
  // number), so only that host's projects and tasks are offered; a new one goes to its place's. Its account is a
  // folder on that host.
  const home = automation ? (taskOn(automation.id)?.host ?? "") : null;
  const hostOf = (p: Place) => home ?? placeHost(p);
  const offered = (p: Place) => home == null || placeHost(p) === home;
  const installed = agents.filter((a) => a.installed);
  const projects = userProjects(snap).filter((p) => p.id !== scratch && offered({ kind: "project", project: p.id }));
  const tasks = userProjects(snap).flatMap((p) =>
    p.tasks.filter((x) => !x.untitled && offered({ kind: "task", task: x.id })).map((task) => ({ task, project: p })),
  );

  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    promptBox.current?.focus();
    return () => { active.current = false; };
  }, []);

  // Preview the next occurrence and report invalid custom schedules.
  useEffect(() => {
    let alive = true;
    const timer = window.setTimeout(() => {
      api.previewSchedule(cron).then(
        (at) => alive && setNext({ at }),
        () => alive && setNext({ invalid: true }),
      );
    }, 200);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [cron]);

  const invalid = next != null && "invalid" in next;
  // A destination can disappear while editing. A select with no matching option would display "No project".
  const missing = place.kind === "task" && !tasks.some(({ task }) => task.id === place.task)
    ? t("automation.taskGone")
    : place.kind === "project" && !projects.some((project) => project.id === place.project)
      ? t("error.projectNotFound")
      : null;
  const canSave = prompt.trim() !== "" && !invalid && !saving && !missing;
  const save = async () => {
    if (!canSave) return;
    setSaving(true);
    try {
      await api.saveAutomation(automation?.id ?? null, {
        name: name.trim(),
        project: place.kind === "project" ? place.project : null,
        task: place.kind === "task" ? place.task : null,
        prompt: prompt.trim(),
        agent: place.kind === "task" ? null : agent,
        base: place.kind === "project" && automation?.project === place.project ? automation.base : null,
        cron,
        // Kept as it is (the command line can give one to the default agent) until the user picks another.
        account: place.kind === "task" ? null : account,
      });
      // This editor may have been dismissed and another one opened while saving.
      if (active.current) onDone();
    } catch (err) {
      onError(err);
      setSaving(false);
    }
  };

  const time = (p: { hour: number; minute: number }) => (
    <input
      type="time"
      className="text-input time-input"
      value={`${String(p.hour).padStart(2, "0")}:${String(p.minute).padStart(2, "0")}`}
      onChange={(e) => {
        const [h, m] = e.target.value.split(":").map(Number);
        if (Number.isInteger(h) && Number.isInteger(m)) setPreset({ ...preset, hour: h, minute: m } as Preset);
      }}
    />
  );

  return (
    <>
      {!automation && (
        <div className="handoff-field">
          <span className="handoff-label">{t("automation.templates")}</span>
          <div className="handoff-agents">
            {TEMPLATES.map((tpl) => (
              <button
                key={tpl.id}
                className="chip"
                onClick={() => {
                  setName(t(`automation.template.${tpl.id}.name`));
                  setPrompt(t(`automation.template.${tpl.id}.prompt`));
                  setPreset(tpl.preset);
                  promptBox.current?.focus();
                }}
              >
                {t(`automation.template.${tpl.id}.name`)}
              </button>
            ))}
          </div>
        </div>
      )}

      <label className="handoff-field">
        <span className="handoff-label">{t("automation.prompt")}</span>
        <textarea
          ref={promptBox}
          className="text-input automation-prompt"
          rows={4}
          value={prompt}
          placeholder={t("automation.promptPlaceholder")}
          onChange={(e) => setPrompt(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && !composing(e.nativeEvent)) void save();
          }}
        />
      </label>

      <label className="handoff-field">
        <span className="handoff-label">{t("automation.where")}</span>
        <select
          className="text-input"
          value={placeValue(place)}
          onChange={(e) => {
            const next = parsePlace(e.target.value);
            // Saved on another host: the account is a folder on this one, not one of its.
            if (hostOf(next) !== hostOf(place)) setAccount(null);
            setPlace(next);
          }}
        >
          {missing && <option disabled value={placeValue(place)}>{missing}</option>}
          <option value="none">{t("automation.noProject")}</option>
          {projects.length > 0 && (
            <optgroup label={t("automation.whereNewTask")}>
              {projects.map((p) => (
                <option key={p.id} value={`p:${p.id}`}>
                  {p.name}
                </option>
              ))}
            </optgroup>
          )}
          {tasks.length > 0 && (
            <optgroup label={t("automation.whereInTask")}>
              {tasks.map(({ task, project }) => (
                <option key={task.id} value={`t:${task.id}`}>
                  {`${project.id === scratch ? t("automation.noProject") : project.name} · ${task.title}`}
                </option>
              ))}
            </optgroup>
          )}
        </select>
        <span className="automation-preview">
          {t(
            place.kind === "none"
              ? "automation.whereNoneHint"
              : place.kind === "project"
                ? "automation.whereNewTaskHint"
                : "automation.whereInTaskHint",
          )}
        </span>
      </label>

      <label className="handoff-field">
        <span className="handoff-label">{t("automation.name")}</span>
        <input
          className="text-input"
          value={name}
          placeholder={t("automation.namePlaceholder")}
          onChange={(e) => setName(e.target.value)}
        />
      </label>

      {place.kind !== "task" && (
        <div className="handoff-field">
          <span className="handoff-label">{t("automation.agent")}</span>
          <div className="handoff-agents">
            <button
              className={`chip ${agent == null ? "is-open" : ""}`}
              aria-pressed={agent == null}
              onClick={() => {
                // Another kind of agent than before: its account isn't one of the new agent's.
                if (agent != null) setAccount(null);
                setAgent(null);
              }}
            >
              {t("automation.defaultAgent")}
            </button>
            {installed.map((a) => (
              <button
                key={a.id}
                className={`chip ${a.id === agent ? "is-open" : ""}`}
                aria-pressed={a.id === agent}
                onClick={() => {
                  if (a.id !== agent) setAccount(null);
                  setAgent(a.id);
                }}
              >
                <AgentIcon kind={a.id} size={13} />
                {a.name}
              </button>
            ))}
          </div>
          {/* The agent's accounts, once one is picked (an account belongs to a kind of agent). */}
          {agent != null && hostOf(place) === "" && (
            <AccountPicker agent={agent} value={account} onPick={setAccount} />
          )}
        </div>
      )}

      <div className="handoff-field">
        <span className="handoff-label">{t("automation.when")}</span>
        <div className="handoff-agents">
          {PRESET_KINDS.map((kind) => (
            <button
              key={kind}
              className={`chip ${preset.kind === kind ? "is-open" : ""}`}
              aria-pressed={preset.kind === kind}
              onClick={() => setPreset(switchPreset(preset, kind))}
            >
              {t(PRESET_LABEL[kind])}
            </button>
          ))}
        </div>
        <div className="schedule-inputs">
          {preset.kind === "weekly" && (
            <select
              className="text-input"
              value={preset.day}
              onChange={(e) => setPreset({ ...preset, day: Number(e.target.value) })}
            >
              {[1, 2, 3, 4, 5, 6, 0].map((d) => (
                <option key={d} value={d}>
                  {weekdayName(locale, d)}
                </option>
              ))}
            </select>
          )}
          {(preset.kind === "daily" || preset.kind === "weekdays" || preset.kind === "weekly") && time(preset)}
          {preset.kind === "hourly" && (
            <label className="schedule-minute">
              {t("schedule.atMinute")}
              <input
                type="number"
                min={0}
                max={59}
                className="text-input"
                value={preset.minute}
                onChange={(e) => {
                  const m = Number(e.target.value);
                  if (Number.isInteger(m) && m >= 0 && m <= 59) setPreset({ kind: "hourly", minute: m });
                }}
              />
            </label>
          )}
          {preset.kind === "custom" && (
            <input
              className="text-input mono grow"
              value={preset.cron}
              placeholder="0 9 * * 1-5"
              spellCheck={false}
              onChange={(e) => setPreset({ kind: "custom", cron: e.target.value })}
            />
          )}
        </div>
        <span className={`automation-preview ${invalid ? "is-invalid" : ""}`}>
          {next == null
            ? " "
            : "invalid" in next
              ? t("schedule.invalid")
              : next.at != null
                ? t("automation.next", { when: formatWhen(locale, next.at) })
                : t("automation.never")}
          {preset.kind === "custom" && !invalid && ` · ${t("schedule.customHint")}`}
        </span>
      </div>

      <div className="dialog-actions">
        <button className="btn" onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button className="btn primary" disabled={!canSave} onClick={() => void save()}>
          {saving ? t("common.pleaseWait") : t(automation ? "automation.save" : "automation.create")}
        </button>
      </div>
    </>
  );
}
