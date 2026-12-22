// Built-ins newer than the oldest WebKit Duolo runs in (macOS 12.0 ships Safari 15.0; vite.config.ts `build.target`).
// esbuild lowers syntax to that target but never adds missing built-ins, and a dependency calling one throws while
// rendering. react-markdown calls `Object.hasOwn` (Safari 15.4) on every chat message. Imported first by main.tsx.
// scripts/check-bundle.mjs fails the build on other built-ins Safari 15.0 lacks, so a new one is added here.

if (!("hasOwn" in Object)) {
  Object.defineProperty(Object, "hasOwn", {
    configurable: true,
    writable: true,
    value: (object: object, key: PropertyKey) => Object.prototype.hasOwnProperty.call(Object(object), key),
  });
}

/** `at` of arrays and strings (Safari 15.4): from the end for a negative index, `undefined` outside. */
function at<T>(this: ArrayLike<T>, index: number): T | undefined {
  const n = Math.trunc(index) || 0;
  const i = n < 0 ? this.length + n : n;
  return i < 0 || i >= this.length ? undefined : this[i];
}

for (const proto of [Array.prototype, String.prototype]) {
  if (typeof (proto as { at?: unknown }).at !== "function") {
    Object.defineProperty(proto, "at", { configurable: true, writable: true, value: at });
  }
}

/** `crypto.randomUUID` (Safari 15.4): a version 4 UUID from `getRandomValues`. */
if (typeof crypto !== "undefined" && typeof crypto.randomUUID !== "function") {
  Object.defineProperty(crypto, "randomUUID", {
    configurable: true,
    writable: true,
    value: () => {
      const b = crypto.getRandomValues(new Uint8Array(16));
      b[6] = (b[6] & 0x0f) | 0x40;
      b[8] = (b[8] & 0x3f) | 0x80;
      const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
      return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
    },
  });
}

export {};
