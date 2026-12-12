/** Sync on mount too, including when the desktop starts in the background. */
export function onVisibility(sync: (visible: boolean) => void) {
  const update = () => sync(!document.hidden);
  document.addEventListener("visibilitychange", update);
  update();
  return () => document.removeEventListener("visibilitychange", update);
}

/** Only for display data. Refresh immediately on return without replaying missed ticks. */
export function pollVisible(refresh: () => void, ms: number, initial = true) {
  let timer: number | undefined;
  let refreshNow = initial;
  const stop = onVisibility((visible) => {
    window.clearInterval(timer);
    if (visible) {
      timer = window.setInterval(refresh, ms);
      if (refreshNow) refresh();
    }
    refreshNow = true;
  });
  return () => {
    stop();
    window.clearInterval(timer);
  };
}
