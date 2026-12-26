// The text editor of the Files tab and the notes page (CodeMirror 6). Loaded when first needed.

import { useEffect, useRef } from "react";
import { autocompletion, closeBrackets, closeBracketsKeymap, completionKeymap } from "@codemirror/autocomplete";
import { defaultKeymap, history, historyField, historyKeymap, indentWithTab } from "@codemirror/commands";
import {
  bracketMatching,
  defaultHighlightStyle,
  foldGutter,
  foldKeymap,
  HighlightStyle,
  indentOnInput,
  indentUnit,
  LanguageDescription,
  syntaxHighlighting,
} from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { unifiedMergeView } from "@codemirror/merge";
import { highlightSelectionMatches, search, searchKeymap } from "@codemirror/search";
import { Annotation, Compartment, EditorState, type Extension } from "@codemirror/state";
import {
  crosshairCursor,
  drawSelection,
  dropCursor,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  highlightWhitespace,
  keymap,
  lineNumbers,
  rectangularSelection,
  scrollPastEnd,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";

import { useT, type MessageKey, type Translate } from "../i18n";

/** The classes of lib/highlight.ts, so a file looks the same shown and edited. */
const HIGHLIGHT = HighlightStyle.define([
  { tag: tags.comment, class: "tok-cmt" },
  { tag: [tags.keyword, tags.operatorKeyword, tags.modifier, tags.bool, tags.null, tags.self], class: "tok-kw" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp, tags.character], class: "tok-str" },
  { tag: [tags.number, tags.atom, tags.color, tags.unit], class: "tok-num" },
  { tag: [tags.typeName, tags.className, tags.namespace], class: "tok-type" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.macroName], class: "tok-fn" },
  { tag: [tags.tagName, tags.angleBracket], class: "tok-tag" },
  { tag: [tags.attributeName, tags.propertyName, tags.meta], class: "tok-attr" },
  { tag: tags.heading, class: "tok-heading" },
  { tag: tags.strong, class: "tok-strong" },
  { tag: tags.emphasis, class: "tok-em" },
  { tag: tags.strikethrough, class: "tok-strike" },
  { tag: [tags.link, tags.url], class: "tok-fn" },
]);

/** What CodeMirror itself says, by its own English. */
const PHRASES: Record<string, MessageKey> = {
  Find: "editor.find",
  Replace: "editor.replaceWith",
  next: "editor.next",
  previous: "editor.previous",
  all: "editor.selectAll",
  "match case": "editor.matchCase",
  regexp: "editor.regexp",
  "by word": "editor.wholeWord",
  replace: "editor.replace",
  "replace all": "editor.replaceAll",
  close: "common.collapse",
  "Go to line": "editor.goToLine",
  go: "editor.go",
  "Fold line": "editor.fold",
  "Unfold line": "editor.unfold",
  "folded code": "editor.unfold",
  unfold: "editor.unfold",
  Accept: "editor.keepMine",
  Reject: "editor.useTheirs",
};

const phrases = (t: Translate) =>
  EditorState.phrases.of(Object.fromEntries(Object.entries(PHRASES).map(([own, key]) => [own, t(key)])));

/** Text put in by the program, not typed: a file read again. */
const FromFile = Annotation.define<boolean>();

/** Where the user was in each file: its undo history, selection and scrolling, for when it is shown again. */
const left = new Map<string, { state: unknown; text: string; top: number }>();
const KEPT = 30;

export interface EditorPrefs {
  wordWrap: boolean;
  showWhitespace: boolean;
  scrollPastEnd: boolean;
}

const looks = (prefs: EditorPrefs): Extension => [
  prefs.wordWrap ? EditorView.lineWrapping : [],
  prefs.showWhitespace ? highlightWhitespace() : [],
  prefs.scrollPastEnd ? scrollPastEnd() : [],
];

/** The indentation most lines of a file start with; two spaces when it has none. */
export function indentOf(text: string): string {
  const counts = new Map<string, number>();
  let last = 0;
  for (const line of text.split("\n", 500)) {
    const [space] = /^[ \t]*/.exec(line)!;
    if (space.length === line.length) continue;
    const unit = space.startsWith("\t") ? "\t" : " ".repeat(Math.abs(space.length - last));
    if (unit === "\t" || (unit.length >= 2 && unit.length <= 8)) counts.set(unit, (counts.get(unit) ?? 0) + 1);
    last = space.startsWith("\t") ? 0 : space.length;
  }
  return [...counts].sort((a, b) => b[1] - a[1])[0]?.[0] ?? "  ";
}

/** The smallest change that makes `from` into `to`, so the cursor and the scrolling stay where they are. */
function changeBetween(from: string, to: string) {
  let start = 0;
  const shorter = Math.min(from.length, to.length);
  while (start < shorter && from[start] === to[start]) start++;
  let end = 0;
  while (end < shorter - start && from[from.length - 1 - end] === to[to.length - 1 - end]) end++;
  return { from: start, to: from.length - end, insert: to.slice(start, to.length - end) };
}

export default function CodeEditor({
  id,
  name,
  content,
  revision,
  against,
  line,
  opened,
  prefs,
  focus,
  onChange,
  onSave,
}: {
  /** Tells files apart; another one gets an editor of its own (give it as `key` too). */
  id: string;
  /** The file's name, for its language. */
  name: string;
  /** What the editor should have. A change from outside is put in; what `onChange` said doesn't have to come back. */
  content: string;
  /** Changes when `content` may not be what `onChange` said last, even if it is what it was when last given. */
  revision?: number;
  /** Another version to compare with, marked in the text. */
  against?: string;
  line?: number;
  /** Counts the times `line` was asked for. */
  opened?: number;
  prefs: EditorPrefs;
  focus?: boolean;
  onChange(content: string): void;
  onSave(): void;
}) {
  const t = useT();
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const parts = useRef({ language: new Compartment(), looks: new Compartment(), phrases: new Compartment(), merge: new Compartment() });
  const handlers = useRef({ onChange, onSave });
  handlers.current = { onChange, onSave };

  useEffect(() => {
    const { language, looks: looksPart, phrases: phrasesPart, merge } = parts.current;
    const extensions: Extension = [
      keymap.of([{ key: "Mod-s", preventDefault: true, run: () => (handlers.current.onSave(), true) }]),
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      history(),
      foldGutter(),
      drawSelection(),
      dropCursor(),
      EditorState.allowMultipleSelections.of(true),
      indentOnInput(),
      indentUnit.of(indentOf(content)),
      syntaxHighlighting(HIGHLIGHT),
      syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
      bracketMatching(),
      closeBrackets(),
      autocompletion(),
      rectangularSelection(),
      crosshairCursor(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      search({ top: true }),
      keymap.of([
        ...closeBracketsKeymap,
        ...defaultKeymap,
        ...searchKeymap,
        ...historyKeymap,
        ...foldKeymap,
        ...completionKeymap,
        indentWithTab,
      ]),
      EditorView.contentAttributes.of({ "aria-label": name, spellcheck: "false", autocorrect: "off", autocapitalize: "off" }),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && !update.transactions.some((tr) => tr.annotation(FromFile))) {
          handlers.current.onChange(update.state.doc.toString());
        }
      }),
      language.of([]),
      looksPart.of(looks(prefs)),
      phrasesPart.of(phrases(t)),
      merge.of([]),
    ];
    const before = left.get(id);
    const state =
      before?.text === content
        ? EditorState.fromJSON(before.state, { extensions }, { history: historyField })
        : EditorState.create({ doc: content, extensions });
    const editor = new EditorView({ state, parent: host.current! });
    view.current = editor;
    if (before?.text === content) {
      editor.requestMeasure({ read: () => null, write: () => (editor.scrollDOM.scrollTop = before.top) });
    }
    if (focus) editor.focus();
    let gone = false;
    void LanguageDescription.matchFilename(languages, name)?.load().then(
      (support) => !gone && editor.dispatch({ effects: language.reconfigure(support) }),
      () => {
        // Its part of the app didn't load: plain text can still be edited.
      },
    );
    return () => {
      gone = true;
      left.delete(id);
      left.set(id, { state: editor.state.toJSON({ history: historyField }), text: editor.state.doc.toString(), top: editor.scrollDOM.scrollTop });
      if (left.size > KEPT) left.delete(left.keys().next().value!);
      editor.destroy();
      view.current = null;
    };
    // The rest is kept up to date below, in the same editor.
  }, [id, name]);

  useEffect(() => {
    const editor = view.current;
    const text = editor?.state.doc.toString();
    if (!editor || text === undefined || text === content) return;
    editor.dispatch({ changes: changeBetween(text, content), annotations: FromFile.of(true) });
  }, [content, revision]);

  useEffect(() => {
    view.current?.dispatch({ effects: parts.current.looks.reconfigure(looks(prefs)) });
  }, [prefs.wordWrap, prefs.showWhitespace, prefs.scrollPastEnd]);

  useEffect(() => {
    view.current?.dispatch({ effects: parts.current.phrases.reconfigure(phrases(t)) });
  }, [t]);

  useEffect(() => {
    const merge = against === undefined ? [] : unifiedMergeView({ original: against, gutter: true });
    view.current?.dispatch({ effects: parts.current.merge.reconfigure(merge) });
  }, [against, id, name]);

  useEffect(() => {
    const editor = view.current;
    if (!editor || !line) return;
    const at = editor.state.doc.line(Math.min(line, editor.state.doc.lines)).from;
    editor.dispatch({ selection: { anchor: at }, effects: EditorView.scrollIntoView(at, { y: "center" }) });
  }, [line, opened]);

  return <div className="code-editor" ref={host} />;
}
