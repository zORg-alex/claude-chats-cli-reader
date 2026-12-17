mod brief;
mod handoff;
mod history;
mod session_guard;

use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, Parser, Subcommand};
use history::{Chat, Message, Messages, Metadata, agents, compact, discover, sample, select};
use std::collections::{HashSet, VecDeque};
use std::env;
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Read local Claude Code chat history")]
struct Cli {
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List matching sessions, newest first
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long)]
        tree: bool,
    },
    /// Print transcript text as Markdown
    Read {
        id: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        users: bool,
        #[arg(long)]
        turns: Option<String>,
        #[arg(long, conflicts_with = "turns", value_parser = positive)]
        tail: Option<usize>,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, default_value_t = 60_000, value_parser = page_size)]
        max: usize,
    },
    /// Search visible dialogue for literal text
    Grep {
        text: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        users: bool,
        #[arg(long)]
        agents: bool,
        #[arg(long, default_value_t = 50, value_parser = positive)]
        limit: usize,
    },
    /// Print session and message statistics
    Stats {
        id: String,
        #[arg(long)]
        agent: Option<String>,
    },
    /// Show transcript file paths
    Files { id: String },
    /// Send a task to an existing Claude session and wait for its report
    Handoff {
        id: String,
        task: String,
        /// Path to the native Claude Code executable
        #[arg(long)]
        claude: Option<PathBuf>,
        /// Use Claude Code's acceptEdits permission mode for this task
        #[arg(long)]
        accept_edits: bool,
        /// How to handle a session already open in Claude
        #[arg(long, value_enum, default_value = "fail")]
        if_open: session_guard::IfOpen,
        /// Maximum seconds to wait with --if-open wait
        #[arg(long, default_value_t = 60)]
        wait_timeout: u64,
    },
    /// Generate a cited handoff using local Ollama
    Brief {
        id: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, default_value_t = 12, value_parser = positive)]
        tail: usize,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value = "http://127.0.0.1:11434")]
        endpoint: String,
    },
}

fn positive(value: &str) -> std::result::Result<usize, String> {
    value
        .parse()
        .ok()
        .filter(|n| *n >= 1)
        .ok_or_else(|| "expected an integer ≥ 1".into())
}

fn page_size(value: &str) -> std::result::Result<usize, String> {
    value
        .parse()
        .ok()
        .filter(|n| *n >= 4)
        .ok_or_else(|| "expected an integer ≥ 4".into())
}

fn sampled<'a>(
    chats: impl IntoIterator<Item = &'a Chat>,
    project: Option<&str>,
    search: Option<&str>,
) -> Result<Vec<(&'a Chat, Metadata)>> {
    let project = project.unwrap_or_default().to_lowercase();
    let search = search.unwrap_or_default().to_lowercase();
    let mut list = Vec::new();
    for chat in chats {
        let metadata = sample(chat)?;
        if (metadata.cwd.to_lowercase().contains(&project)
            || chat.project.to_lowercase().contains(&project))
            && metadata.title.to_lowercase().contains(&search)
        {
            list.push((chat, metadata));
        }
    }
    list.sort_by(|(a, am), (b, bm)| {
        bm.updated
            .cmp(&am.updated)
            .then_with(|| a.source.id.cmp(&b.source.id))
    });
    Ok(list)
}

fn stamp(time: &str) -> String {
    format!(
        "{}Z",
        time.chars().take(16).collect::<String>().replace('T', " ")
    )
}

fn list(out: &mut impl Write, chats: &[(&Chat, Metadata)], tree: bool) -> Result<()> {
    if !tree {
        for (chat, data) in chats {
            writeln!(
                out,
                "{}\t{}\t{}\t{}",
                stamp(&data.updated),
                chat.source.id,
                data.cwd,
                data.title
            )?;
        }
        return Ok(());
    }
    let mut projects = HashSet::new();
    for (_, data) in chats {
        if !projects.insert(&data.cwd) {
            continue;
        }
        writeln!(out, "{}", data.cwd)?;
        for (chat, session) in chats.iter().filter(|(_, session)| session.cwd == data.cwd) {
            writeln!(
                out,
                "  {}  {}  {}",
                chat.source.id,
                stamp(&session.updated),
                session.title
            )?;
            for agent in agents(chat)? {
                writeln!(out, "    agent-{}", agent.id)?;
            }
        }
    }
    Ok(())
}

fn open(chat: &Chat, agent: Option<&str>) -> Result<Messages> {
    if let Some(agent) = agent {
        let prefix = agent.to_ascii_lowercase();
        let options = agents(chat)?;
        let source = select(
            &options,
            prefix.strip_prefix("agent-").unwrap_or(&prefix),
            "agent ID",
            |s| &s.id,
        )?;
        Messages::open(&source.path, true)
    } else {
        Messages::open(&chat.source.path, false)
    }
}

fn range(value: &str) -> Result<(usize, usize)> {
    let (a, b) = value.split_once('-').unwrap_or((value, value));
    let error = "expected --turns A-B or --turns A";
    let (a, b): (usize, usize) = (a.parse().context(error)?, b.parse().context(error)?);
    ensure!(a <= b, "{error}");
    Ok((a, b))
}

struct Page<'a, W> {
    out: &'a mut W,
    offset: usize,
    remaining: usize,
    position: usize,
}

impl<W: Write> Page<'_, W> {
    fn write(&mut self, message: Message) -> Result<bool> {
        let timestamp = if message.timestamp.is_empty() {
            String::new()
        } else {
            format!(" · {}", message.timestamp)
        };
        let block = format!(
            "## T{} {}{timestamp}\n\n{}\n\n",
            message.turn,
            message.role(),
            message.text
        );
        let start = self.offset.saturating_sub(self.position);
        self.position += block.len();
        if start >= block.len() {
            return Ok(true);
        }
        ensure!(
            block.is_char_boundary(start),
            "--offset splits a UTF-8 character"
        );
        let end = block.floor_char_boundary(start.saturating_add(self.remaining).min(block.len()));
        self.out.write_all(&block.as_bytes()[start..end])?;
        self.remaining -= end - start;
        if end < block.len() {
            eprintln!("Next page: --offset {}", self.position - block.len() + end);
        }
        Ok(end == block.len())
    }
}

fn read(
    out: &mut impl Write,
    messages: Messages,
    users: bool,
    turns: Option<&str>,
    tail: Option<usize>,
    offset: usize,
    max: usize,
) -> Result<()> {
    let (first, last) = turns.map(range).transpose()?.unwrap_or((0, usize::MAX));
    let mut page = Page {
        out,
        offset,
        remaining: max,
        position: 0,
    };
    let mut recent: VecDeque<Message> = VecDeque::new();
    for item in messages {
        let item = item?;
        if item.turn > last {
            break;
        }
        if item.turn < first || (users && !item.user) {
            continue;
        }
        if let Some(tail) = tail {
            let turn = item.turn;
            recent.push_back(item);
            while recent
                .front()
                .is_some_and(|first| turn - first.turn >= tail)
            {
                recent.pop_front();
            }
        } else if !page.write(item)? {
            return Ok(());
        }
    }
    for item in recent {
        if !page.write(item)? {
            break;
        }
    }
    Ok(())
}

fn grep(
    out: &mut impl Write,
    chats: &[(&Chat, Metadata)],
    query: &str,
    users: bool,
    include_agents: bool,
    limit: usize,
) -> Result<()> {
    let query = query.to_lowercase();
    let mut hits = 0;
    for (chat, _) in chats {
        let children = if include_agents {
            agents(chat)?
        } else {
            Vec::new()
        };
        for source in std::iter::once(&chat.source).chain(children.iter()) {
            let child = !std::ptr::eq(source, &chat.source);
            let name = if child {
                format!("agent-{}", source.id)
            } else {
                "session".into()
            };
            for item in Messages::open(&source.path, child)? {
                let item = item?;
                if users && !item.user {
                    continue;
                }
                let Some(index) = item.text.to_lowercase().find(&query) else {
                    continue;
                };
                let start = item
                    .text
                    .floor_char_boundary(index.saturating_sub(60).min(item.text.len()));
                let context = compact(&item.text[start..], 180);
                let ellipsis = if start > 0 { "…" } else { "" };
                writeln!(
                    out,
                    "{}\t{name}\tT{}\t{}\t{ellipsis}{context}",
                    chat.source.id,
                    item.turn,
                    item.role()
                )?;
                hits += 1;
                if hits == limit {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn stats(out: &mut impl Write, chat: &Chat, agent: Option<&str>) -> Result<()> {
    let metadata = sample(chat)?;
    let (mut turns, mut user, mut assistant, mut bytes) = (0, 0, 0, 0);
    let (mut first, mut last) = (String::new(), String::new());
    for item in open(chat, agent)? {
        let item = item?;
        turns = item.turn;
        if item.user {
            user += 1;
        } else {
            assistant += 1;
        }
        bytes += item.text.len();
        if first.is_empty() {
            first.clone_from(&item.timestamp);
        }
        if !item.timestamp.is_empty() {
            last = item.timestamp;
        }
    }
    writeln!(
        out,
        "Project: {}\nChat: {}\nTitle: {}",
        metadata.cwd, chat.source.id, metadata.title
    )?;
    if !metadata.branch.is_empty() {
        writeln!(out, "Branch: {}", metadata.branch)?;
    }
    if let Some(agent) = agent {
        let options = agents(chat)?;
        let prefix = agent.to_ascii_lowercase();
        let source = select(
            &options,
            prefix.strip_prefix("agent-").unwrap_or(&prefix),
            "agent ID",
            |s| &s.id,
        )?;
        writeln!(out, "Agent: {}", source.id)?;
    }
    writeln!(
        out,
        "Turns: {turns}\nMessages: {user} user, {assistant} assistant\nText bytes: {bytes}\nDate range: {first} .. {last}"
    )?;
    Ok(())
}

fn run() -> Result<()> {
    let Cli { home, command } = Cli::parse();
    let Some(command) = command else {
        Cli::command().print_help()?;
        return Ok(());
    };
    let home = home
        .or_else(|| env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
        .or_else(|| env::home_dir().map(|dir| dir.join(".claude")))
        .context("could not find the Claude config directory; set --home")?;
    let chats = discover(&home)?;
    let chat = |id: &str| select(&chats, id, "chat ID", |c| &c.source.id);
    let mut out = io::stdout().lock();
    match command {
        Command::List {
            project,
            search,
            tree,
        } => list(
            &mut out,
            &sampled(&chats, project.as_deref(), search.as_deref())?,
            tree,
        )?,
        Command::Read {
            id,
            agent,
            users,
            turns,
            tail,
            offset,
            max,
        } => read(
            &mut out,
            open(chat(&id)?, agent.as_deref())?,
            users,
            turns.as_deref(),
            tail,
            offset,
            max,
        )?,
        Command::Grep {
            text,
            id,
            project,
            users,
            agents,
            limit,
        } => {
            ensure!(!text.is_empty(), "expected nonempty search text");
            let selected = id.as_deref().map(chat).transpose()?;
            let candidates = if let Some(one) = selected {
                std::slice::from_ref(one)
            } else {
                &chats
            };
            grep(
                &mut out,
                &sampled(candidates, project.as_deref(), None)?,
                &text,
                users,
                agents,
                limit,
            )?;
        }
        Command::Stats { id, agent } => stats(&mut out, chat(&id)?, agent.as_deref())?,
        Command::Files { id } => {
            let chat = chat(&id)?;
            writeln!(out, "{}", chat.source.path.display())?;
            for agent in agents(chat)? {
                writeln!(out, "{}", agent.path.display())?;
            }
        }
        Command::Handoff {
            id,
            task,
            claude,
            accept_edits,
            if_open,
            wait_timeout,
        } => {
            let chat = chat(&id)?;
            session_guard::check(
                &chat.source.id,
                if_open,
                std::time::Duration::from_secs(wait_timeout),
            )?;
            let report = handoff::send(chat, &home, &task, claude, accept_edits)?;
            writeln!(out, "{report}")?;
            eprintln!("Reopen the chat in Claude Desktop to see the handoff reply.");
        }
        Command::Brief {
            id,
            agent,
            tail,
            model,
            endpoint,
        } => {
            let model = model
                .or_else(|| env::var("CLAUDE_CHATS_MODEL").ok())
                .unwrap_or_default();
            let output =
                brief::generate(open(chat(&id)?, agent.as_deref())?, &model, &endpoint, tail)?;
            writeln!(out, "{output}")?;
        }
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("claude-chats: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
