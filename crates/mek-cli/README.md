# mek-cli

Asking about CI from a terminal or an agent: `mek run list|view|why|wait|log`, `mek pr checks`
and `mek mcp`, the same as MCP tools. `mek run rerun|cancel` change a run; agents
and scripts can do that only so often, counted in one file for each user. It asks github.com, GitHub with data residency and
GitHub Enterprise Server; mek itself has nothing to ask yet.

One table, `OPERATIONS` in `src/table.rs`, makes both the commands and the tools. MCP itself is read and
written by the official SDK, `rmcp`; `src/mcp.rs` has the tools and limits.
