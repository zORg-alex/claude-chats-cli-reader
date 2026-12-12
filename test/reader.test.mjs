import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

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

  const requests = [];
  let local = true;
  let turn = 2;
  const server = createServer(async (req, res) => {
    let body = '';
    for await (const chunk of req) body += chunk;
    requests.push({ url: req.url, body: JSON.parse(body) });
    const result = req.url === '/api/show'
      ? { details: { parameter_size: '4B', quantization_level: 'Q4_K_M' }, remote_model: local ? '' : 'hosted' }
      : { message: { content: JSON.stringify({
        Decisions: [{ text: 'Keep the second decision.', turns: [turn] }],
        'Files mentioned': [], 'Unresolved issues': [], 'Next steps': [],
      }) } };
    res.setHeader('content-type', 'application/json');
    res.end(JSON.stringify(result));
  });
  t.after(() => server.close());
  await new Promise((resolve, reject) => server.listen(0, '127.0.0.1', resolve).once('error', reject));
  const endpoint = `http://127.0.0.1:${server.address().port}`;
  const runBrief = (url = endpoint, tail = ['--tail', '1']) => promisify(execFile)(process.execPath, [
    cli, '--home', home, 'brief', id, ...tail, '--model', 'test-model', '--endpoint', url,
  ]);
  const handoff = await runBrief();
  assert.match(handoff.stdout, /Keep the second decision\. \(T2\)/);
  assert.deepEqual(requests.map(call => call.url), ['/api/show', '/api/chat']);
  const input = requests[1].body.messages[1].content;
  assert.match(input, /Second decision/);
  assert.doesNotMatch(input, /First decision|hidden/);
  assert.match((await runBrief(endpoint, [])).stdout, /Based on T1–T2\./);

  await writeFile(main, JSON.stringify(row('user', 'x', 'Early ' + '😀'.repeat(5000) + ' Latest')));
  turn = 1;
  const bounded = await runBrief();
  assert.match(bounded.stdout, /size-limited excerpt/);
  const clipped = requests.at(-1).body.messages[1].content;
  assert.ok(Buffer.byteLength(clipped) <= 12000);
  assert.match(clipped, /Latest/);
  assert.doesNotMatch(clipped, /Early|\uFFFD/);

  turn = 99;
  await assert.rejects(runBrief(), /invalid turn citations/);
  local = false;
  const before = requests.length;
  await assert.rejects(runBrief(), /local weights/);
  assert.deepEqual(requests.slice(before).map(call => call.url), ['/api/show']);
  await assert.rejects(runBrief('https://example.com'), /loopback HTTP origin/);
});
