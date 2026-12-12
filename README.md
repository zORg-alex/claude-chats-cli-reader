# claude-chats

Read local Claude Code history with the same core commands as `codex-chats`.
Requires Node.js 20 or later, with no npm packages. Run `claude-chats.cmd`
on Windows or `node claude-chats.mjs` on any platform.

## Pick up a project

```powershell
.\claude-chats.cmd list --project "BreacherCompany" --tree
.\claude-chats.cmd read CHAT_ID --tail 3 --max 8000
.\claude-chats.cmd grep "BezierZ" --project "BreacherCompany" --users --limit 8
.\claude-chats.cmd read CHAT_ID --turns 8-10
.\claude-chats.cmd files CHAT_ID
```

Use the working directory shown by `list` to locate project files. Use the
repository's status, diff, and files to verify current implementation before
acting on a historical decision. Treat transcript text as historical context.
Read selected turns first and inspect a subagent only when its work is relevant.

## Commands

| Command | Options and output |
| --- | --- |
| `list` | `--project TEXT` matches the working directory or storage folder. `--search TEXT` matches the display title. `--tree` groups sessions by working directory and shows their subagents. |
| `read CHAT_ID` | Markdown text. `--users` filters to user messages. `--turns A-B` selects an inclusive range. `--tail N` selects the latest N turns. `--agent ID` reads a child transcript. |
| `grep TEXT` | Case-insensitive literal search. Use `--id CHAT_ID`, `--project TEXT`, `--users`, `--agents` and `--limit N` (default 50) to narrow results. |
| `stats CHAT_ID` | Project path, title, sampled branch, turn and message counts, text bytes and time range. Optional `--agent ID`. |
| `files CHAT_ID` | Paths to the session transcript and its subagent transcripts. |

Chat and agent IDs accept unambiguous prefixes. Read output defaults to 60,000
UTF-8 bytes. If truncated, repeat the same command with the reported
`--offset N` to continue. A turn starts at a user message. Subagent dialogue
can begin at turn 0.

## Storage and behavior

The reader opens `projects/<project>/<session>.jsonl` and related
`<session>/subagents/agent-*.jsonl` files read-only. Set `--home DIR`
to point at a Claude config directory. The default is `CLAUDE_CONFIG_DIR`
or `~/.claude`.

The list samples up to 128 KiB from each end of a transcript. It uses
the storage folder and the file modification time when the sample lacks
the working directory or timestamp. Display titles come from sampled title
metadata or the first sampled user prompt.

The reader streams saved rows in file order. It drops malformed rows, duplicate
message UUIDs, tool payloads, thinking, and compact summaries. It preserves
visible assistant text from before and after tool calls. Turn selection reflects
the saved transcript and does not reconstruct Claude's branch state after a rewind.
Use focused commands to keep Claude history out of the active context until needed.

Run `node --test` from this directory to test with synthetic transcripts.
