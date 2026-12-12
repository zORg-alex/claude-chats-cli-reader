import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const cli = fileURLToPath(new URL('../claude-chats.mjs', import.meta.url));

test('discovers and reads project chats and their child transcripts', async (t) => {
  const home = await mkdtemp(path.join(tmpdir(), 'claude-chats-test-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const id = '11111111-2222-4333-8444-555555555555';
  const cwd = 'C:\\Projects\\A project';
  const project = path.join(home, 'projects', 'C--Projects-A-project');
  const descendants = path.join(project, id, 'subagents');
  await mkdir(descendants, { recursive: true });
  const main = path.join(project, id + '.jsonl');
  const child = path.join(descendants, 'agent-worker.jsonl');
  const row = (type, uuid, content, metadata = {}) => ({ type, uuid, message: { content }, cwd, ...metadata });
  const first = row('user', 'a', 'First decision');
  const rows = [
    { type: 'custom-title', customTitle: 'Working on a prototype' },
    first, first,
    row('assistant', 'b', [{ type: 'thinking', thinking: 'hidden reasoning' }, { type: 'text', text: 'Keep 😀 in UTF-8' }]),
    row('user', 'c', [{ type: 'tool_result', content: 'hidden result' }]),
    row('user', 'd', 'hidden summary', { isCompactSummary: true }),
    row('assistant', 'e', 'hidden sidechain', { isSidechain: true }),
    row('user', 'f', 'Second decision'),
    row('assistant', 'g', 'Final reply'),
  ];
  await writeFile(main, rows.map(item => JSON.stringify(item)).join('\r\n') + '\r\n{"truncated"');
  await writeFile(child, JSON.stringify(row('assistant', 'h', 'Worker decision', { isSidechain: true })));

  function run(...args) {
    const result = spawnSync(process.execPath, [cli, '--home', home, ...args], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return result;
  }

  assert.match(run('list', '--tree', '--project', 'a PROJECT', '--search', 'prototype').stdout, /agent-worker/);
  assert.equal(run('list', '--project', 'absent').stdout, '');
  assert.deepEqual(run('files', id).stdout.trim().split(/\r?\n/), [main, child]);
  assert.match(run('stats', '1111').stdout, /Messages: 2 user, 2 assistant/);
  const all = run('read', id).stdout;
  assert.doesNotMatch(all, /hidden/);
  assert.match(run('read', id, '--turns', '1').stdout, /First decision/);
  assert.doesNotMatch(run('read', id, '--tail', '1').stdout, /First decision/);
  assert.doesNotMatch(run('read', id, '--users').stdout, /Final reply/);
  assert.match(run('read', id, '--agent', 'agent-worker').stdout, /Worker decision/);
  assert.match(run('grep', 'decision', '--agents').stdout, /Worker decision/);
  const emojiByte = Buffer.byteLength(all.slice(0, all.indexOf('😀')));
  const page = run('read', id, '--max', String(emojiByte + 2));
  assert.match(page.stderr, new RegExp(`--offset ${emojiByte}\\b`));
  assert.equal(page.stdout + run('read', id, '--offset', String(emojiByte)).stdout, all);
});
