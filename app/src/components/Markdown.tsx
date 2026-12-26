import { createContext, memo, useContext, type MouseEvent, type ReactNode } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components, type Options } from "react-markdown";
import remarkGfm from "remark-gfm";

import { api } from "../lib/api";
import { openTaskUrl } from "../lib/remoteLinks";
import { TaskNumber } from "../lib/taskNumber";
import { documentLine, documentPath, requestDocument, type DocumentAction } from "../lib/documentLinks";
import { isMac, modKey } from "../lib/platform";

/** Set for a Markdown file (DocumentMarkdown); in a message, images on disk are links and paths start at the task. */
export const DocumentSource = createContext<{ folder: string; imageUrl(src: string): string | null } | null>(null);

// Local targets only reach our custom components, never a WebView href or image request.
function transform(url: string, key: string) {
  if (key === "href" || key === "src") return documentPath(url) ? url : defaultUrlTransform(url);
  return defaultUrlTransform(url);
}

/** Memoized: parsing is slow, and a chat renders again on every key typed in its input. */
export const Markdown = memo(function Markdown({ text, rehypePlugins }: { text: string; rehypePlugins?: Options["rehypePlugins"] }) {
  return (
    <div className="md">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={rehypePlugins} components={COMPONENTS} urlTransform={transform}>
        {text}
      </ReactMarkdown>
    </div>
  );
});

const InsideLink = createContext(false);

function Image({ src, alt, title, width, height }: {
  src?: string; alt?: string; title?: string; width?: number | string; height?: number | string;
}) {
  const linked = useContext(InsideLink);
  const local = useContext(DocumentSource)?.imageUrl;
  const url = src && (/^https?:\/\//i.test(src) ? src : local?.(src));
  if (url) return <img src={url} alt={alt} title={title} width={width} height={height} />;
  if (linked) return <span>{alt || src}</span>;
  return <Link href={src ?? ""}>{alt || src}</Link>;
}

const COMPONENTS: Components = {
  a: ({ href, id, name, children }: { href?: string; id?: string; name?: string; children?: ReactNode }) => (
    <InsideLink.Provider value={true}><Link href={href ?? ""} id={id ?? name}>{children}</Link></InsideLink.Provider>
  ),
  img: Image,
  // Its `srcset` would be asked of Duolo's own page; the <img> next to it is shown instead.
  source: () => null,
  // 表格放进能横向滚动的框里，太宽时不撑开整个对话。
  table: ({ children }) => (
    <div className="md-table">
      <table>{children}</table>
    </div>
  ),
};

/** 网址后面紧跟的中文、全角标点（"https://a.com/x，看到"）不算网址：自动识别的链接在这里截断。 */
const NOT_URL = /[\u0080-\uffff]/;

/** A heading's anchor, as GitHub makes it. */
const anchor = (heading: string) => heading.trim().toLowerCase().replace(/[^\p{L}\p{N}\p{M}_ -]/gu, "").replace(/ /g, "-");

function goToHeading(link: HTMLElement, href: string) {
  let wanted = href.slice(1);
  try {
    wanted = decodeURIComponent(wanted);
  } catch {
    // Taken as written.
  }
  const page = link.closest(".md");
  if (!page) return;
  // Sanitizing prefixes every id, footnotes' (which have the prefix already) once more.
  const named = [...page.querySelectorAll("[id], [name]")].find((el) =>
    [el.id, el.getAttribute("name")].some((id) => id === wanted || id === `user-content-${wanted}`));
  // A heading repeated gets `-1`, `-2`, …
  const seen = new Map<string, number>();
  const heading = () => [...page.querySelectorAll("h1, h2, h3, h4, h5, h6")].find((h) => {
    const id = anchor(h.textContent ?? "");
    const count = seen.get(id) ?? 0;
    seen.set(id, count + 1);
    return (count ? `${id}-${count}` : id) === wanted.toLowerCase();
  });
  (named ?? heading())?.scrollIntoView({ block: "start" });
}

function Link({ href, id, children }: { href: string; id?: string; children: ReactNode }) {
  const source = useContext(DocumentSource);
  const task = useContext(TaskNumber);
  if (!/^https?:\/\//i.test(href)) {
    if (source && /^#./.test(href)) {
      return (
        <button type="button" id={id} className="md-document" onClick={(event) => goToHeading(event.currentTarget, href)}>
          {children}
        </button>
      );
    }
    const target = documentPath(href);
    if (!target) return <span id={id} className="md-link-text">{children}</span>;
    const path = source?.folder && !/^(?:[a-z]:[\\/]|\/|~\/)/i.test(target) ? `${source.folder}/${target}` : target;
    const request = (event: MouseEvent<HTMLElement>, action: DocumentAction) => {
      event.preventDefault();
      event.stopPropagation();
      requestDocument(event.currentTarget, {
        paths: [path], lines: new Map([[path, documentLine(href)]]), at: { x: event.clientX, y: event.clientY }, action,
        rooted: !!source && !/^(?:[a-z]:[\\/]|\/)/i.test(source.folder),
      });
    };
    return (
      <button
        type="button"
        className="md-document"
        title={path}
        onClick={(event) => !(isMac && event.ctrlKey) && request(event, modKey(event.nativeEvent) ? "other" : "click")}
        onContextMenu={(event) => request(event, "menu")}
      >
        {children}
      </button>
    );
  }
  let url = href;
  let rest = "";
  // 只截断自动识别的（显示的文字就是网址本身）；[文字](网址) 写法的照原样。
  if (typeof children === "string" && /^https?:\/\//i.test(children)) {
    const cut = children.search(NOT_URL);
    if (cut > 0) {
      url = children.slice(0, cut);
      rest = children.slice(cut);
    }
  }
  const open = (e: MouseEvent) => {
    e.preventDefault();
    void (task === null ? api.openUrl(url) : openTaskUrl(task, url)).catch(() => {});
  };
  return (
    <>
      <a href={url} title={url} onClick={open}>
        {rest ? url : children}
      </a>
      {rest}
    </>
  );
}
