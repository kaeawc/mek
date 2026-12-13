# mek-cli

Asking about CI from a terminal or an agent: `mek run list|view|why|wait|log`, `mek pr checks`
and `mek mcp`, the same questions as MCP tools. It asks github.com, GitHub with data residency and
GitHub Enterprise Server; mek itself has nothing to ask yet.

One table, `OPERATIONS` in `src/table.rs`, makes both the commands and the tools.
