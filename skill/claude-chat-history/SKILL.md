---
name: claude-chat-history
description: Search, read, and summarize local Claude Code chats with the read-only claude-chats CLI. Use to recover prior Claude decisions, find work by project or date, or resume a task from Claude history.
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

The CLI streams history read-only and writes results to stdout. Briefs use loopback Ollama and keep excerpts and summaries in RAM. Avoid exporting chat logs as part of this workflow.
