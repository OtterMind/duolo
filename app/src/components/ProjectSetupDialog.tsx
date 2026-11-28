import { useEffect, useRef, useState } from "react";

import { useT } from "../i18n";
import { api, type SetupPreview } from "../lib/api";
import { useModalFocus } from "../lib/modal";

/** 最多列出几个会复制的文件，多的只说还有几个。 */
const SHOW_FILES = 8;

/**
 * 新任务的准备：建好 worktree 后从项目里复制被 git 忽略的文件（`.env` 这些，或者按 `.worktreeinclude`），
 * 再在任务里另开一个终端运行初始化命令（例如 `pnpm install`），Agent 照常启动、不等它。
 */
export function ProjectSetupDialog({
  project,
  onDone,
  onError,
}: {
  project: { id: string; name: string; setup: string | null };
  onDone(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [command, setCommand] = useState(project.setup ?? "");
  const [preview, setPreview] = useState<SetupPreview | null>(null);
  const [saving, setSaving] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  useModalFocus(input);
  useEffect(() => {
    api.setupPreview(project.id).then(setPreview, () => setPreview({ includeFile: false, files: [] }));
  }, [project.id]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onDone();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onDone]);

  const save = async () => {
    setSaving(true);
    try {
      await api.setProjectSetup(project.id, command.trim() || null);
      onDone();
    } catch (err) {
      onError(err);
      setSaving(false);
    }
  };

  const files = preview?.files ?? [];
  return (
    <div className="scrim" onMouseDown={onDone}>
      <div
        className="dialog handoff"
        role="dialog"
        aria-labelledby="project-setup-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="project-setup-title">{t("projectSetup.title", { project: project.name })}</h2>

        <label className="handoff-field">
          <span className="handoff-label">{t("projectSetup.command")}</span>
          <input
            ref={input}
            className="text-input"
            value={command}
            spellCheck={false}
            placeholder={t("projectSetup.placeholder")}
            onChange={(e) => setCommand(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) void save();
            }}
          />
        </label>
        <p className="handoff-carries">{t("projectSetup.commandNote")}</p>

        <div className="handoff-field">
          <span className="handoff-label">{t("projectSetup.files")}</span>
          <p className="handoff-foot">
            {t(preview?.includeFile ? "projectSetup.filesInclude" : "projectSetup.filesDefault")}
          </p>
          {preview && (
            <p className="handoff-foot selectable">
              {files.length === 0
                ? t("projectSetup.noFiles")
                : files.slice(0, SHOW_FILES).join("\n") +
                  (files.length > SHOW_FILES ? `\n${t("projectSetup.moreFiles", { count: files.length - SHOW_FILES })}` : "")}
            </p>
          )}
        </div>

        <div className="dialog-actions">
          <button className="btn" onClick={onDone}>
            {t("common.cancel")}
          </button>
          <button className="btn primary" disabled={saving} onClick={() => void save()}>
            {saving ? t("common.pleaseWait") : t("projectSetup.save")}
          </button>
        </div>
      </div>
    </div>
  );
}
