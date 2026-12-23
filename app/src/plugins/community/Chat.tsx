import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { Check, CornerUpLeft, RotateCw, Send, Trash2, X } from "lucide-react";
import { errorMessage, useI18n } from "../../i18n";
import { composing } from "../../lib/platform";
import { ImageViewer } from "../../ui";
import { linkify, merge, newClientId, type CommunityApi, type Message, type Room, type Status } from "./api";

/** How often new messages are looked for while the panel shows (as ReadmeX's phone apps do), after a failure, and
 *  once nothing came for [`QUIET_AFTER`] looks. Hidden, nothing is looked for. */
const POLL_MS = 3000;
const RETRY_MS = 8000;
const QUIET_MS = 10000;
const QUIET_AFTER = 20;
/** Messages closer together than this from one person go under one name. */
const GROUP_MS = 5 * 60 * 1000;
const MAX_CHARS = 4000;

/** A message being sent: shown until it comes back from ReadmeX, or marked failed with a retry. `seq`: ReadmeX has
 *  it, at that position. */
interface Pending { clientId: string; body: string; replyTo: string | null; failed: boolean; seq?: number }

/** Kept while Duolo runs, per account and community (`account:community`), so closing the panel or looking at the
 *  headlines loses nothing: what was written and not sent, and the messages sent and not yet back. */
const drafts = new Map<string, string>();
const unsent = new Map<string, Pending[]>();
const NOTHING: Pending[] = [];
const unsentListeners = new Set<() => void>();
/** Pictures of messages, downloaded once. */
const images = new Map<string, Promise<string>>();

function changeUnsent(key: string, change: (list: Pending[]) => Pending[]) {
  const next = change(unsent.get(key) ?? NOTHING);
  if (next.length) unsent.set(key, next);
  else unsent.delete(key);
  unsentListeners.forEach((notify) => notify());
}

function useUnsent(key: string): Pending[] {
  return useSyncExternalStore(
    (notify) => {
      unsentListeners.add(notify);
      return () => unsentListeners.delete(notify);
    },
    () => unsent.get(key) ?? NOTHING,
  );
}

/** Sent ones ReadmeX has, by what is `shown` (the list, or a page of new messages and deletions): back by their
 *  `clientId`, or older than its newest message, so in its history (back while the panel was closed, or before
 *  ReadmeX said where it put them). */
function settle(key: string, shown: Message[]) {
  const arrived = new Set(shown.map((m) => m.clientId).filter(Boolean));
  const newest = shown.length ? shown[shown.length - 1].seq : 0;
  const gone = (p: Pending) => arrived.has(p.clientId) || (p.seq !== undefined && p.seq <= newest);
  if ((unsent.get(key) ?? NOTHING).some(gone)) changeUnsent(key, (list) => list.filter((p) => !gone(p)));
}

/** The user `id` signed out: nothing they wrote is left to show. (A session ReadmeX ended keeps it, for when the
 *  same account signs in again; another account never sees it, as it is kept per account.) */
export function forgetAccount(id: string) {
  for (const store of [drafts, unsent]) {
    for (const key of [...store.keys()]) if (key.startsWith(`${id}:`)) store.delete(key);
  }
  forgetPictures();
  unsentListeners.forEach((notify) => notify());
}

/** Someone else signs in, or no one: the pictures downloaded were for the last account. */
export function forgetPictures() {
  images.clear();
}

export function Chat({ api, status, onTitle, onSignIn, onOutdated }: {
  api: CommunityApi;
  status: Status;
  onTitle(title: string | null): void;
  onSignIn(): void;
  /** `status` is out of date (ReadmeX no longer knows the session, or the community changed): the panel reads it
   *  again. */
  onOutdated(): void;
}) {
  const { t, locale } = useI18n();
  const [room, setRoom] = useState<Room | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [hasOlder, setHasOlder] = useState(false);
  const [canPost, setCanPost] = useState(false);
  const key = `${status.user?.id ?? ""}:${status.community}`;
  const pending = useUnsent(key);
  const setPending = (change: (list: Pending[]) => Pending[]) => changeUnsent(key, change);
  const [replyTo, setReplyTo] = useState<Message | null>(null);
  const [text, setTextState] = useState(drafts.get(key) ?? "");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const cursor = useRef<number | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  /** At the bottom: new messages keep it there. */
  const stick = useRef(true);
  /** The list's height before older messages went on top, to keep what was in view in place. */
  const anchor = useRef<number | null>(null);
  const loadingOlder = useRef(false);
  /** Looks for new messages now. */
  const wake = useRef<() => void>(() => {});
  /** Marks what is in view read ([`markRead`] as of the last render). */
  const readNow = useRef<() => void>(() => {});
  /** Read up to here on ReadmeX, or being marked so. */
  const readSeq = useRef(0);
  /** Still showing: an answer that comes after the panel closed, or after it moved to another community or
   *  account, is dropped. */
  const alive = useRef(true);
  const roomId = room?.room.id;

  const setText = (value: string) => {
    setTextState(value);
    if (value) drafts.set(key, value);
    else drafts.delete(key);
  };

  /** ReadmeX no longer knows the session: true, and the panel reads who is signed in again. */
  const sessionEnded = (e: unknown) => {
    if (errorMessage(t, e) !== t("community.error.signedOut")) return false;
    onOutdated();
    return true;
  };
  const ended = useRef(sessionEnded);
  ended.current = sessionEnded;

  const fail = (e: unknown) => {
    if (!sessionEnded(e)) setNotice(errorMessage(t, e));
  };

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      onTitle(null);
    };
  }, []);

  const open = useCallback(() => {
    setError(null);
    setRoom(null);
    api
      .room()
      .then(async (opened) => {
        if (!alive.current) return;
        // The plugin shows another community than the panel knows (its change failed after it was saved): what is
        // written here isn't for that group.
        if (opened.community.slug !== status.community) return onOutdated();
        const page = await api.latest(opened.room.id);
        if (!alive.current) return;
        cursor.current = page.cursor;
        stick.current = true;
        setMessages(merge([], page.messages));
        setHasOlder(page.hasMore);
        setCanPost(page.canPost);
        setRoom(opened);
        onTitle(opened.community.name || opened.room.title || opened.community.slug);
      })
      .catch((e) => {
        if (alive.current && !ended.current(e)) setError(errorMessage(t, e));
      });
    // `t` changes with the language, which doesn't need the room opened again.
  }, [api]);
  useEffect(open, [open]);

  // New messages: looked for while the panel shows and the window can be seen, sooner after the user wrote.
  useEffect(() => {
    if (!roomId) return;
    let timer: number | undefined;
    let stopped = false;
    let running = false;
    let failing = false;
    let quiet = 0;
    const schedule = () => {
      window.clearTimeout(timer);
      if (stopped || document.hidden) return;
      timer = window.setTimeout(() => void look(), failing ? RETRY_MS : quiet >= QUIET_AFTER ? QUIET_MS : POLL_MS);
    };
    const look = async () => {
      if (running) return;
      running = true;
      try {
        for (;;) {
          const page = await api.after(roomId, cursor.current ?? 0);
          if (stopped) return;
          if (page.cursor != null) cursor.current = page.cursor;
          // One sent and deleted before it was seen comes only as a deletion, which the list doesn't keep.
          settle(key, page.messages);
          setCanPost(page.canPost);
          if (!page.messages.length) {
            quiet++;
            break;
          }
          quiet = 0;
          setMessages((list) => merge(list, page.messages));
          if (!page.hasMore) break;
        }
        failing = false;
      } catch (e) {
        if (!stopped && ended.current(e)) stopped = true;
        failing = true;
      } finally {
        running = false;
        schedule();
      }
    };
    wake.current = () => {
      quiet = 0;
      window.clearTimeout(timer);
      void look();
    };
    const visibility = () => {
      if (document.hidden) return window.clearTimeout(timer);
      wake.current();
      // What came while the window was behind is in view now.
      readNow.current();
    };
    document.addEventListener("visibilitychange", visibility);
    schedule();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visibility);
      wake.current = () => {};
    };
  }, [api, roomId]);

  // What was sent is shown once, as ReadmeX has it, whichever came first: the message or where ReadmeX put it.
  useEffect(() => settle(key, messages), [messages, pending]);

  // A public group answers a session ReadmeX ended as a guest's, which can't write: who is signed in is read again
  // when someone who could write no longer can.
  const couldPost = useRef(false);
  useEffect(() => {
    if (couldPost.current && !canPost && status.user) onOutdated();
    couldPost.current = canPost;
  }, [canPost]);

  // Read up to the last message, for someone signed in, once it can be seen: the list is at the bottom and the
  // window in front. Scrolled up, the newer ones stay unread until the list comes back down.
  const lastSeq = messages.length ? messages[messages.length - 1].seq : 0;
  const markRead = () => {
    const seq = lastSeq;
    if (!roomId || !status.user || seq <= readSeq.current || document.hidden || !stick.current) return;
    const before = readSeq.current;
    readSeq.current = seq;
    api.read(roomId, seq).catch((e) => {
      if (readSeq.current === seq) readSeq.current = before;
      ended.current(e);
    });
  };
  readNow.current = markRead;
  useEffect(markRead, [api, roomId, lastSeq, status.user]);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (anchor.current !== null) {
      el.scrollTop += el.scrollHeight - anchor.current;
      anchor.current = null;
    } else if (stick.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [messages, pending, room]);

  const loadOlder = () => {
    const first = messages[0];
    if (!roomId || !first || !hasOlder || loadingOlder.current) return;
    loadingOlder.current = true;
    api
      .before(roomId, first.seq)
      .then((page) => {
        anchor.current = scroller.current?.scrollHeight ?? null;
        setMessages((list) => merge(list, page.messages));
        setHasOlder(page.hasMore);
      }, fail)
      .finally(() => {
        loadingOlder.current = false;
      });
  };

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    if (stick.current) markRead();
    if (el.scrollTop < 80) loadOlder();
  };

  const send = (body: string, replyId: string | null, clientId = newClientId()) => {
    if (!roomId) return;
    setNotice(null);
    stick.current = true;
    setPending((list) => [...list.filter((p) => p.clientId !== clientId), { clientId, body, replyTo: replyId, failed: false }]);
    api.send(roomId, body, clientId, replyId).then(
      // Kept until the message is in the list, also when that is after the panel opens again.
      (sent) => {
        setPending((list) => list.map((p) => (p.clientId === clientId ? { ...p, seq: sent.seq } : p)));
        wake.current();
      },
      (e) => {
        setPending((list) => list.map((p) => (p.clientId === clientId ? { ...p, failed: true } : p)));
        fail(e);
      },
    );
  };

  const submit = () => {
    const body = text.trim();
    if (!body || [...body].length > MAX_CHARS) return;
    send(body, replyTo?.id ?? null);
    setText("");
    setReplyTo(null);
    input.current?.focus();
  };

  const remove = (m: Message) => {
    if (confirming !== m.id) {
      setConfirming(m.id);
      return;
    }
    setConfirming(null);
    api.remove(m.id).then(() => {
      setMessages((list) => list.filter((x) => x.id !== m.id));
      wake.current();
    }, fail);
  };

  const join = () => {
    setBusy(true);
    setNotice(null);
    api
      .join(status.community)
      .then(() => api.room())
      .then((opened) => {
        if (!alive.current) return;
        // The community changed since (its change failed after it was saved): this isn't the group shown.
        if (opened.community.slug !== status.community) return onOutdated();
        setRoom(opened);
        wake.current();
      }, fail)
      .finally(() => setBusy(false));
  };

  // The composer grows with what is written, up to its CSS height.
  useLayoutEffect(() => {
    const el = input.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [text, canPost]);

  if (error) {
    return (
      <div className="community-empty">
        <p>{error}</p>
        <button className="btn small" onClick={open}>{t("community.retry")}</button>
      </div>
    );
  }
  if (!room) return <div className="community-empty dim">{t("common.pleaseWait")}</div>;

  const byId = new Map(messages.map((m) => [m.id, m]));
  const time = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" });
  const day = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" });
  const today = new Date().toDateString();
  const when = (iso: string) => {
    const d = new Date(iso);
    return d.toDateString() === today ? time.format(d) : `${day.format(d)} ${time.format(d)}`;
  };
  const tooLong = [...text.trim()].length > MAX_CHARS;

  return (
    <div className="community-chat">
      <div className="community-list" ref={scroller} onScroll={onScroll}>
        {!hasOlder && (
          <p className="community-start dim">
            {t("community.start", { name: room.community.name || room.community.slug })}
          </p>
        )}
        {messages.map((m, i) => {
          const prev = messages[i - 1];
          const grouped = !!prev && prev.author === m.author && prev.kind === m.kind && !m.replyTo
            && new Date(m.createdAt).getTime() - new Date(prev.createdAt).getTime() < GROUP_MS;
          return (
            <MessageRow
              key={m.id}
              m={m}
              grouped={grouped}
              when={when(m.createdAt)}
              replied={m.replyTo ? byId.get(m.replyTo) ?? null : null}
              origin={status.origin}
              api={api}
              canReply={canPost}
              confirming={confirming === m.id}
              onReply={() => {
                setReplyTo(m);
                input.current?.focus();
              }}
              onDelete={() => remove(m)}
            />
          );
        })}
        {pending.map((p) => (
          <div key={p.clientId} className={`community-msg mine is-pending ${p.failed ? "is-failed" : ""}`}>
            <div className="community-msg-body">
              <p className="community-text">{p.body}</p>
              {p.failed && (
                <div className="community-failed">
                  <span>{t("community.notSent")}</span>
                  <button className="icon-btn" title={t("community.retry")} aria-label={t("community.retry")} onClick={() => send(p.body, p.replyTo, p.clientId)}>
                    <RotateCw size={12} strokeWidth={1.75} />
                  </button>
                  <button className="icon-btn" title={t("common.cancel")} aria-label={t("common.cancel")} onClick={() => setPending((list) => list.filter((x) => x.clientId !== p.clientId))}>
                    <X size={12} strokeWidth={1.75} />
                  </button>
                </div>
              )}
            </div>
          </div>
        ))}
      </div>
      {notice && (
        <div className="community-notice">
          <span>{notice}</span>
          <button className="icon-btn" title={t("common.collapse")} aria-label={t("common.collapse")} onClick={() => setNotice(null)}>
            <X size={12} strokeWidth={1.75} />
          </button>
        </div>
      )}
      <div className="community-compose">
        {!status.user ? (
          <div className="community-gate is-guest">
            <span>{t("community.signInToChat")}</span>
            <button className="btn small primary" onClick={onSignIn}>{t("community.signIn")}</button>
          </div>
        ) : !room.community.joined ? (
          <div className="community-gate">
            <span>{t("community.joinToChat")}</span>
            <button className="btn small primary" disabled={busy} onClick={join}>{t("community.join")}</button>
          </div>
        ) : !canPost ? (
          <div className="community-gate dim">{t("community.readOnly")}</div>
        ) : (
          <div className="chat-input">
            {replyTo && (
              <div className="community-replying">
                <CornerUpLeft size={12} strokeWidth={1.75} />
                <span className="community-replying-text">
                  {t("community.replyingTo", { name: replyTo.authorName || replyTo.author || "" })}: {replyTo.body}
                </span>
                <button className="icon-btn" title={t("common.cancel")} aria-label={t("common.cancel")} onClick={() => setReplyTo(null)}>
                  <X size={12} strokeWidth={1.75} />
                </button>
              </div>
            )}
            <div className="chat-input-row">
              <textarea
                ref={input}
                rows={1}
                value={text}
                placeholder={t("community.placeholder")}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  // An input method's Enter picks its candidate; it doesn't send.
                  if (e.key === "Enter" && !e.shiftKey && !composing(e.nativeEvent)) {
                    e.preventDefault();
                    submit();
                  } else if (e.key === "Escape" && replyTo && !composing(e.nativeEvent)) {
                    setReplyTo(null);
                  }
                }}
              />
              <button
                className="icon-btn strong"
                title={tooLong ? t("community.tooLong", { max: MAX_CHARS }) : t("community.send")}
                aria-label={t("community.send")}
                disabled={!text.trim() || tooLong}
                onClick={submit}
              >
                <Send size={14} strokeWidth={1.75} />
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function MessageRow({ m, grouped, when, replied, origin, api, canReply, confirming, onReply, onDelete }: {
  m: Message;
  grouped: boolean;
  when: string;
  replied: Message | null;
  origin: string;
  api: CommunityApi;
  canReply: boolean;
  confirming: boolean;
  onReply(): void;
  onDelete(): void;
}) {
  const { t } = useI18n();
  const name = m.kind === "ai" ? "Readmex" : m.authorName || m.author || "";
  const pictures = m.attachments.filter((a) => a.kind === "image");
  const files = m.attachments.filter((a) => a.kind !== "image");
  // Stickers and cards Duolo doesn't draw yet.
  const unknown = !m.body.trim() && !m.attachments.length;
  return (
    <div className={`community-msg ${m.mine ? "mine" : ""} ${m.kind === "ai" ? "is-ai" : ""} ${m.kind === "system" ? "is-system" : ""} ${grouped ? "is-grouped" : ""}`}>
      {!grouped && (
        <div className="community-msg-head">
          <Avatar name={name} url={m.authorAvatar} origin={origin} ai={m.kind === "ai"} />
          <span className="community-author">{name}</span>
          <span className="community-time dim">{when}</span>
        </div>
      )}
      <div className="community-msg-body" title={grouped ? when : undefined}>
        {m.replyTo && (
          <div className="community-quote">
            {replied ? `${replied.authorName || replied.author || ""}: ${replied.body}` : t("community.repliedTo")}
          </div>
        )}
        {m.body.trim() && (
          <p className="community-text">
            {linkify(m.body).map(([piece, url], i) =>
              url ? (
                <button key={i} type="button" className="community-link" title={url} onClick={() => void api.open(url).catch(() => {})}>
                  {piece}
                </button>
              ) : (
                <span key={i}>{piece}</span>
              ),
            )}
          </p>
        )}
        {pictures.map((a) => <Picture key={a.id} id={a.id} name={a.name} api={api} />)}
        {(files.length > 0 || unknown) && (
          <button type="button" className="community-link community-elsewhere" onClick={() => void api.open(`${origin}/messages`).catch(() => {})}>
            {t("community.viewOnSite")}
          </button>
        )}
        <div className="community-msg-actions">
          {canReply && m.kind !== "system" && (
            <button className="icon-btn" title={t("community.reply")} aria-label={t("community.reply")} onClick={onReply}>
              <CornerUpLeft size={12} strokeWidth={1.75} />
            </button>
          )}
          {m.mine && (
            <button
              className={`icon-btn ${confirming ? "is-danger" : ""}`}
              title={confirming ? t("community.confirmDelete") : t("community.delete")}
              aria-label={confirming ? t("community.confirmDelete") : t("community.delete")}
              onClick={onDelete}
            >
              {confirming ? <Check size={12} strokeWidth={1.75} /> : <Trash2 size={12} strokeWidth={1.75} />}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** An avatar: ReadmeX's own (a path on its site), or one it links (its image host, GitHub's or Google's), over
 *  `https:` only; anything else, or one that doesn't load, shows the initial. */
function Avatar({ name, url, origin, ai }: { name: string; url: string | null; origin: string; ai: boolean }) {
  const [broken, setBroken] = useState(false);
  const src = url?.startsWith("/") && !url.startsWith("//") ? `${origin}${url}` : url;
  if (src && !broken && src.startsWith("https://")) {
    return <img className="community-avatar" src={src} alt="" onError={() => setBroken(true)} />;
  }
  return <span className={`community-avatar ${ai ? "is-ai" : ""}`}>{[...name.trim()][0]?.toUpperCase() ?? "?"}</span>;
}

/** A picture of a message: downloaded by the plugin, with the session it needs. */
function Picture({ id, name, api }: { id: string; name: string; api: CommunityApi }) {
  const { t } = useI18n();
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    let live = true;
    let loading = images.get(id);
    // Started here: stopped if the picture goes before it is in (the panel closed, another account).
    let started: AbortController | null = null;
    let done = false;
    if (!loading) {
      started = new AbortController();
      const mine = api.image(id, started.signal);
      images.set(id, mine);
      mine.catch(() => images.get(id) === mine && images.delete(id));
      loading = mine;
    }
    loading.then((url) => live && setSrc(url), () => live && setFailed(true)).finally(() => (done = true));
    return () => {
      live = false;
      if (started && !done) {
        started.abort();
        if (images.get(id) === loading) images.delete(id);
      }
    };
  }, [api, id]);
  if (failed) return <span className="community-picture is-missing dim">{name}</span>;
  if (!src) return <span className="community-picture is-loading" />;
  return (
    <>
      <img
        className="community-picture"
        src={src}
        alt={name}
        role="button"
        tabIndex={0}
        title={t("chat.openImage")}
        onClick={() => setOpen(true)}
        onKeyDown={(e) => {
          if (e.key !== "Enter" && e.key !== " ") return;
          e.preventDefault();
          setOpen(true);
        }}
      />
      {open && <ImageViewer src={src} alt={name} onClose={() => setOpen(false)} />}
    </>
  );
}
