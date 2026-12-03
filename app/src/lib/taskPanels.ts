const event = "duolo:task-panel";

export function toggleTaskPanel(task: number, action: string) {
  window.dispatchEvent(new CustomEvent(event, { detail: { task, action } }));
}

export function onTaskPanel(task: number, toggle: (action: string) => void) {
  const receive = (e: Event) => {
    const detail = (e as CustomEvent<{ task: number; action: string }>).detail;
    if (detail.task === task) toggle(detail.action);
  };
  window.addEventListener(event, receive);
  return () => window.removeEventListener(event, receive);
}
