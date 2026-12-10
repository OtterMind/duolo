import type { Review, Status, Task, TaskState } from "../lib/api";
import { statusKey } from "../lib/format";
import { useT, type MessageKey } from "../i18n";

/** 任务状态的文案，和手机端同一组键（`state.*`）。 */
export function useStateLabel() {
  const t = useT();
  return (task: Task) => t(`state.${task.state}` as MessageKey, { count: task.review?.issues ?? 0 });
}

// GitHub Octicons（MIT），16 × 16；手机端用的是同一组（mobile/scripts/gen-icons.mjs）。
const GLYPHS = {
  checkCircle:
    "M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8Zm1.5 0a6.5 6.5 0 1 0 13 0 6.5 6.5 0 0 0-13 0Zm10.28-1.72-4.5 4.5a.75.75 0 0 1-1.06 0l-2-2a.751.751 0 0 1 .018-1.042.751.751 0 0 1 1.042-.018l1.47 1.47 3.97-3.97a.751.751 0 0 1 1.042.018.751.751 0 0 1 .018 1.042Z",
  checkCircleFill:
    "M8 16A8 8 0 1 1 8 0a8 8 0 0 1 0 16Zm3.78-9.72a.751.751 0 0 0-.018-1.042.751.751 0 0 0-1.042-.018L6.75 9.19 5.28 7.72a.751.751 0 0 0-1.042.018.751.751 0 0 0-.018 1.042l2 2a.75.75 0 0 0 1.06 0Z",
  xCircleFill:
    "M2.343 13.657A8 8 0 1 1 13.658 2.343 8 8 0 0 1 2.343 13.657ZM6.03 4.97a.751.751 0 0 0-1.042.018.751.751 0 0 0-.018 1.042L6.94 8 4.97 9.97a.749.749 0 0 0 .326 1.275.749.749 0 0 0 .734-.215L8 9.06l1.97 1.97a.749.749 0 0 0 1.275-.326.749.749 0 0 0-.215-.734L9.06 8l1.97-1.97a.749.749 0 0 0-.326-1.275.749.749 0 0 0-.734.215L8 6.94Z",
  skip: "M8 0a8 8 0 1 1 0 16A8 8 0 0 1 8 0ZM1.5 8a6.5 6.5 0 1 0 13 0 6.5 6.5 0 0 0-13 0Zm9.78-2.22-5.5 5.5a.749.749 0 0 1-1.275-.326.749.749 0 0 1 .215-.734l5.5-5.5a.751.751 0 0 1 1.042.018.751.751 0 0 1 .018 1.042Z",
  draft:
    "M14.307 11.655a.75.75 0 0 1 .165 1.048 8.05 8.05 0 0 1-1.769 1.77.75.75 0 0 1-.883-1.214 6.552 6.552 0 0 0 1.44-1.439.75.75 0 0 1 1.047-.165Zm-2.652-9.962a.75.75 0 0 1 1.048-.165 8.05 8.05 0 0 1 1.77 1.769.75.75 0 0 1-1.214.883 6.552 6.552 0 0 0-1.439-1.44.75.75 0 0 1-.165-1.047ZM6.749.097a8.074 8.074 0 0 1 2.502 0 .75.75 0 1 1-.233 1.482 6.558 6.558 0 0 0-2.036 0A.751.751 0 0 1 6.749.097ZM.955 6.125a.75.75 0 0 1 .624.857 6.558 6.558 0 0 0 0 2.036.75.75 0 1 1-1.482.233 8.074 8.074 0 0 1 0-2.502.75.75 0 0 1 .858-.624Zm14.09 0a.75.75 0 0 1 .858.624c.13.829.13 1.673 0 2.502a.75.75 0 1 1-1.482-.233 6.558 6.558 0 0 0 0-2.036.75.75 0 0 1 .624-.857Zm-8.92 8.92a.75.75 0 0 1 .857-.624 6.558 6.558 0 0 0 2.036 0 .75.75 0 1 1 .233 1.482c-.829.13-1.673.13-2.502 0a.75.75 0 0 1-.624-.858Zm-4.432-3.39a.75.75 0 0 1 1.048.165 6.552 6.552 0 0 0 1.439 1.44.751.751 0 0 1-.883 1.212 8.05 8.05 0 0 1-1.77-1.769.75.75 0 0 1 .166-1.048Zm2.652-9.962A.75.75 0 0 1 4.18 2.74a6.556 6.556 0 0 0-1.44 1.44.751.751 0 0 1-1.212-.883 8.05 8.05 0 0 1 1.769-1.77.75.75 0 0 1 1.048.166Z",
  eye: "M8 2c1.981 0 3.671.992 4.933 2.078 1.27 1.091 2.187 2.345 2.637 3.023a1.62 1.62 0 0 1 0 1.798c-.45.678-1.367 1.932-2.637 3.023C11.67 13.008 9.981 14 8 14c-1.981 0-3.671-.992-4.933-2.078C1.797 10.83.88 9.576.43 8.898a1.62 1.62 0 0 1 0-1.798c.45-.677 1.367-1.931 2.637-3.022C4.33 2.992 6.019 2 8 2ZM1.679 7.932a.12.12 0 0 0 0 .136c.411.622 1.241 1.75 2.366 2.717C5.176 11.758 6.527 12.5 8 12.5c1.473 0 2.825-.742 3.955-1.715 1.124-.967 1.954-2.096 2.366-2.717a.12.12 0 0 0 0-.136c-.412-.621-1.242-1.75-2.366-2.717C10.824 4.242 9.473 3.5 8 3.5c-1.473 0-2.825.742-3.955 1.715-1.124.967-1.954 2.096-2.366 2.717ZM8 10a2 2 0 1 1-.001-3.999A2 2 0 0 1 8 10Z",
  alert:
    "M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z",
} as const;

type Tone = "wait" | "bad" | "write" | "review" | "pass" | "gray" | "faint";
/** `spin` 是转的圈，`ask` 是圆里的感叹号，`count` 是圆里的问题数，其余是 Octicon。 */
type Glyph = keyof typeof GLYPHS | "spin" | "ask" | "count";

const LOOK: Record<TaskState, [Tone, Glyph]> = {
  needs_you: ["wait", "ask"],
  issues: ["bad", "count"],
  review_failed: ["bad", "alert"],
  crashed: ["bad", "xCircleFill"],
  writing: ["write", "spin"],
  reviewing: ["review", "spin"],
  passed: ["pass", "checkCircleFill"],
  reviewed: ["gray", "eye"],
  written: ["gray", "checkCircle"],
  ended: ["gray", "skip"],
  not_started: ["faint", "draft"],
};

/** 单个 Agent、终端的状态，和任务状态同一套；未启动不显示。 */
const STATUS_LOOK: Record<Exclude<Status, "not_started">, [Tone, Glyph]> = {
  running: ["write", "spin"],
  needs_input: ["wait", "ask"],
  idle: ["gray", "checkCircle"],
  exited: ["gray", "skip"],
  failed: ["bad", "xCircleFill"],
};

/** 任务状态的颜色（`tone-*`），状态图标和状态文字用同一个。 */
export const stateTone = (state: TaskState) => LOOK[state][0];

/**
 * 状态图标，参照 GitHub：颜色在图标上，不加底；只有要你处理的（等你确认、审出问题）是实心圆。
 * 琥珀色只表示等你确认，红色是出了问题，绿色只表示审阅通过，蓝色在写，紫色在审，灰色是没有下一步。
 */
function Badge({ tone, glyph, label, size, count = 0 }: { tone: Tone; glyph: Glyph; label: string; size: number; count?: number }) {
  return (
    <svg className={`state-badge tone-${tone}`} width={size} height={size} viewBox="0 0 16 16" role="img" aria-label={label}>
      <title>{label}</title>
      {glyph === "spin" ? (
        <>
          <circle className="state-track" cx="8" cy="8" r="6.5" />
          <path className="state-arc" d="M8 1.5a6.5 6.5 0 0 1 6.5 6.5" />
        </>
      ) : glyph === "ask" ? (
        <>
          <circle className="state-fill" cx="8" cy="8" r="8" />
          <path className="state-ask" d="M8 4v4.6M8 11.6v.01" />
        </>
      ) : glyph === "count" ? (
        <>
          <circle className="state-fill" cx="8" cy="8" r="8" />
          <text className="state-count" x="8" y="8" dy=".36em" textAnchor="middle" fontSize={count > 9 ? 8 : 10.5}>
            {count > 9 ? "9+" : count}
          </text>
        </>
      ) : (
        <path className="state-fill" d={GLYPHS[glyph]} />
      )}
    </svg>
  );
}

/** 侧边栏里任务的状态（写代码的 Agent 和审阅合在一起，后端算好），和手机端同一套。 */
export function StateIcon({ task, size = 14 }: { task: Task; size?: number }) {
  const label = useStateLabel()(task);
  const [tone, glyph] = LOOK[task.state];
  return <Badge tone={tone} glyph={glyph} label={label} size={size} count={task.review?.issues ?? 0} />;
}

/** 一个 Agent 或终端的状态（任务页顶部、终端标签）。 */
export function StatusIcon({ status, size = 14 }: { status: Status; size?: number }) {
  const t = useT();
  if (status === "not_started") return null;
  const [tone, glyph] = STATUS_LOOK[status];
  return <Badge tone={tone} glyph={glyph} label={t(statusKey(status))} size={size} />;
}

/** 审阅结论的图标，和手机端时间线里审阅那一行同一套。 */
export function ReviewIcon({ review, size = 12 }: { review: Review; size?: number }) {
  const t = useT();
  // A round for another base shows no verdict: it isn't about the current change.
  const state: TaskState =
    review.staleBase != null
      ? "reviewed"
      : !review.ok
        ? "review_failed"
        : review.verdict === "issues"
          ? "issues"
          : review.verdict === "pass"
            ? "passed"
            : "reviewed";
  const [tone, glyph] = LOOK[state];
  return <Badge tone={tone} glyph={glyph} label={t(`state.${state}` as MessageKey, { count: review.issues })} size={size} count={review.issues} />;
}

/** 在干活的转圈（汇总里的数字、对话里的「正在处理」），在写是蓝色，在审是紫色。读屏念 `label`。 */
export function RunningIcon({ label, reviewing = false, size = 12 }: { label: string; reviewing?: boolean; size?: number }) {
  return <Badge tone={reviewing ? "review" : "write"} glyph="spin" label={label} size={size} />;
}
