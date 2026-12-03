/** Duolo 的标志（实心圆叠一个圆环，和应用图标同一个），Duolo Bot 的头像。`dot` 时右下角带个绿点。 */
export function DuoloMark({ size, dot = false, label }: { size: number; dot?: boolean; label?: string }) {
  return (
    <span className="duolo-mark" style={{ width: size, height: size }}>
      <svg width={size} height={size} viewBox="0 0 100 100" role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
        <rect width="100" height="100" rx="26" fill="#0a0a0a" />
        {/* 内侧一圈细亮边：深色背景上也看得出方块的边（和应用图标一样，见 mobile/scripts/gen-app-icon.swift）。 */}
        <rect x="1" y="1" width="98" height="98" rx="25" fill="none" stroke="rgba(255,255,255,0.22)" strokeWidth="2" />
        <circle cx="57.59" cy="50" r="23.92" fill="#fff" />
        <circle cx="57.59" cy="50" r="18.4" fill="#0a0a0a" />
        <circle cx="42.41" cy="50" r="23.92" fill="#fff" />
      </svg>
      {dot && <span className="duolo-mark-dot" />}
    </span>
  );
}
