// Paths in a task's folder or the notes': relative, with `/`. A file elsewhere goes by its absolute path.

export const isUnder = (path: string, folder: string) => path === folder || path.startsWith(`${folder}/`);

/** The folder a file is in; empty at the top. */
export function parentOf(path: string): string {
  return path.replace(/[\\/]?[^\\/]*$/, "");
}

export const nameOf = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** `@path`, the way agents take a file in a message. */
export const mention = (path: string) => (/\s/.test(path) ? `@"${path}" ` : `@${path} `);
