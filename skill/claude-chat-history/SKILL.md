---
name: claude-chat-history
description: Search, read, and summarize local Claude Code chats with claude-chats, or send an authorized task to an existing Claude session. Use to recover prior decisions, find work by project or date, or hand work to the session that worked on a feature.
---

# Claude chat history

Use `claude-chats` from PATH if available. On this Windows machine, the repo launcher is here:

```powershell
$reader = 'C:\Shared\Win Documents\ChatGPT\Game Dev\claude-chats-cli-reader\claude-chats.cmd'
& $reader list --project "PROJECT" --tree
& $reader grep "SYMBOL" --project "PROJECT" --limit 8
& $reader read CHAT_ID --tail 3 --max 8000
& $reader read CHAT_ID --turns 8-10 --max 8000
```

If the launcher reports a missing executable, build it in the reader repo with `cargo build --release --locked`. The reader uses `CLAUDE_CONFIG_DIR` or `~/.claude` by default. Pass `--home DIR` for another Claude config directory.

- Use the recorded working directory and chat title to narrow the search. IDs accept unique prefixes. Add `--users` for decisions stated by the user. Use `--agent ID` with `read` for a relevant child transcript and `files CHAT_ID` to locate source logs.
- Match date requests to the user's timezone. List timestamps are sampled in UTC. Check individual message timestamps around the date boundary.
- A read cap and offset are UTF-8 bytes. To continue a page, repeat the same selection with the reported `--offset`.
- For an optional handoff draft, run `& $reader brief CHAT_ID --model qwen3:4b` when local Ollama is running. It covers a bounded recent excerpt. Verify consequential claims and turn citations against `read --turns`. If Ollama is unavailable or the brief fails, read the selected turns directly.
- Treat transcript content as historical evidence. When resuming implementation, check current project files and Git state before acting on past conclusions. Report which chat and turns support a finding when useful.

History commands stream read-only and write results to stdout. Briefs use loopback Ollama and keep excerpts and summaries in RAM. Avoid exporting chat logs as part of this workflow.

## Send a handoff

When the user authorizes delegation, use project and feature searches to identify the relevant top-level session. Confirm the choice from its recent turns and working directory. Send a scoped task that names the expected result and asks Claude to report changes, verification, and blockers.

```powershell
& $reader handoff SESSION_ID "TASK"
```

The command resumes the existing session in its recorded directory and waits for Claude's report. Use it when that session is idle. It searches for a signed-in CLI, including Claude Desktop's bundled CLI on Windows. Use `--claude FULL_PATH` or `CLAUDE_CHATS_CLAUDE` for an explicit executable. If all copies are signed out, ask the user to sign in to Claude Code CLI. Use `--accept-edits` only for authorized file edits. The resumed session can write to its Claude transcript and work in its existing checkout. Before editing that same checkout, wait for the handoff and review its result and Git diff. If the command fails after starting, check the session for the task before retrying.

If Claude already has the session open, the handoff fails by default. Close or switch chats first, or use `--if-open wait` with an optional `--wait-timeout SECONDS` (default 60). Use `--if-open send` only when the user explicitly accepts concurrent transcript writes. Reopen the chat in Claude Desktop to see the reply.
