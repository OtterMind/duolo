import { createContext, useContext, type MouseEvent, type ReactNode } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

import { api } from "../lib/api";
import { documentPath, requestDocument } from "../lib/documentLinks";

// Local targets only reach our custom components, never a WebView href or image request.
function transform(url: string, key: string) {
  if (key === "href" || key === "src") return documentPath(url) ? url : defaultUrlTransform(url);
  return defaultUrlTransform(url);
}

export function Markdown({ text }: { text: string }) {
  return (
    <div className="md">
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={COMPONENTS} urlTransform={transform}>
        {text}
      </ReactMarkdown>
    </div>
  );
}

/** Whether non-HTTP file paths in rendered Markdown can be opened on this computer (`false` for remote `server:*` tasks). */
export const LocalLinks = createContext(true);

const InsideLink = createContext(false);

function Image({ src, alt, title }: { src?: string; alt?: string; title?: string }) {
  const linked = useContext(InsideLink);
  if (src && /^https?:\/\//i.test(src)) return <img src={src} alt={alt} title={title} />;
  if (linked) return <span>{alt || src}</span>;
  return <Link href={src ?? ""}>{alt || src}</Link>;
}

const COMPONENTS: Components = {
  a: ({ href, children }) => (
    <InsideLink.Provider value={true}><Link href={href ?? ""}>{children}</Link></InsideLink.Provider>
  ),
  img: Image,
  // 表格放进能横向滚动的框里，太宽时不撑开整个对话。
  table: ({ children }) => (
    <div className="md-table">
      <table>{children}</table>
    </div>
  ),
};

/** 网址后面紧跟的中文、全角标点（"https://a.com/x，看到"）不算网址：自动识别的链接在这里截断。 */
const NOT_URL = /[\u0080-\uffff]/;

function Link({ href, children }: { href: string; children: ReactNode }) {
  const localLinks = useContext(LocalLinks);
  if (!/^https?:\/\//i.test(href)) {
    const path = localLinks ? documentPath(href) : null;
    if (!path) return <span className="md-link-text">{children}</span>;
    return (
      <button type="button" className="md-document" title={path} onClick={(event) => {
        event.stopPropagation();
        requestDocument(event.currentTarget, path);
      }}>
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
    void api.openUrl(url).catch(() => {});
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
