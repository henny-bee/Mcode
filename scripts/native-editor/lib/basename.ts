/** The last path segment, for either slash: `C:\src\a.ts/` -> `a.ts`, `/` -> `/`. */
export const basename = (path: string): string =>
  path.replace(/\\/g, "/").replace(/\/+$/, "").split("/").pop() || "/";
