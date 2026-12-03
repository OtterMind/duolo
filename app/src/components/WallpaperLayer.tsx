// The current theme's wallpaper, drawn under one region (the sidebar or a terminal) when the theme lists that
// region in `behind`. It sits above the region's background color and below its content (the region isolates
// its stacking context). Images are fixed to the window, so the sidebar and terminals show one continuous
// picture; videos are muted, loop, and pause while the window is hidden.

import { useEffect, useRef, useState, type CSSProperties } from "react";

import type { Wallpaper } from "../lib/api";
import { pluginFileUrl } from "../lib/platform";
import { onAppearanceChange, shownTheme } from "../lib/theme";

function useWallpaper(): Wallpaper | null {
  const [wallpaper, setWallpaper] = useState(() => shownTheme()?.wallpaper ?? null);
  useEffect(() => onAppearanceChange(() => setWallpaper(shownTheme()?.wallpaper ?? null)), []);
  return wallpaper;
}

export function WallpaperLayer({ region }: { region: "sidebar" | "terminal" }) {
  const wallpaper = useWallpaper();
  if (!wallpaper || !wallpaper.behind.includes(region)) return null;
  const url = pluginFileUrl(wallpaper.plugin, wallpaper.file);
  const style: CSSProperties = {
    opacity: wallpaper.opacity,
    // Blur pulls in transparent edges; scaling up a little hides them.
    filter: wallpaper.blur ? `blur(${wallpaper.blur}px)` : undefined,
    transform: wallpaper.blur ? "scale(1.06)" : undefined,
  };
  return wallpaper.video ? (
    <Video url={url} style={style} />
  ) : (
    <div className="wallpaper" aria-hidden style={{ ...style, backgroundImage: `url("${url}")` }} />
  );
}

function Video({ url, style }: { url: string; style: CSSProperties }) {
  const ref = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const sync = () => {
      const video = ref.current;
      if (!video) return;
      if (document.hidden) video.pause();
      else void video.play().catch(() => {});
    };
    document.addEventListener("visibilitychange", sync);
    return () => document.removeEventListener("visibilitychange", sync);
  }, []);
  return <video ref={ref} className="wallpaper is-video" aria-hidden src={url} style={style} muted loop autoPlay playsInline />;
}
