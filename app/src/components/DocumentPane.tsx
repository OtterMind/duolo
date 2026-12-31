// Shows a file and lets the user edit it: the text in the editor, Markdown, pages and images as a preview, or both.

import { lazy, Suspense, useEffect, useMemo, useRef, type ReactNode } from "react";
import { Code2, Columns2, Eye, Save } from "lucide-react";

import { useT } from "../i18n";
import { parentOf } from "../lib/filePaths";
import { highlightLines } from "../lib/highlight";
import { kbd } from "../lib/platform";
import { isSsh } from "../lib/remoteLinks";
import type { Mode, OpenDocument } from "../lib/useDocument";
import type { ViewerPrefs } from "../lib/viewerPrefs";
import { loadsFromElsewhere, PageFrame } from "./PageFrame";

const DocumentMarkdown = lazy(() => import("./DocumentMarkdown"));
const CodeEditor = lazy(() => import("./CodeEditor"));

function renderWithWhitespace(text: string): ReactNode {
  const parts: ReactNode[] = [];
  let plain = "";
  let key = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === " " || ch === "\t") {
      if (plain) {
        parts.push(plain);
        plain = "";
      }
      parts.push(
        <span key={key++} className="tok-ws">
          {ch === "\t" ? "→\t" : "·"}
        </span>,
      );
    } else {
      plain += ch;
    }
  }
  if (plain) parts.push(plain);
  return parts;
}

/** The buttons for a file: saving it, and showing its preview, its source or both. */
export function DocumentTools({ doc }: { doc: OpenDocument }) {
  const t = useT();
  const modes = [
    { mode: "preview", label: t("files.preview"), Icon: Eye },
    ...(doc.canShowBoth ? [{ mode: "both", label: t("editor.sideBySide"), Icon: Columns2 }] : []),
    { mode: "source", label: t("files.source"), Icon: Code2 },
  ] as { mode: Mode; label: string; Icon: typeof Eye }[];
  return (
    <>
      {doc.unsaved && !doc.conflict && (
        <button
          type="button"
          className="icon-btn"
          title={`${t("editor.save")} (${kbd("⌘S")})`}
          aria-label={t("editor.save")}
          onClick={() => void doc.save()}
        >
          <Save size={13} strokeWidth={1.75} />
        </button>
      )}
      {doc.canPreview && (
        <span className="segmented" role="group">
          {modes.map(({ mode, label, Icon }) => (
            <button
              key={mode}
              type="button"
              className={`icon-btn ${doc.mode === mode ? "is-on" : ""}`}
              title={label}
              aria-label={label}
              aria-pressed={doc.mode === mode}
              onClick={() => doc.setMode(mode)}
            >
              <Icon size={13} strokeWidth={1.75} />
            </button>
          ))}
        </span>
      )}
    </>
  );
}

const CONFLICT = {
  changed: "editor.changedOnDisk",
  gone: "editor.removedOnDisk",
  uneditable: "editor.notEditable",
} as const;

/** `focus`: the editor takes the keyboard when it opens. */
export function DocumentPane({
  doc,
  prefs,
  focus,
  onOpenOutside,
}: {
  doc: OpenDocument;
  prefs: ViewerPrefs;
  focus?: boolean;
  onOpenOutside(path: string): void;
}) {
  const t = useT();
  const { file, mode, text } = doc;
  const name = doc.path?.split(/[\\/]/).pop() ?? "";
  const editing = text !== null && mode !== "preview";

  // The read-only view, for text that can't be edited here.
  const shown = !editing && mode === "source" ? (file?.text ?? null) : null;
  const lines = useMemo(() => (shown && file ? highlightLines(shown.content, file.path) : []), [shown, file?.path]);
  const firstLine = shown?.firstLine ?? 1;
  const codeRef = useRef<HTMLDivElement>(null);
  const scrolledTo = useRef("");
  const { line, opened, readLine, path } = doc;
  useEffect(() => {
    if (!line || !shown || readLine !== line) return;
    const place = `${opened}:${path}:${line}`;
    const row = codeRef.current?.children[Math.min(line, shown.totalLines) - firstLine];
    // Once per link: the file being read again leaves the user where they are.
    if (scrolledTo.current === place || !row) return;
    scrolledTo.current = place;
    row.scrollIntoView({ block: "center" });
  }, [shown, readLine, line, path, opened, firstLine]);

  const rangeNote = file?.text?.truncated && (
    <p className="review-note changes-empty">
      {t("files.linesShown", { from: file.text.firstLine, to: file.text.firstLine + file.text.shownLines - 1, total: file.text.totalLines })}
    </p>
  );

  if (doc.missing) return <p className="review-note changes-empty">{t("error.cannotOpenFile", { path: name })}</p>;
  if (!file) return doc.reading ? <p className="review-note changes-empty">{t("changes.loading")}</p> : null;

  const preview =
    mode === "source" ? null : file.preview === "image" && doc.freshUrl ? (
      <div className="files-image">
        <img src={doc.freshUrl} alt={name} />
      </div>
    ) : file.preview === "html" && doc.freshUrl ? (
      <div className="files-page-col">
        {!doc.pageUrl && /<script\b/i.test(doc.previewText) && <p className="files-note">{t("files.scriptsOff")}</p>}
        {doc.pageUrl && loadsFromElsewhere(doc.previewText) && <p className="files-note">{t("files.pageOffline")}</p>}
        {doc.unsaved && <p className="files-note">{t("editor.pageAsSaved")}</p>}
        {doc.pageUrl ? (
          <PageFrame src={doc.pageUrl} title={name} />
        ) : (
          // Never let this one run scripts: its address is the app's own (see documents.rs).
          <iframe className="files-page" sandbox="" referrerPolicy="no-referrer" src={doc.freshUrl} title={name} />
        )}
      </div>
    ) : file.preview === "markdown" ? (
      <div className="files-doc selectable">
        <Suspense fallback={null}>
          <DocumentMarkdown text={doc.previewText} folder={parentOf(file.path)} imageUrl={doc.imageUrl} />
        </Suspense>
        {text === null ? (
          rangeNote
        ) : doc.previewLines ? (
          <p className="review-note changes-empty">{t("files.linesShown", { from: 1, ...doc.previewLines })}</p>
        ) : null}
      </div>
    ) : null;

  return (
    <>
      {doc.notKept && <p className="files-note">{t("editor.notKept")}</p>}
      {doc.conflict && (
        <div className="files-conflict" role="alert">
          <span className="grow">{t(CONFLICT[doc.conflict])}</span>
          {doc.conflict === "changed" && (
            <button type="button" className="btn" aria-pressed={doc.comparing} onClick={() => doc.setComparing(!doc.comparing)}>
              {t("editor.compare")}
            </button>
          )}
          <button type="button" className="btn" onClick={doc.discard}>
            {t(doc.conflict === "gone" ? "editor.discard" : "editor.reload")}
          </button>
          <button type="button" className="btn" onClick={() => void doc.save(doc.conflict === "gone" ? "gone" : "any")}>
            {t(doc.conflict === "gone" ? "editor.saveAgain" : "editor.overwrite")}
          </button>
        </div>
      )}
      {editing ? (
        <div className="files-both">
          <Suspense fallback={null}>
            <CodeEditor
              key={`${doc.place.host ?? ""}\n${doc.place.worktree}\n${doc.path}`}
              id={`${doc.place.host ?? ""}\n${doc.place.worktree}\n${doc.path}`}
              name={name}
              content={text}
              revision={doc.outside}
              against={doc.conflict && doc.comparing ? doc.disk?.content : undefined}
              line={doc.line}
              opened={doc.opened}
              prefs={prefs}
              focus={focus}
              onChange={doc.change}
              onSave={() => void doc.save()}
            />
          </Suspense>
          {preview}
        </div>
      ) : preview ? (
        preview
      ) : !file.text ? (
        <div className="files-empty">
          <div className="files-empty-hint">{t("files.noViewer")}</div>
          {!__WEB__ && (
            <button type="button" className="btn" onClick={() => onOpenOutside(file.path)}>
              {t("files.openDefault")}
            </button>
          )}
        </div>
      ) : (
        <>
          <p className="files-note">{t(__WEB__ ? "web.readOnly" : isSsh(doc.place.host) ? "files.serverReadOnly" : "editor.readOnly")}</p>
          <div
            className={["files-code", "selectable", !prefs.wordWrap && "is-nowrap", prefs.scrollPastEnd && "is-scroll-past-end"]
              .filter(Boolean)
              .join(" ")}
            ref={codeRef}
          >
            {lines.map((tokens, i) => (
              <div key={i} className={`files-code-line ${firstLine + i === line ? "is-target" : ""}`}>
                <span className="files-code-ln">{firstLine + i}</span>
                <span className="files-code-text">
                  {tokens.length === 0
                    ? " "
                    : tokens.map((tok, j) => {
                        const content = prefs.showWhitespace ? renderWithWhitespace(tok.text) : tok.text;
                        return (
                          <span key={j} className={tok.kind ? `tok-${tok.kind}` : undefined}>
                            {content}
                          </span>
                        );
                      })}
                </span>
              </div>
            ))}
            {rangeNote}
          </div>
        </>
      )}
    </>
  );
}
