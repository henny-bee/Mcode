// The native editor bundle replaces this module with the same function
// (scripts/native-editor/build.mjs). This copy keeps the editor helpers
// type-checking.
export const basename = (path: string): string =>
  path.replace(/\\/g, "/").replace(/\/+$/, "").split("/").pop() || "/";
