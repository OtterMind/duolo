import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { Check as CheckIcon, Eye, Folder, QrCode, Smartphone, Upload } from "lucide-react";

import { useT } from "../i18n";
import { api, AUTONOMY, type Autonomy, type BotHome, type Check, type LinkStatus, type Pairing, type Snapshot } from "../lib/api";
import { agentOptions, canSetUp, defaultChoice, rememberChoice, type AgentOption } from "../lib/agents";
import { userProjects } from "../lib/format";
import { type ProjectAdder, tildify } from "../lib/projects";
import { requestSetup } from "../lib/setup";
import { AddProject } from "./AddProject";
import { AgentIcon } from "./AgentIcon";
import { DuoloMark } from "./DuoloMark";

type Step = "agent" | "project" | "bot" | "phone";
const STEPS: Step[] = ["agent", "project", "bot", "phone"];

const STEP_NAME = {
  agent: "onboard.stepAgent",
  project: "onboard.stepProject",
  bot: "onboard.stepBot",
  phone: "onboard.stepPhone",
} as const satisfies Record<Step, string>;

/** Each autonomy level's name and what it means (the same text as in Settings). */
const AUTONOMY_TEXT = {
  ask: { name: "settings.autonomy.ask", hint: "settings.autonomy.askHint" },
  auto: { name: "settings.autonomy.auto", hint: "settings.autonomy.autoHint" },
  open: { name: "settings.autonomy.open", hint: "settings.autonomy.openHint" },
} as const;

/** How often the phone step looks for a newly paired phone. */
const PHONE_POLL_MS = 2000;

/**
 * The first run, in four steps that can each be skipped (docs/design/bot-roles/Onboard*.html): who writes and who reviews,
 * which repositories, how much the bot may do on its own, and pairing a phone. Everything chosen here is in Settings later.
 * Adding a project here doesn't open it; `onDone` gets the first one added so the app opens it at the end.
 */
export function Onboarding({
  snap,
  env,
  dragging,
  adder,
  onDone,
  onError,
}: {
  snap: Snapshot;
  env: Check[] | null;
  dragging: boolean;
  adder: ProjectAdder;
  onDone(project: string | null): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [step, setStep] = useState<Step>("agent");
  const [visited, setVisited] = useState<Set<Step>>(new Set(["agent"]));
  const [writer, setWriter] = useState("");
  const [reviewer, setReviewer] = useState("");
  const [autonomy, setAutonomy] = useState<Autonomy | null>(null);
  const [patrols, setPatrols] = useState<BotHome["patrols"]>([]);
  const [paired, setPaired] = useState<string | null>(null);

  useEffect(() => {
    api.agentDefaults().then((d) => {
      setWriter((w) => w || defaultChoice(env, d).writer);
      setReviewer((r) => r || d.reviewer);
    }, onError);
    api.botAutonomy().then(setAutonomy, onError);
    api.botHome().then((home) => setPatrols(home.patrols), onError);
    // Only once: later environment checks shouldn't undo what was picked.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onError]);
  useEffect(() => {
    if (!writer && env) setWriter(defaultChoice(env, null).writer);
  }, [env, writer]);

  const projects = userProjects(snap);
  const index = STEPS.indexOf(step);
  const go = (next: Step) => {
    setVisited((v) => new Set(v).add(next));
    setStep(next);
  };
  const finish = () => {
    // Patrols were chosen on the bot step: the bot's home doesn't ask again. Answering turns them all on, so the ones
    // switched off are switched off again after it.
    if (visited.has("bot") && patrols.length > 0) {
      const off = patrols.filter((p) => !p.enabled);
      void api
        .answerPatrols(off.length < patrols.length)
        .then(() => Promise.all(off.length < patrols.length ? off.map((p) => api.setPatrolEnabled(p.id, false)) : []))
        .catch(onError);
    }
    onDone(projects[0]?.id ?? null);
  };
  const forward = () => (index + 1 < STEPS.length ? go(STEPS[index + 1]) : finish());

  const agents = agentOptions(env);
  const agentName = (id: string) => agents.find((a) => a.id === id)?.name ?? id;
  const summary: Record<Step, string | null> = {
    agent: writer ? t("onboard.agentSummary", { writer: agentName(writer), reviewer: agentName(reviewer || writer) }) : null,
    project: projects.length > 0 ? t("onboard.projectSummary", { count: projects.length }) : null,
    bot: autonomy ? t(AUTONOMY_TEXT[autonomy].name) : null,
    phone: paired,
  };

  return (
    <div className="onboard">
      <div className="topbar" data-tauri-drag-region />
      <div className="onboard-body">
        <nav className="onboard-rail" aria-label={t("onboard.title")}>
          <div className="onboard-brand">
            <DuoloMark size={28} />
            <span>{t("onboard.title")}</span>
          </div>
          <ol className="onboard-steps">
            {STEPS.map((s, i) => {
              const done = visited.has(s) && s !== step && STEPS.indexOf(s) < index;
              return (
                <li key={s}>
                  <button className={`onboard-step ${s === step ? "is-on" : ""} ${done ? "is-done" : ""}`} onClick={() => go(s)}>
                    <span className="onboard-step-num">{done ? <CheckIcon size={12} strokeWidth={2.6} /> : i + 1}</span>
                    <span className="grow">
                      <span className="onboard-step-name">{t(STEP_NAME[s])}</span>
                      {done && summary[s] && <span className="onboard-step-sum ellipsis">{summary[s]}</span>}
                    </span>
                  </button>
                </li>
              );
            })}
          </ol>
          <p className="onboard-rail-note">{t("onboard.skipNote")}</p>
        </nav>

        <section className="onboard-main">
          <div className="onboard-scroll">
            <div className="onboard-count">{t("onboard.count", { n: index + 1, total: STEPS.length })}</div>
            {step === "agent" && (
              <AgentStep agents={agents} env={env} writer={writer} reviewer={reviewer} setWriter={setWriter} setReviewer={setReviewer} onError={onError} />
            )}
            {step === "project" && <ProjectStep snap={snap} dragging={dragging} adder={adder} />}
            {step === "bot" && <BotStep autonomy={autonomy} setAutonomy={setAutonomy} patrols={patrols} setPatrols={setPatrols} onError={onError} />}
            {step === "phone" && <PhoneStep onPaired={setPaired} onError={onError} />}
          </div>

          <div className="onboard-foot">
            {index > 0 && (
              <button className="btn" onClick={() => go(STEPS[index - 1])}>
                {t("onboard.back")}
              </button>
            )}
            <span className="grow" />
            <button className="btn onboard-skip" onClick={index + 1 < STEPS.length ? forward : finish}>
              {t("onboard.skip")}
            </button>
            <button className="btn primary" onClick={forward}>
              {index + 1 < STEPS.length ? t("onboard.next") : t("onboard.finish")}
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}

/** Step 1: the agents on this computer, installing or signing in where needed, and who writes and who reviews. */
function AgentStep({
  agents,
  env,
  writer,
  reviewer,
  setWriter,
  setReviewer,
  onError,
}: {
  agents: AgentOption[];
  env: Check[] | null;
  writer: string;
  reviewer: string;
  setWriter(id: string): void;
  setReviewer(id: string): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  // Installed ones first; the rest keep the plugins' order.
  const shown = [...agents].sort((a, b) => Number(b.installed) - Number(a.installed));
  const pickWriter = (id: string) => {
    setWriter(id);
    rememberChoice({ writer: id });
  };
  const pickReviewer = (id: string) => {
    setReviewer(id);
    api.setDefaultReviewer(id).catch(onError);
  };
  const status = (a: AgentOption) =>
    a.tooOld
      ? t("onboard.agentTooOld", { version: a.tooOld.version, minimum: a.tooOld.minimum })
      : !a.installed
        ? t("onboard.agentMissing")
        : a.signedIn === false
          ? t("onboard.agentNotSignedIn")
          : t("onboard.agentReady");
  return (
    <>
      <h1>{t("onboard.agentTitle")}</h1>
      <p className="onboard-lead">{t("onboard.agentBody")}</p>
      {env === null ? (
        <p className="onboard-lead">{t("common.pleaseWait")}</p>
      ) : (
        <div className="onboard-list">
          {shown.map((a) => {
            const ready = a.installed && !a.tooOld;
            return (
              <div key={a.id} className={`onboard-agent ${ready ? "" : "is-missing"}`}>
                <span className="onboard-agent-icon">
                  <AgentIcon kind={a.id} size={20} />
                </span>
                <span className="grow">
                  <span className="onboard-agent-name">{a.name}</span>
                  <span className={`onboard-agent-status ${ready && a.signedIn !== false ? "is-ok" : ""}`}>{status(a)}</span>
                </span>
                {ready && (
                  <span className="onboard-roles">
                    <button className={`onboard-role ${writer === a.id ? "is-on" : ""}`} aria-pressed={writer === a.id} onClick={() => pickWriter(a.id)}>
                      {t("onboard.roleWrite")}
                    </button>
                    {a.reviews && (
                      <button
                        className={`onboard-role ${reviewer === a.id ? "is-on" : ""}`}
                        aria-pressed={reviewer === a.id}
                        onClick={() => pickReviewer(a.id)}
                      >
                        {t("onboard.roleReview")}
                      </button>
                    )}
                  </span>
                )}
                {canSetUp(a) ? (
                  <button className="btn small" onClick={() => requestSetup(a.id)}>
                    {a.tooOld ? t("setup.update") : t("setup.install")}
                  </button>
                ) : (
                  ready &&
                  a.signedIn === false &&
                  a.canSignIn && (
                    <button className="btn small" onClick={() => requestSetup(a.id)}>
                      {t("setup.signIn")}
                    </button>
                  )
                )}
              </div>
            );
          })}
        </div>
      )}
      <p className="onboard-note">{t("onboard.agentNote")}</p>
    </>
  );
}

/** Step 2: add one or more repositories; they open when the guide ends. */
function ProjectStep({ snap, dragging, adder }: { snap: Snapshot; dragging: boolean; adder: ProjectAdder }) {
  const t = useT();
  const projects = userProjects(snap);
  return (
    <>
      <h1>{t("onboard.projectTitle")}</h1>
      <p className="onboard-lead">{t("welcome.body")}</p>
      {projects.length > 0 && (
        <div className="onboard-list">
          {projects.map((p) => (
            <div key={p.id} className="onboard-added">
              <CheckIcon size={14} strokeWidth={2.4} className="onboard-added-tick" />
              <Folder size={14} strokeWidth={1.75} className="dim" />
              <span className="onboard-agent-name">{p.name}</span>
              <span className="meta ellipsis">{tildify(p.root)}</span>
            </div>
          ))}
        </div>
      )}
      <div className={`dropzone onboard-drop ${dragging ? "is-over" : ""}`}>
        <Upload size={18} strokeWidth={1.75} />
        <span>{t("welcome.drop")}</span>
      </div>
      {/* Added projects show above; they're opened when the guide ends. */}
      <AddProject adder={adder} onAdded={() => {}} />
    </>
  );
}

/** Step 3: how much the bot may do on its own, and which patrols it runs. */
function BotStep({
  autonomy,
  setAutonomy,
  patrols,
  setPatrols,
  onError,
}: {
  autonomy: Autonomy | null;
  setAutonomy(level: Autonomy): void;
  patrols: BotHome["patrols"];
  setPatrols(patrols: BotHome["patrols"]): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const level = autonomy ?? "auto";
  return (
    <>
      <div className="onboard-title-row">
        <DuoloMark size={40} />
        <div>
          <h1>{t("onboard.botTitle")}</h1>
          <p className="onboard-lead">{t("onboard.botBody")}</p>
        </div>
      </div>
      <div className="onboard-section">{t("settings.botAutonomy")}</div>
      <div className="onboard-choices" role="radiogroup" aria-label={t("settings.botAutonomy")}>
        {AUTONOMY.map((option) => (
          <button
            key={option}
            role="radio"
            aria-checked={level === option}
            className={`onboard-choice ${level === option ? "is-on" : ""}`}
            disabled={!autonomy}
            onClick={() => {
              setAutonomy(option);
              api.setBotAutonomy(option).catch(onError);
            }}
          >
            <span className="onboard-choice-name">
              {t(AUTONOMY_TEXT[option].name)}
              {option === "auto" && <span className="onboard-badge">{t("onboard.recommended")}</span>}
            </span>
            <span className="onboard-choice-hint">{t(AUTONOMY_TEXT[option].hint)}</span>
          </button>
        ))}
      </div>
      {patrols.length > 0 && (
        <>
          <div className="onboard-section">{t("onboard.patrols")}</div>
          <div className="onboard-list">
            {patrols.map((p) => (
              <label key={p.id} className="onboard-patrol">
                <span className="cap-tile" style={{ "--tone": "var(--pass)" } as CSSProperties}>
                  <Eye size={15} strokeWidth={1.9} />
                </span>
                <span className="grow">
                  <span className="onboard-agent-name">{p.title}</span>
                  <span className="onboard-agent-status">{p.body}</span>
                </span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={p.enabled}
                  onChange={(e) => {
                    const on = e.target.checked;
                    setPatrols(patrols.map((x) => (x.id === p.id ? { ...x, enabled: on } : x)));
                    api.setPatrolEnabled(p.id, on).catch(onError);
                  }}
                />
              </label>
            ))}
          </div>
        </>
      )}
      <p className="onboard-note">{t("onboard.botNote")}</p>
    </>
  );
}

/** Step 4: pair a phone with a one-time code; the step notices when a new phone shows up. */
function PhoneStep({ onPaired, onError }: { onPaired(name: string): void; onError(err: unknown): void }) {
  const t = useT();
  const [status, setStatus] = useState<LinkStatus | null>(null);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [making, setMaking] = useState(false);
  const [paired, setPaired] = useState<string | null>(null);
  const known = useRef<Set<string> | null>(null);

  const refresh = useCallback(() => {
    api.linkStatus().then(setStatus, () => {});
    api.linkPhones().then((list) => {
      const fresh = known.current ? list.find((p) => !known.current!.has(p.id)) : undefined;
      if (fresh) {
        setPairing(null);
        setPaired(fresh.name);
        onPaired(fresh.name);
      }
      known.current = new Set(list.map((p) => p.id));
    }, () => {});
  }, [onPaired]);
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, PHONE_POLL_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);
  useEffect(() => {
    if (!pairing) return;
    const timer = window.setTimeout(() => setPairing(null), Math.max(0, pairing.expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [pairing]);

  const pair = async () => {
    setMaking(true);
    try {
      setPairing(await api.linkPair());
    } catch (err) {
      onError(err);
    } finally {
      setMaking(false);
    }
  };
  const off = status?.state === "off";
  return (
    <>
      <h1>{t("onboard.phoneTitle")}</h1>
      <p className="onboard-lead">{t("onboard.phoneBody")}</p>
      <div className="onboard-phone">
        <div className="onboard-phone-steps">
          <div className="onboard-phone-step">
            <span className="onboard-step-num">1</span>
            <span className="grow">
              <span className="onboard-agent-name">{t("onboard.phoneInstall")}</span>
              <span className="onboard-agent-status">{t("onboard.phoneInstallHint")}</span>
            </span>
          </div>
          <div className="onboard-phone-step">
            <span className="onboard-step-num">2</span>
            <span className="grow">
              <span className="onboard-agent-name">{t("onboard.phoneScan")}</span>
              <span className="onboard-agent-status">{t("phone.scanHint")}</span>
            </span>
          </div>
          {paired ? (
            <div className="onboard-paired">
              <Smartphone size={15} strokeWidth={1.9} />
              {t("onboard.phonePaired", { name: paired })}
            </div>
          ) : (
            <button className="btn primary onboard-pair" disabled={off || making} onClick={() => void pair()}>
              <QrCode size={14} strokeWidth={1.75} />
              {pairing ? t("phone.newCode") : t("phone.showCode")}
            </button>
          )}
          {off && <p className="onboard-note">{t("onboard.phoneOff")}</p>}
        </div>
        <div className={`onboard-qr ${pairing ? "is-on" : ""}`}>
          {pairing ? (
            <img src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(pairing.svg)}`} alt={t("phone.pair")} width={188} height={188} />
          ) : (
            <QrCode size={56} strokeWidth={1.25} />
          )}
        </div>
      </div>
      <p className="onboard-note">{t("onboard.phoneLater")}</p>
    </>
  );
}
