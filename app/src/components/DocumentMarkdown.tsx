// A Markdown file as a page: like the chat's Markdown, plus the HTML many READMEs use. Loaded when first needed.

import { useMemo } from "react";
import rehypeRaw from "rehype-raw";
import rehypeSanitize from "rehype-sanitize";

import { DocumentSource, Markdown } from "./Markdown";

// Sanitized with GitHub's rules, after the HTML is parsed: no scripts, styles or event handlers.
const REHYPE = [rehypeRaw, rehypeSanitize];

/** Front matter would read as a rule and a heading; it is shown as the data it is. */
export function withFrontMatter(text: string): string {
  const found = /^---[ \t]*\n([\s\S]*?)\n---[ \t]*(?:\n|$)/.exec(text);
  return found ? `~~~yaml\n${found[1]}\n~~~\n\n${text.slice(found[0].length)}` : text;
}

/** `folder`: the file's own, which its links are relative to. `imageUrl`: where an image it names is served. */
export default function DocumentMarkdown({
  text,
  folder,
  imageUrl,
}: {
  text: string;
  folder: string;
  imageUrl(src: string): string | null;
}) {
  const source = useMemo(() => ({ folder, imageUrl }), [folder, imageUrl]);
  const shown = useMemo(() => withFrontMatter(text), [text]);
  return (
    <DocumentSource.Provider value={source}>
      <Markdown text={shown} rehypePlugins={REHYPE} />
    </DocumentSource.Provider>
  );
}
