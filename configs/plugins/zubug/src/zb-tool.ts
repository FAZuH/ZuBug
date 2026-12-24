/** The zb tool behind a session tool name, or undefined when it is not zb. */
// Another MCP server's `x.list` or `x_get_record` is never a zb tool.
export function zbToolName(tool: string): string | undefined {
  const dot = tool.lastIndexOf(".")
  if (dot !== -1) {
    const server = tool.slice(0, dot)
    if (server !== "zb" && !server.startsWith("zb-")) return undefined
    return tool.slice(dot + 1)
  }
  return /^zb(?:-[0-9A-Za-z]+)?_(.+)$/.exec(tool)?.[1]
}
