import { createContext } from "react";

/** The task what is drawn belongs to; null outside of one. For links, which may be the task's host's. */
export const TaskNumber = createContext<number | null>(null);
