import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, RotateCcw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { errorMessage, useT } from "../../i18n";
import type { PluginWidget } from "../../lib/api";
import { panelContext } from "../../lib/pluginContext";
import { newBoard, slide, spawnTile, type Direction } from "./game";

const directions = [
  ["left", ArrowLeft, "←"], ["up", ArrowUp, "↑"], ["down", ArrowDown, "↓"], ["right", ArrowRight, "→"],
] as const;

function Puzzle({ paused }: { paused: boolean }) {
  const t = useT();
  const [board, setBoard] = useState(newBoard);
  const over = directions.every(([dir]) => slide(board, dir) === board);
  const move = (dir: Direction) => {
    if (paused) return;
    setBoard((old) => {
      const next = slide(old, dir);
      return next === old ? old : spawnTile(next);
    });
  };
  return <div tabIndex={0} aria-label={t("widgets.puzzle")} onKeyDown={(e) => {
    const direction = directions.find(([dir]) => e.key.toLowerCase() === "arrow" + dir);
    if (direction) { e.preventDefault(); e.stopPropagation(); move(direction[0]); }
  }}>
    <div className="puzzle-grid">
      {board.map((value, index) => <span key={index} data-filled={value > 0 || undefined}
        style={{ opacity: value ? Math.min(1, 0.72 + Math.log2(value) / 35) : 1 }}>{value || ""}</span>)}
    </div>
    <div className="widget-controls">
      {directions.map(([dir, Icon, label]) => <button key={dir} className="icon-btn" title={label}
        disabled={paused || over} onClick={() => move(dir)}><Icon size={16} /></button>)}
      <span className="grow" role="status">{paused ? t("status.needs_input") : over ? t("widgets.gameOver") : ""}</span>
      <button className="icon-btn" title={t("widgets.restart")} onClick={() => setBoard(newBoard())}><RotateCcw size={15} /></button>
    </div>
  </div>;
}

function Music() {
  const t = useT();
  const [file, setFile] = useState<File | null>(null);
  const [url, setUrl] = useState("");
  useEffect(() => {
    if (!file) return;
    const url = URL.createObjectURL(file);
    setUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [file]);
  return <div className="widget-music">
    <label>{t("widgets.chooseAudio")}<input type="file" accept="audio/*" onChange={(e) => setFile(e.target.files?.[0] ?? null)} /></label>
    {file && url && <audio key={url} controls src={url} aria-label={file.name} />}
  </div>;
}

/** What the monitor plugin's `sample` command answers: CPU use in percent, memory in bytes. */
interface MonitorSample {
  cpu: number;
  used: number;
  total: number;
}

function Monitor() {
  const t = useT();
  const [sample, setSample] = useState<MonitorSample>();
  const [error, setError] = useState("");
  const translate = useRef(t);
  translate.current = t;
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        // The widget's own plugin samples the counters (plugins/duolo.monitor).
        const next = await panelContext("duolo.monitor").run<MonitorSample>("sample", []);
        if (active) { setSample(next); setError(""); }
      } catch (e) {
        if (active) setError(errorMessage(translate.current, e));
      } finally {
        if (active) timer = setTimeout(poll, 2000);
      }
    };
    void poll();
    return () => { active = false; clearTimeout(timer); };
  }, []);
  if (error) return <p role="alert">{error}</p>;
  if (!sample) return <p>{t("common.pleaseWait")}</p>;
  const gib = (bytes: number) => (bytes / 1024 ** 3).toLocaleString(undefined, { maximumFractionDigits: 1 });
  return <div className="widget-monitor">
    <label><span>{t("widgets.cpu")}</span><strong>{Math.round(sample.cpu)}%</strong><progress max={100} value={sample.cpu} /></label>
    <label><span>{t("widgets.memory")}</span><strong>{t("widgets.memoryAmount", { used: gib(sample.used), total: gib(sample.total) })}</strong>
      <progress max={sample.total || 1} value={sample.used} /></label>
  </div>;
}

export function WidgetContent({ widget, paused }: { widget: PluginWidget; paused: boolean }) {
  switch (widget.native) {
    case "music": return <Music />;
    case "monitor": return <Monitor />;
    case "puzzle": return <Puzzle paused={paused} />;
    default: return <div className="widget-blocks">{widget.blocks.map((b, i) => {
      if (b.type === "code") return <pre key={i}>{b.text}</pre>;
      if (b.type === "heading") return <strong key={i}>{b.text}</strong>;
      return <p key={i}>{b.text}</p>;
    })}</div>;
  }
}
