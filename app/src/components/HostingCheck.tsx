import { useEffect, useState } from "react";
import { errorMessage, useT } from "../i18n";
import { api, type HostingCheck as Check } from "../lib/api";
import { Dialog } from "./PublishDialogs";

/** What stands between the task's repositories and GitHub or GitLab, step by step (see `duolo_git::diagnose`). */
export function HostingCheck({ task, onDone }: { task: number; onDone(): void }) {
  const t = useT();
  const [checks, setChecks] = useState<Check[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    api.hostingCheck(task).then((c) => live && setChecks(c), (e) => live && setError(errorMessage(t, e)));
    return () => { live = false; };
  }, [task]);
  const row = (label: string, value: string | null | undefined) =>
    <div className="hosted-row"><span className="dim">{label}</span><span className="grow mono ellipsis" title={value ?? ""}>{value || t("doctor.unknown")}</span></div>;
  return <Dialog title={t("doctor.title")} onDone={onDone}>
    <div className="hosted-body selectable">
      {!checks && !error && <p className="dim">{t("common.pleaseWait")}</p>}
      {checks?.map((c) => <section key={c.name}>
        {c.name && <strong>{c.name}</strong>}
        {row(t("doctor.remote"), c.remote)}
        {row(t("doctor.host"), c.host + " · " + (c.forge === "github" ? "GitHub" : c.forge === "gitlab" ? "GitLab" : t("doctor.pushOnly")))}
        {c.forge && row(t("doctor.cli"), c.cli ?? t("doctor.missing"))}
        {c.forge && row(t("doctor.account"), c.account)}
        {c.server && row(t("doctor.server"), c.server)}
        {c.rate && row(t("doctor.rate"), `${c.rate.remaining}/${c.rate.limit}`)}
        {c.problem ? <p className="changes-error" role="alert">{c.problem}</p> : <p className="checks-pass">{t("doctor.ok")}</p>}
      </section>)}
      {error && <p className="changes-error" role="alert">{error}</p>}
    </div>
    <div className="dialog-actions"><span className="grow" /><button className="btn" onClick={onDone}>{t("common.done")}</button></div>
  </Dialog>;
}
