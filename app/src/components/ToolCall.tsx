import { useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronRight, FilePen, FileText, Globe, Search, SquareTerminal, Trash2, Wrench } from "lucide-react";

import { useT } from "../i18n";
import { api, type AgentRef, type TaskEvent, type ToolDetail } from "../lib/api";
import { isCommandTool } from "../lib/plugins";

export type Tool = Extract<TaskEvent, { type: "tool" }>;

export function ToolIcon({ tool }: { tool: string }) {
  const props = { size: 13, strokeWidth: 1.75, className: "chat-tool-icon" };
  const name = tool.toLowerCase();
  if (name === "read") return <FileText {...props} />;
  if (name === "edit" || name === "write" || name === "move") return <FilePen {...props} />;
  if (isCommandTool(name)) return <SquareTerminal {...props} />;
  if (name === "search" || name === "grep" || name === "glob") return <Search {...props} />;
  if (name === "fetch" || name === "websearch" || name === "webfetch") return <Globe {...props} />;
  if (name === "delete") return <Trash2 {...props} />;
  return <Wrench {...props} />;
}

export function Lines({ insertions = 0, deletions = 0 }: { insertions?: number; deletions?: number }) {
  if (!insertions && !deletions) return null;
  return (
    <span className="chat-lines">
      {insertions > 0 && <span className="diff-file-ins">+{insertions}</span>}
      {deletions > 0 && <span className="diff-file-del">−{deletions}</span>}
    </span>
  );
}

/** One tool call: what it was, and once opened what it was given and gave back. */
export function ToolRow({ item, onToggle }: { item: Tool; onToggle(row: HTMLElement): void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const { call } = item;
  const row = (
    <>
      <ToolIcon tool={item.tool} />
      <span className="chat-tool-name">{item.tool}</span>
      {item.target && <span className="chat-tool-target">{item.target}</span>}
      {call && <Lines {...call} />}
      {call?.failed && <span className="chat-tool-failed">{t("chat.toolFailed")}</span>}
    </>
  );
  // From before calls were kept, or from a terminal: there is nothing more to it.
  if (!call) return <div className="chat-tool">{row}</div>;
  return (
    <div className="chat-call">
      <button
        className="chat-tool"
        aria-expanded={open}
        onClick={(e) => {
          setOpen(!open);
          onToggle(e.currentTarget.parentElement!);
        }}
      >
        {row}
        {open ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />}
      </button>
      {open && <CallDetail task={item.task} agent={item.agent} call={call.id} />}
    </div>
  );
}

/** `version`: changes when a call still under way has more to show. `path`: only what it changed in that file. */
export function CallDetail({ call, version, path, ...ref }: AgentRef & { call: string; version?: string; path?: string }) {
  const t = useT();
  const [detail, setDetail] = useState<ToolDetail | null | undefined>(undefined);
  useEffect(() => {
    let alive = true;
    api.toolDetail(ref, call).then(
      (found) => alive && setDetail(found),
      () => alive && setDetail(null),
    );
    return () => void (alive = false);
  }, [ref.task, ref.agent, call, version]);
  if (detail === undefined) return <div className="chat-call-note">{t("changes.loading")}</div>;
  if (!detail || !(detail.input || detail.output || detail.files.length || detail.steps.length)) {
    return <div className="chat-call-note">{t("chat.noDetail")}</div>;
  }
  // The one file may be named another way (cut short in the event): then all are shown.
  const ofPath = detail.files.filter((file) => file.path === path);
  const files = ofPath.length ? ofPath : detail.files;
  return (
    <div className="chat-call-body">
      {files.map((file, i) => (
        <Patch key={i} path={!ofPath.length && files.length > 1 ? file.path : ""} patch={file.patch} />
      ))}
      {detail.input && <pre>{detail.input}</pre>}
      {detail.steps.length > 0 && (
        <div className="chat-steps">
          {detail.steps.map((step, i) =>
            step.tool ? (
              <div key={i} className="chat-tool">
                <ToolIcon tool={step.tool} />
                <span className="chat-tool-name">{step.tool}</span>
                <span className="chat-tool-target">{step.target}</span>
              </div>
            ) : (
              <div key={i} className="chat-step-said">{step.target}</div>
            ),
          )}
        </div>
      )}
      {/* What a successful edit answers is a note to the agent; the changes above say it already. */}
      {detail.output && (detail.failed || !detail.files.length) && <pre className={detail.failed ? "is-failed" : ""}>{detail.output}</pre>}
    </div>
  );
}

/** The lines of a unified diff without file headers, with their numbers. */
export function patchLines(patch: string) {
  let old = 0;
  let now = 0;
  return patch.replace(/\n$/, "").split("\n").map((line) => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line);
    if (hunk) {
      old = Number(hunk[1]);
      now = Number(hunk[2]);
      return { kind: "hunk" as const, text: line };
    }
    const text = line.slice(1);
    if (line[0] === "+") return { kind: "added" as const, text, new: now++ };
    if (line[0] === "-") return { kind: "deleted" as const, text, old: old++ };
    if (line[0] === "\\") return { kind: "hunk" as const, text: line };
    return { kind: "context" as const, text, old: old++, new: now++ };
  });
}

function Patch({ path, patch }: { path: string; patch: string }) {
  const lines = useMemo(() => patchLines(patch), [patch]);
  return (
    <div className="chat-patch">
      {path && <div className="chat-patch-path">{path}</div>}
      <table className="diff-table">
        <tbody>
          {lines.map((line, i) =>
            line.kind === "hunk" ? (
              <tr key={i} className="diff-hunk">
                <td className="diff-hunk-num" colSpan={2} />
                <td className="diff-hunk-text">{line.text}</td>
              </tr>
            ) : (
              <tr key={i} className={`diff-line is-${line.kind}`}>
                <td className="diff-num">{line.old ?? ""}</td>
                <td className="diff-num">{line.new ?? ""}</td>
                <td className="diff-text">
                  <span className="diff-sign">{line.kind === "added" ? "+" : line.kind === "deleted" ? "-" : " "}</span>
                  {line.text}
                </td>
              </tr>
            ),
          )}
        </tbody>
      </table>
    </div>
  );
}

/** The calls that changed files, by file. */
export function changedFiles(items: Tool[]) {
  const files = new Map<string, { path: string; insertions: number; deletions: number; calls: Tool[] }>();
  for (const item of items) {
    const { call } = item;
    if (!call || call.failed) continue;
    // Several at once are named one by one; the target is only the first.
    for (const { path, insertions = 0, deletions = 0 } of call.files?.length ? call.files : [{ ...call, path: item.target }]) {
      if (!path || (!insertions && !deletions)) continue;
      const file = files.get(path) ?? { path, insertions: 0, deletions: 0, calls: [] };
      file.insertions += insertions;
      file.deletions += deletions;
      file.calls.push(item);
      files.set(path, file);
    }
  }
  return [...files.values()];
}

/** What a turn changed, under it: the files, each opening into its changes in order. */
export function TurnChanges({ items, onToggle }: { items: Tool[]; onToggle(row: HTMLElement): void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [shown, setShown] = useState<string | null>(null);
  const files = useMemo(() => changedFiles(items), [items]);
  if (files.length === 0) return null;
  const sum = (key: "insertions" | "deletions") => files.reduce((n, file) => n + file[key], 0);
  const arrow = (on: boolean) => (on ? <ChevronDown size={13} strokeWidth={1.75} /> : <ChevronRight size={13} strokeWidth={1.75} />);
  return (
    <div className="chat-group chat-changes">
      <button
        className="chat-group-head"
        aria-expanded={open}
        onClick={(e) => {
          setOpen(!open);
          onToggle(e.currentTarget.parentElement!);
        }}
      >
        <FilePen size={13} strokeWidth={1.75} className="chat-tool-icon" />
        <span className="chat-group-count">{t("chat.filesChanged", { count: files.length })}</span>
        <Lines insertions={sum("insertions")} deletions={sum("deletions")} />
        {arrow(open)}
      </button>
      {open && (
        <div className="chat-group-body">
          {files.map((file) => (
            <div key={file.path} className="chat-call">
              <button
                className="chat-tool"
                aria-expanded={shown === file.path}
                onClick={(e) => {
                  setShown(shown === file.path ? null : file.path);
                  onToggle(e.currentTarget.parentElement!);
                }}
              >
                <span className="chat-tool-target">{file.path}</span>
                <Lines {...file} />
                {arrow(shown === file.path)}
              </button>
              {shown === file.path &&
                file.calls.map((item) => <CallDetail key={item.seq} task={item.task} agent={item.agent} call={item.call!.id} path={file.path} />)}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
