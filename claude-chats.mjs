#!/usr/bin/env node
import { createReadStream } from 'node:fs';
import { open, readdir } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { parseArgs } from 'node:util';
import { brief } from './brief.mjs';

const usage = `claude-chats [--home DIR] <command> [options]
  list [--project TEXT] [--search TEXT] [--tree]
  read <chatId> [--agent ID] [--users] [--turns A-B | --tail N] [--offset N] [--max N]
  brief <chatId> [--agent ID] [--tail N] [--model NAME] [--endpoint URL]
  grep <text> [--id chatId] [--project TEXT] [--users] [--agents] [--limit N]
  stats <chatId> [--agent ID]
  files <chatId>`;

const optionTypes = {
  home: 'string', project: 'string', search: 'string', tree: 'boolean',
  agent: 'string', users: 'boolean', turns: 'string', tail: 'string',
  offset: 'string', max: 'string', id: 'string', agents: 'boolean', limit: 'string',
  help: 'boolean', version: 'boolean',
  model: 'string', endpoint: 'string',
};
const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i;
const SAMPLE = 128 * 1024;
const fold = (value) => value.toLowerCase();
const includes = (value, query) => fold(value).includes(fold(query ?? ''));
const compact = (value, limit = 100) => value.replace(/\s+/gu, ' ').trim().slice(0, limit);
const stamp = (value) => value ? value.replace('T', ' ').slice(0, 16) + 'Z' : '';

async function dirs(directory) {
  try {
    return await readdir(directory, { withFileTypes: true });
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
    return [];
  }
}

async function discover(home) {
  const projects = path.join(home, 'projects');
  const groups = await Promise.all((await dirs(projects)).filter(entry => entry.isDirectory()).map(async entry => {
    const folder = path.join(projects, entry.name);
    const entries = await dirs(folder);
    const ids = new Set(entries.filter(file => file.isFile() && file.name.endsWith('.jsonl'))
      .map(file => file.name.slice(0, -6)).filter(id => UUID.test(id)));
    return Array.from(ids, id => ({ id, folder, project: entry.name, file: path.join(folder, id + '.jsonl') }));
  }));
  return groups.flat();
}

async function agents(chat) {
  const folder = path.join(chat.folder, chat.id, 'subagents');
  return (await dirs(folder)).filter(entry => entry.isFile() && /^agent-.*\.jsonl$/i.test(entry.name))
    .map(entry => ({ id: entry.name.slice(6, -6), file: path.join(folder, entry.name) }))
    .sort((a, b) => a.id.localeCompare(b.id));
}

function parse(line) {
  try { return JSON.parse(line); } catch { return undefined; }
}

function dialogue(row) {
  if (!row || row.isMeta || row.isCompactSummary || row.isVisibleInTranscriptOnly ||
      row.toolUseResult !== undefined || row.sourceToolAssistantUUID ||
      (row.type !== 'user' && row.type !== 'assistant')) return '';
  const content = row.message?.content;
  const message = (typeof content === 'string' ? content :
    Array.isArray(content) ? content.filter(block => block?.type === 'text' && typeof block.text === 'string')
      .map(block => block.text).join('\n') : '').trim();
  return row.type === 'user' && /^(?:<local-command-|<command-(?:name|message|args)>|\[Request interrupted by user)/.test(message)
    ? '' : message;
}

async function sample(chat) {
  const handle = await open(chat.file, 'r');
  try {
    const info = await handle.stat();
    const first = Buffer.alloc(Math.min(info.size, SAMPLE));
    const start = await handle.read(first, 0, first.length, 0);
    const lines = first.subarray(0, start.bytesRead).toString('utf8').split('\n');
    if (info.size > SAMPLE) {
      lines.pop();
      const last = Buffer.alloc(Math.min(SAMPLE, info.size - SAMPLE));
      const end = await handle.read(last, 0, last.length, info.size - last.length);
      lines.push(...last.subarray(0, end.bytesRead).toString('utf8').split('\n').slice(1));
    }
    let cwd = '';
    let title = '';
    let prompt = '';
    let branch = '';
    let updated = '';
    for (const line of lines) {
      const row = parse(line);
      if (!row) continue;
      cwd = row.relocatedCwd || cwd || row.cwd || '';
      branch = row.gitBranch || branch;
      updated = row.timestamp > updated ? row.timestamp : updated;
      if (row.type === 'custom-title' || row.type === 'ai-title') title = row.customTitle ?? row.aiTitle ?? title;
      if (row.type === 'user' && !row.isSidechain && !prompt) prompt = dialogue(row);
    }
    return { ...chat, cwd: cwd || chat.project, branch, title: compact(title || prompt || '(untitled)'),
      updated: updated || info.mtime.toISOString() };
  } finally {
    await handle.close();
  }
}

async function* messages(file, subagent = false) {
  const input = createReadStream(file, { encoding: 'utf8' });
  const lines = readline.createInterface({ input, crlfDelay: Infinity });
  const seen = new Set();
  let turn = 0;
  try {
    for await (const line of lines) {
      // Avoid parsing request records with large embedded model payloads on text-only reads.
      if (/^\s*\{\s*"type"\s*:\s*"api-request(?:-[^"]+)?"/.test(line) ||
          !/"type"\s*:\s*"(?:user|assistant)"/.test(line)) continue;
      const row = parse(line);
      if (!subagent && row?.isSidechain) continue;
      const message = dialogue(row);
      if (!message || (row.uuid && seen.has(row.uuid))) continue;
      if (row.uuid) seen.add(row.uuid);
      if (row.type === 'user') turn++;
      yield { message, turn, role: row.type === 'user' ? 'User' : 'Assistant', timestamp: row.timestamp };
    }
  } finally {
    lines.close();
    input.destroy();
  }
}

function number(value, fallback, min) {
  if (value === undefined) return fallback;
  if (!/^\d+$/.test(value) || !Number.isSafeInteger(Number(value)) || Number(value) < min) {
    throw new Error(`expected an integer ≥ ${min}, got ${value}`);
  }
  return Number(value);
}

function select(chats, id, label) {
  const matches = chats.filter(chat => fold(chat.id).startsWith(fold(id)));
  if (matches.length !== 1) throw new Error(`${matches.length ? 'ambiguous' : 'unknown'} ${label}: ${id}`);
  return matches[0];
}

async function* selectedMessages(file, opts, subagent) {
  if (opts.turns && opts.tail) throw new Error('choose --turns or --tail');
  const range = opts.turns?.match(/^(\d+)(?:-(\d+))?$/);
  if (opts.turns && (!range || Number(range[1]) > Number(range[2] ?? range[1]))) {
    throw new Error('expected --turns A-B or --turns A');
  }
  const tail = number(opts.tail, 0, 1);
  const recent = new Map();
  for await (const item of messages(file, subagent)) {
    if (range && item.turn > Number(range[2] ?? range[1])) break;
    if (range && item.turn < Number(range[1])) continue;
    if (opts.users && item.role !== 'User') continue;
    if (!tail) {
      yield item;
      continue;
    }
    if (!recent.has(item.turn)) recent.set(item.turn, []);
    recent.get(item.turn).push(item);
    while (recent.size && recent.keys().next().value <= item.turn - tail) {
      recent.delete(recent.keys().next().value);
    }
  }
  for (const items of recent.values()) yield* items;
}

async function read(file, opts, subagent) {
  const offset = number(opts.offset, 0, 0);
  const max = number(opts.max, 60000, 4);
  let position = 0;
  let written = 0;
  for await (const item of selectedMessages(file, opts, subagent)) {
    const block = Buffer.from(`## T${item.turn} ${item.role}${item.timestamp ? ' · ' + item.timestamp : ''}\n\n${item.message}\n\n`);
    const start = Math.max(0, offset - position);
    position += block.length;
    if (start >= block.length) continue;
    if ((block[start] & 0xc0) === 0x80) throw new Error('--offset splits a UTF-8 character');
    let end = Math.min(block.length, start + max - written);
    while (end > start && end < block.length && (block[end] & 0xc0) === 0x80) end--;
    process.stdout.write(block.subarray(start, end));
    written += end - start;
    if (end < block.length) {
      console.error(`Next page: --offset ${offset + written}`);
      break;
    }
  }
}

async function list(chats, opts) {
  if (!opts.tree) {
    for (const chat of chats) console.log([stamp(chat.updated), chat.id, chat.cwd, chat.title].join('\t'));
    return;
  }
  const groups = new Map();
  for (const chat of chats) {
    if (!groups.has(chat.cwd)) groups.set(chat.cwd, []);
    groups.get(chat.cwd).push(chat);
  }
  for (const [cwd, sessions] of groups) {
    console.log(cwd);
    for (const chat of sessions) {
      console.log(`  ${chat.id}  ${stamp(chat.updated)}  ${chat.title}`);
      for (const agent of await agents(chat)) console.log(`    agent-${agent.id}`);
    }
  }
}

async function grep(chats, query, opts) {
  const limit = number(opts.limit, 50, 1);
  let hits = 0;
  for (const chat of chats) {
    const sources = [{ file: chat.file }, ...(opts.agents ? await agents(chat) : [])];
    for (const source of sources) {
      for await (const item of messages(source.file, Boolean(source.id))) {
        if (opts.users && item.role !== 'User') continue;
        const index = fold(item.message).indexOf(fold(query));
        if (index < 0) continue;
        const start = Math.max(0, index - 60);
        console.log([chat.id, source.id ? 'agent-' + source.id : 'session', 'T' + item.turn,
          item.role, (start ? '…' : '') + compact(item.message.slice(start), 180)].join('\t'));
        if (++hits >= limit) return;
      }
    }
  }
}

async function main() {
  const { values: opts, positionals: [command, arg, ...extra] } = parseArgs({
    allowPositionals: true, options: Object.fromEntries(Object.entries(optionTypes).map(([key, type]) => [key, { type }])),
  });
  if (opts.version) return console.log('claude-chats 0.2.0');
  if (!command || opts.help || command === 'help') return console.log(usage);
  const flags = {
    list: ['project', 'search', 'tree'], grep: ['id', 'project', 'users', 'agents', 'limit'],
    read: ['agent', 'users', 'turns', 'tail', 'offset', 'max'], stats: ['agent'], files: [],
    brief: ['agent', 'tail', 'model', 'endpoint'],
  };
  if (!Object.hasOwn(flags, command)) throw new Error(`unknown command: ${command}`);
  if (extra.length || (command === 'list' ? arg !== undefined : !arg)) throw new Error(usage);
  for (const flag of Object.keys(opts)) {
    if (flag !== 'home' && !flags[command].includes(flag)) throw new Error(`--${flag} is invalid for ${command}`);
  }
  const home = opts.home ?? process.env.CLAUDE_CONFIG_DIR ?? path.join(homedir(), '.claude');
  let chats = await discover(home);
  if (command === 'list' || command === 'grep') {
    if (opts.id) chats = [select(chats, opts.id, 'chat ID')];
    chats = (await Promise.all(chats.map(sample))).filter(chat =>
      (includes(chat.cwd, opts.project) || includes(chat.project, opts.project)) && includes(chat.title, opts.search))
      .sort((a, b) => b.updated.localeCompare(a.updated) || a.id.localeCompare(b.id));
    if (command === 'list') return list(chats, opts);
    return grep(chats, arg, opts);
  }
  const chat = select(chats, arg, 'chat ID');
  if (command === 'files') {
    console.log(chat.file);
    for (const agent of await agents(chat)) console.log(agent.file);
    return;
  }
  const source = opts.agent ? select(await agents(chat), opts.agent.replace(/^agent-/i, ''), 'agent ID') : chat;
  if (command === 'read') return read(source.file, opts, Boolean(opts.agent));
  if (command === 'brief') {
    return console.log(await brief(messages(source.file, Boolean(opts.agent)), {
      model: opts.model ?? process.env.CLAUDE_CHATS_MODEL,
      endpoint: opts.endpoint ?? 'http://127.0.0.1:11434',
      tail: number(opts.tail, 12, 1),
    }));
  }
  const metadata = await sample(chat);
  let turns = 0, user = 0, assistant = 0, bytes = 0, first = '', last = '';
  for await (const item of messages(source.file, Boolean(opts.agent))) {
    turns = item.turn;
    if (item.role === 'User') user++;
    else assistant++;
    bytes += Buffer.byteLength(item.message);
    first ||= item.timestamp ?? '';
    last = item.timestamp ?? last;
  }
  console.log(`Project: ${metadata.cwd}\nChat: ${chat.id}\nTitle: ${metadata.title}`);
  if (metadata.branch) console.log(`Branch: ${metadata.branch}`);
  if (opts.agent) console.log(`Agent: ${source.id}`);
  console.log(`Turns: ${turns}\nMessages: ${user} user, ${assistant} assistant\nText bytes: ${bytes}\nDate range: ${first} .. ${last}`);
}

main().catch(error => {
  console.error(`claude-chats: ${error.message}`);
  process.exitCode = 1;
});
