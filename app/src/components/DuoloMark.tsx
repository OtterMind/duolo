/** The desktop bot avatar, with an optional presence indicator. */
export function DuoloMark({ size, dot = false, label }: { size: number; dot?: boolean; label?: string }) {
  return (
    <span className="duolo-mark" style={{ width: size, height: size }}>
      <svg width={size} height={size} viewBox="0 0 100 100" role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
        <rect width="100" height="100" rx="26" fill="#1e1e1e" />
        {/* A thin rim keeps the avatar visible against the dark sidebar. */}
        <rect x="1" y="1" width="98" height="98" rx="25" fill="none" stroke="rgba(255,255,255,0.12)" strokeWidth="2" />
        <circle cx="56.6" cy="50" r="20.8" fill="#ededed" />
        <circle cx="56.6" cy="50" r="16" fill="#1e1e1e" />
        <circle cx="43.4" cy="50" r="20.8" fill="#ededed" />
      </svg>
      {dot && <span className="duolo-mark-dot" />}
    </span>
  );
}
