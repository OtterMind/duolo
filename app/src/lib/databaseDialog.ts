// 数据库窗口由侧边栏管着；任务标题栏上的数据库图标通过这里请它打开。

const EVENT = "duolo:database";

/** 打开任务所在项目的数据库窗口，直接看这个任务的权限。 */
export function openDatabaseFor(task: number) {
  window.dispatchEvent(new CustomEvent(EVENT, { detail: task }));
}

/** 侧边栏里调用：收到请求时打开。 */
export function onDatabaseRequest(handle: (task: number) => void): () => void {
  const listener = (e: Event) => handle((e as CustomEvent<number>).detail);
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
}
