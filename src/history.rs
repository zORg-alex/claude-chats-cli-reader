use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, DirEntry, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const SAMPLE: usize = 128 * 1024;

pub struct Source {
    pub id: String,
    pub path: PathBuf,
}

pub struct Chat {
    pub source: Source,
    pub folder: PathBuf,
    pub project: String,
}

pub struct Metadata {
    pub cwd: String,
    pub title: String,
    pub branch: String,
    pub updated: String,
}

pub struct Message {
    pub turn: usize,
    pub user: bool,
    pub timestamp: String,
    pub text: String,
}

impl Message {
    pub fn role(&self) -> &'static str {
        if self.user { "User" } else { "Assistant" }
    }
}

fn entries(path: &Path) -> io::Result<Vec<DirEntry>> {
    match fs::read_dir(path) {
        Ok(items) => items.collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, ch)| {
            if [8, 13, 18, 23].contains(&index) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
}

pub fn discover(home: &Path) -> Result<Vec<Chat>> {
    let mut chats = Vec::new();
    for folder in entries(&home.join("projects"))? {
        if !folder.file_type()?.is_dir() {
            continue;
        }
        let project = folder.file_name().to_string_lossy().into_owned();
        let folder = folder.path();
        for file in entries(&folder)? {
            let name = file.file_name();
            if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".jsonl"))
                && uuid(id)
                && file.file_type()?.is_file()
            {
                chats.push(Chat {
                    source: Source {
                        id: id.into(),
                        path: file.path(),
                    },
                    folder: folder.clone(),
                    project: project.clone(),
                });
            }
        }
    }
    Ok(chats)
}

pub fn agents(chat: &Chat) -> Result<Vec<Source>> {
    let mut sources = Vec::new();
    for file in entries(&chat.folder.join(&chat.source.id).join("subagents"))? {
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        if let Some(id) = name
            .strip_prefix("agent-")
            .and_then(|name| name.strip_suffix(".jsonl"))
            && file.file_type()?.is_file()
        {
            sources.push(Source {
                id: id.into(),
                path: file.path(),
            });
        }
    }
    sources.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(sources)
}

pub fn select<'a, T>(
    items: &'a [T],
    id: &str,
    label: &str,
    identifier: impl Fn(&T) -> &str,
) -> Result<&'a T> {
    let prefix = id.to_ascii_lowercase();
    let mut matches = items
        .iter()
        .filter(|item| identifier(item).to_ascii_lowercase().starts_with(&prefix));
    let Some(item) = matches.next() else {
        bail!("unknown {label}: {id}")
    };
    if matches.next().is_some() {
        bail!("ambiguous {label}: {id}");
    }
    Ok(item)
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn dialogue(row: &Value) -> Option<String> {
    let kind = field(row, "type");
    if !matches!(kind, "user" | "assistant")
        || ["isMeta", "isCompactSummary", "isVisibleInTranscriptOnly"]
            .iter()
            .any(|key| row[*key].as_bool() == Some(true))
        || row.get("toolUseResult").is_some()
        || !field(row, "sourceToolAssistantUUID").is_empty()
    {
        return None;
    }
    let content = &row["message"]["content"];
    let text = if let Some(text) = content.as_str() {
        text.trim().to_owned()
    } else {
        content
            .as_array()?
            .iter()
            .filter(|block| field(block, "type") == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    };
    if text.is_empty()
        || (kind == "user"
            && [
                "<local-command-",
                "<command-name>",
                "<command-message>",
                "<command-args>",
                "[Request interrupted by user",
            ]
            .iter()
            .any(|prefix| text.starts_with(prefix)))
    {
        return None;
    }
    Some(text)
}

pub fn compact(text: &str, max: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

pub fn sample(chat: &Chat) -> Result<Metadata> {
    let mut file = File::open(&chat.source.path)?;
    let info = file.metadata()?;
    let mut head = Vec::new();
    Read::by_ref(&mut file)
        .take(SAMPLE as u64)
        .read_to_end(&mut head)?;
    let mut tail = Vec::new();
    if info.len() > SAMPLE as u64 {
        head.truncate(head.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1));
        let size = (info.len() - SAMPLE as u64).min(SAMPLE as u64);
        file.seek(SeekFrom::Start(info.len() - size))?;
        file.take(size).read_to_end(&mut tail)?;
    }
    let lines = head
        .split(|b| *b == b'\n')
        .chain(tail.split(|b| *b == b'\n').skip(1));
    let (mut cwd, mut title, mut prompt, mut branch, mut updated) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    );
    for row in lines.filter_map(|line| serde_json::from_slice::<Value>(line).ok()) {
        if !field(&row, "relocatedCwd").is_empty() {
            cwd = field(&row, "relocatedCwd").into();
        } else if cwd.is_empty() {
            cwd = field(&row, "cwd").into();
        }
        let time = field(&row, "timestamp");
        if time > updated.as_str() {
            updated = time.into();
        }
        if !field(&row, "gitBranch").is_empty() {
            branch = field(&row, "gitBranch").into();
        }
        if matches!(field(&row, "type"), "custom-title" | "ai-title")
            && let Some(value) = row["customTitle"].as_str().or(row["aiTitle"].as_str())
        {
            title = value.into();
        }
        if prompt.is_empty() && field(&row, "type") == "user" && row["isSidechain"] != true {
            prompt = dialogue(&row).unwrap_or_default();
        }
    }
    if cwd.is_empty() {
        cwd = chat.project.clone();
    }
    if updated.is_empty() {
        updated = DateTime::<Utc>::from(info.modified()?).to_rfc3339();
    }
    let title = [title.as_str(), prompt.as_str(), "(untitled)"]
        .into_iter()
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    Ok(Metadata {
        cwd,
        title: compact(title, 100),
        branch,
        updated,
    })
}

pub struct Messages {
    reader: BufReader<File>,
    line: Vec<u8>,
    seen: HashSet<String>,
    turn: usize,
    subagent: bool,
}

impl Messages {
    pub fn open(path: &Path, subagent: bool) -> Result<Self> {
        Ok(Self {
            reader: BufReader::with_capacity(64 * 1024, File::open(path)?),
            line: Vec::new(),
            seen: HashSet::new(),
            turn: 0,
            subagent,
        })
    }
}

impl Iterator for Messages {
    type Item = Result<Message>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            self.line.clear();
            match self.reader.read_until(b'\n', &mut self.line) {
                Ok(0) => return None,
                Err(error) => return Some(Err(error.into())),
                Ok(_) => {}
            }
            // Claude writes these large model request records with the type first.
            if self.line.starts_with(br#"{"type":"api-request"#) {
                continue;
            }
            let Ok(row) = serde_json::from_slice::<Value>(&self.line) else {
                continue;
            };
            if !self.subagent && row["isSidechain"] == true {
                continue;
            }
            let Some(text) = dialogue(&row) else {
                continue;
            };
            let id = field(&row, "uuid");
            if !id.is_empty() && !self.seen.insert(id.into()) {
                continue;
            }
            let user = field(&row, "type") == "user";
            self.turn += usize::from(user);
            return Some(Ok(Message {
                turn: self.turn,
                user,
                timestamp: field(&row, "timestamp").into(),
                text,
            }));
        }
    }
}
