import { useRef, useState } from "react";
import { composing } from "../lib/platform";

/** A name edited in place: Enter or leaving it keeps what is typed (it may be empty), Esc gives null. */
export function RenameInput({ initial, label, placeholder, onDone }: {
  initial: string;
  label?: string;
  placeholder?: string;
  onDone(next: string | null): void;
}) {
  const [value, setValue] = useState(initial);
  const done = useRef(false);
  const finish = (next: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(next === null ? null : next.trim());
  };
  return (
    <input
      className="rename-input grow"
      aria-label={label}
      placeholder={placeholder}
      autoFocus
      value={value}
      onClick={(e) => e.stopPropagation()}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => finish(value)}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (composing(e.nativeEvent)) return;
        if (e.key === "Enter") finish(value);
        if (e.key === "Escape") finish(null);
      }}
    />
  );
}
