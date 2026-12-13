# mek-cli

Asking about CI from a terminal or an agent: `mek run list|view|why|wait|log`, `mek pr checks`
and `mek mcp`, the same as MCP tools. `mek run rerun|cancel` change a run; agents
can do that only so often, counted in one file for all of a user's servers. It asks github.com, GitHub with data residency and
GitHub Enterprise Server; mek itself has nothing to ask yet.

One table, `OPERATIONS` in `src/table.rs`, makes both the commands and the tools.
