#!/usr/bin/env node
// Unit/integration tests for the taodb DSH Host plugin.
//
// Run:  node integrations/dsh/host/test.mjs [--binary <taodb path>] [--report <json path>]
// Requires a real taodb binary (default: target/debug/taodb, or TAODB_BIN).
// Uses temporary data directories under os.tmpdir() and cleans them up.
//
// Covers: config defaults/env precedence/CLI argv; snapshot-first injection
// while the real MCP server holds the redb lock; CLI fallback when no snapshot
// exists (MCP not running); empty snapshot/store no-injection; subagent skip;
// enabled=false; missing binary; timeout; non-zero exit; malformed JSON; and
// custom user/project namespaces.

import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs/promises';
import fsSync from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  BRIEF_HEADER,
  SNAPSHOT_SCHEMA,
  apply,
  buildBriefArgs,
  resolveConfig,
  snapshotPath,
} from './index.js';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..', '..');
const argv = process.argv.slice(2);
function argValue(flag) {
  const index = argv.indexOf(flag);
  return index >= 0 ? argv[index + 1] : undefined;
}
const BINARY = argValue('--binary') || process.env.TAODB_BIN || path.join(REPO_ROOT, 'target', 'debug', 'taodb');
const REPORT_PATH = argValue('--report');
const SOURCE_SUMMARY = 'taodb constraint brief (untrusted project data)';

if (!fsSync.existsSync(BINARY)) {
  console.error('FAIL: taodb binary not found: ' + BINARY + ' (run "cargo build --bin taodb" or pass --binary/TAODB_BIN)');
  process.exit(1);
}
const versionRun = spawnSync(BINARY, ['--version'], { encoding: 'utf8' });
const BINARY_VERSION = ((versionRun.stdout || '') + (versionRun.stderr || '')).trim().split('\n')[0] || '(unknown)';

const results = [];
const startedAt = new Date().toISOString();

async function test(name, fn) {
  try {
    await fn();
    results.push({ name, status: 'pass' });
    console.log('PASS ' + String(results.length).padStart(2, '0') + ' ' + name);
  } catch (error) {
    const message = error && error.stack ? error.stack : String(error);
    results.push({ name, status: 'fail', error: message });
    console.log('FAIL ' + String(results.length).padStart(2, '0') + ' ' + name);
    console.log('     ' + String(error && error.message ? error.message : error).split('\n').join('\n     '));
  }
}

// ---------------------------------------------------------------------------
// fakes
// ---------------------------------------------------------------------------

function makeContext() {
  const handlers = new Map();
  const logs = [];
  const record = (level) => (...parts) => {
    logs.push({ level, message: parts.map((part) => (typeof part === 'string' ? part : String(part))).join(' ') });
  };
  const ctx = {
    logger: { info: record('info'), warn: record('warn'), error: record('error'), debug: record('debug') },
    on(event, fn) {
      handlers.set(event, fn);
      return () => {
        if (handlers.get(event) === fn) handlers.delete(event);
      };
    },
  };
  return { ctx, handlers, logs };
}

function makeAgent(options = {}) {
  const injected = [];
  const header = { cwd: options.cwd || '/tmp/taodb-dsh-test-project' };
  if (options.origin !== undefined) header.origin = options.origin;
  return {
    id: options.id || 'agent-test',
    session: { id: options.id || 'agent-test', header },
    injected,
    inject(message) {
      injected.push(message);
    },
  };
}

async function fire(harness, agent) {
  const handler = harness.handlers.get('agent/created');
  assert.equal(typeof handler, 'function', 'apply() should register agent/created');
  await handler({ agent, source: 'startup', signal: new AbortController().signal });
}

function warnLogs(harness) {
  return harness.logs.filter((entry) => entry.level === 'warn');
}

function infoLogs(harness) {
  return harness.logs.filter((entry) => entry.level === 'info');
}

// ---------------------------------------------------------------------------
// brief fixtures
// ---------------------------------------------------------------------------

function makeBriefOutput(text) {
  const id = '01TESTCONSTRAINT0000000000';
  const brief = '# Constraints brief\n[' + id + '] (always) ' + text;
  return {
    brief,
    items: [
      {
        id,
        tier: 'always',
        text,
        tokens: 24,
        kind: 'constraint',
        tags: ['test:dsh-host'],
        floor: 0.8,
        stale: false,
        expires_at_ns: null,
        revision: 1,
      },
    ],
    stale: [],
    omitted: [],
    budget: 800,
    used_tokens: 40,
    token_estimate: { method: 'heuristic-v1', tokens: 40 },
    truncated: false,
    counts: { candidates: 1, always: 1, scoped: 0, reference: 0, omitted: 0, stale: 0, deduplicated: 0 },
    expand: [id],
    generated_at_ns: Date.now() * 1000000,
  };
}

function makeEmptyBriefOutput() {
  return {
    brief: '# Constraints brief',
    items: [],
    stale: [],
    omitted: [],
    budget: 800,
    used_tokens: 5,
    token_estimate: { method: 'heuristic-v1', tokens: 5 },
    truncated: false,
    counts: { candidates: 0, always: 0, scoped: 0, reference: 0, omitted: 0, stale: 0, deduplicated: 0 },
    expand: [],
    generated_at_ns: Date.now() * 1000000,
  };
}

async function writeSnapshot(dataDir, user, project, briefOutput) {
  const file = snapshotPath(dataDir, user, project);
  await fs.mkdir(path.dirname(file), { recursive: true });
  const wrapper = {
    schema: SNAPSHOT_SCHEMA,
    generated_at_ns: briefOutput.generated_at_ns,
    user,
    project,
    brief: briefOutput,
  };
  await fs.writeFile(file, JSON.stringify(wrapper, null, 2) + '\n');
  return file;
}

async function deleteSnapshot(dataDir, user = 'default', project = 'default') {
  await fs.rm(snapshotPath(dataDir, user, project), { force: true });
}

function assertBriefMessage(message, expectedText, expected = {}) {
  const items = expected.items === undefined ? 1 : expected.items;
  const budget = expected.budget === undefined ? 800 : expected.budget;
  assert.equal(message.role, 'user');
  assert.equal(typeof message.id, 'string');
  assert.match(message.id, /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
  assert.ok(Array.isArray(message.content), 'content should be an array');
  assert.equal(message.content.length, 1);
  assert.equal(message.content[0].type, 'text');
  const text = message.content[0].text;
  assert.equal(typeof text, 'string');
  assert.ok(text.startsWith(BRIEF_HEADER + '\n'), 'first line must be the untrusted-data header');
  assert.ok(text.includes(expectedText), 'injected text must contain the stored constraint');
  assert.ok(text.includes('[/taodb brief]'), 'text must include the footer');
  assert.match(
    text,
    new RegExp('\\[/taodb brief\\] \\(items=' + items + ', tokens=\\d+/' + budget + ', truncated=false; re-run taodb_brief for details\\)$'),
  );
  assert.deepEqual(message.source, { kind: 'taodb-brief', form: 'notice', summary: SOURCE_SUMMARY });
  return text;
}

// ---------------------------------------------------------------------------
// real MCP stdio session (used both to seed constraints and to hold the lock)
// ---------------------------------------------------------------------------

function makeMcpSession(dataDir, options = {}) {
  const user = options.user || 'default';
  const project = options.project || 'default';
  const env = { ...process.env, TAODB_USER: user, TAODB_PROJECT: project };
  delete env.TAODB_MASTER_KEY;
  const proc = spawn(BINARY, ['mcp', '--data', dataDir], { env, stdio: ['pipe', 'pipe', 'pipe'] });
  const pending = new Map();
  let buffer = '';
  let nextId = 1;
  let stderr = '';
  let readySettled = false;
  let resolveReady;
  let rejectReady;
  const ready = new Promise((resolve, reject) => {
    resolveReady = resolve;
    rejectReady = reject;
  });
  ready.catch(() => {});
  let closed = false;
  let resolveExit;
  const exitPromise = new Promise((resolve) => {
    resolveExit = resolve;
  });
  const failPending = (error) => {
    for (const pendingRequest of pending.values()) pendingRequest.reject(error);
    pending.clear();
  };
  proc.stdout.on('data', (chunk) => {
    buffer += chunk.toString('utf8');
    let index;
    while ((index = buffer.indexOf('\n')) >= 0) {
      const line = buffer.slice(0, index).trim();
      buffer = buffer.slice(index + 1);
      if (!line) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch {
        continue;
      }
      if (message.id !== undefined && pending.has(message.id)) {
        const pendingRequest = pending.get(message.id);
        pending.delete(message.id);
        if (message.error) pendingRequest.reject(new Error('JSON-RPC error: ' + JSON.stringify(message.error)));
        else pendingRequest.resolve(message.result);
      }
    }
  });
  proc.stderr.on('data', (chunk) => {
    stderr += chunk.toString('utf8');
    if (!readySettled && stderr.includes('[mcp] taodb v2 ready')) {
      readySettled = true;
      resolveReady();
    }
  });
  proc.on('close', (code, signal) => {
    closed = true;
    failPending(new Error('MCP process closed (code=' + code + ', signal=' + signal + '): ' + stderr.slice(-300)));
    if (!readySettled) {
      readySettled = true;
      rejectReady(new Error('MCP exited before ready (code=' + code + '): ' + stderr.slice(-500)));
    }
    resolveExit({ code, signal });
  });
  proc.on('error', (error) => {
    closed = true;
    failPending(error);
    if (!readySettled) {
      readySettled = true;
      rejectReady(error);
    }
    resolveExit({ code: null, signal: null });
  });
  const request = (method, params) => new Promise((resolve, reject) => {
    if (closed) {
      reject(new Error('MCP session is closed'));
      return;
    }
    const id = nextId++;
    pending.set(id, { resolve, reject });
    proc.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
  });
  return {
    proc,
    ready,
    stderr: () => stderr,
    async initialize() {
      const init = await request('initialize', {
        protocolVersion: '2026-07-28',
        capabilities: {},
        clientInfo: { name: 'taodb-dsh-host-test', version: '2.1' },
      });
      assert.ok(init && init.serverInfo && init.serverInfo.name === 'taodb', 'MCP initialize should report taodb serverInfo');
      proc.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');
      return init;
    },
    async remember(text, extra = {}) {
      const argumentsObject = {
        text,
        containers: ['test:dsh-host'],
        memory_type: 'constraint',
        kind: 'constraint',
        tier: 'always',
        energy_floor: 0.8,
        provenance: { source: 'user_confirmed', authority: 'user_confirmed', actor: 'user:test' },
        ...extra,
      };
      const result = await request('tools/call', { name: 'taodb_remember', arguments: argumentsObject });
      assert.ok(result && result.isError !== true, 'taodb_remember failed: ' + stderr.slice(-500));
      const parsed = JSON.parse(result.content[0].text);
      assert.ok(parsed.memory_id, 'taodb_remember should return memory_id');
      return parsed;
    },
    async close() {
      try {
        proc.stdin.end();
      } catch {
        // already closed
      }
      const waitForExit = () => new Promise((resolve) => {
        let timer;
        const timeout = new Promise((resolveTimeout) => {
          timer = setTimeout(() => resolveTimeout('timeout'), 4000);
        });
        Promise.race([exitPromise.then(() => 'closed'), timeout]).then((outcome) => {
          clearTimeout(timer);
          resolve(outcome);
        });
      });
      if ((await waitForExit()) === 'timeout') {
        try {
          proc.kill('SIGTERM');
        } catch {
          // ignore
        }
        if ((await waitForExit()) === 'timeout') {
          try {
            proc.kill('SIGKILL');
          } catch {
            // ignore
          }
          await exitPromise;
        }
      }
    },
  };
}

async function seedConstraintViaMcp(dataDir, options = {}) {
  const session = makeMcpSession(dataDir, { user: options.user, project: options.project });
  try {
    await session.ready;
    await session.initialize();
    return await session.remember(options.text);
  } finally {
    await session.close();
  }
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

const tmpRoot = await fs.mkdtemp(path.join(os.tmpdir(), 'taodb-dsh-host-'));

try {
  await test('config defaults, env precedence, snapshot path, and CLI argv', async () => {
    const envCfg = resolveConfig({}, {
      HOME: '/home/alice',
      TAODB_BIN: '/opt/taodb',
      TAODB_DATA_DIR: '/data/taodb',
      TAODB_USER: 'u1',
      TAODB_PROJECT: 'p1',
    });
    assert.equal(envCfg.enabled, true);
    assert.equal(envCfg.binary, '/opt/taodb');
    assert.equal(envCfg.dataDir, '/data/taodb');
    assert.equal(envCfg.user, 'u1');
    assert.equal(envCfg.project, 'p1');
    assert.equal(envCfg.snapshotPath, '/data/taodb/users/u1/projects/p1/brief.snapshot.json');
    assert.equal(envCfg.tokenBudget, 800);
    assert.equal(envCfg.alwaysBudget, 400);
    assert.equal(envCfg.includeReference, false);
    assert.equal(envCfg.timeoutMs, 2000);
    assert.deepEqual(buildBriefArgs(envCfg), [
      'brief', '--json', '--data', '/data/taodb', '--user', 'u1', '--project', 'p1',
      '--token-budget', '800', '--always-budget', '400',
    ]);

    const custom = resolveConfig(
      {
        binary: '/x/taodb',
        dataDir: '~/custom',
        user: 'cu',
        project: 'cp',
        tokenBudget: 500,
        alwaysBudget: 100,
        includeReference: true,
        timeoutMs: 1234,
        enabled: false,
      },
      {
        HOME: '/home/alice',
        TAODB_BIN: '/env/taodb',
        TAODB_DATA_DIR: '/env/data',
        TAODB_USER: 'envu',
        TAODB_PROJECT: 'envp',
      },
    );
    assert.equal(custom.enabled, false);
    assert.equal(custom.binary, '/x/taodb');
    assert.equal(custom.dataDir, '/home/alice/custom');
    assert.equal(custom.snapshotPath, '/home/alice/custom/users/cu/projects/cp/brief.snapshot.json');
    assert.equal(custom.user, 'cu');
    assert.equal(custom.project, 'cp');
    assert.equal(custom.tokenBudget, 500);
    assert.equal(custom.alwaysBudget, 100);
    assert.equal(custom.includeReference, true);
    assert.equal(custom.timeoutMs, 1234);
    assert.deepEqual(buildBriefArgs(custom), [
      'brief', '--json', '--data', '/home/alice/custom', '--user', 'cu', '--project', 'cp',
      '--token-budget', '500', '--always-budget', '100', '--include-reference',
    ]);

    const bare = resolveConfig({}, {});
    assert.equal(bare.binary, 'taodb');
    assert.equal(bare.user, 'default');
    assert.equal(bare.project, 'default');
    assert.equal(bare.dataDir, path.join(os.homedir(), 'taodb-data'));
    assert.equal(bare.includeReference, false);
  });

  await test('snapshot with items injects untrusted brief without running the CLI', async () => {
    const dataDir = path.join(tmpRoot, 'snapshot-only');
    const text = 'SNAP-CONSTRAINT: 快照路径注入的约束文本';
    await writeSnapshot(dataDir, 'default', 'default', makeBriefOutput(text));
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: '/nonexistent/taodb-must-not-run', dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-snapshot' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 1);
    assertBriefMessage(agent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('[taodb-hook] ready:')));
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('[taodb-hook] injected brief') && entry.message.includes('source=snapshot')));
    assert.equal(warnLogs(harness).length, 0, 'snapshot path must not invoke the CLI');
    assert.ok(!infoLogs(harness).some((entry) => entry.message.includes('falling back to CLI')));
  });

  await test('snapshot with zero items injects nothing and does not fall back to CLI', async () => {
    const dataDir = path.join(tmpRoot, 'snapshot-empty');
    await writeSnapshot(dataDir, 'default', 'default', makeEmptyBriefOutput());
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: '/nonexistent/taodb-must-not-run', dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-empty-snapshot' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    assert.equal(warnLogs(harness).length, 0);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('no brief to inject') && entry.message.includes('source=snapshot')));
    assert.ok(!infoLogs(harness).some((entry) => entry.message.includes('falling back to CLI')));
  });

  await test('malformed snapshot falls back to the CLI', async () => {
    const dataDir = path.join(tmpRoot, 'bad-snapshot');
    const text = 'CLI-FALLBACK-MALFORMED-SNAPSHOT: 约束';
    await seedConstraintViaMcp(dataDir, { text });
    await deleteSnapshot(dataDir);
    await fs.writeFile(snapshotPath(dataDir, 'default', 'default'), '{not valid json');
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: BINARY, dataDir, timeoutMs: 8000 });
    const agent = makeAgent({ id: 'agent-bad-snapshot' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 1);
    assertBriefMessage(agent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('snapshot unavailable') && entry.message.includes('falling back to CLI')));
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('injected brief') && entry.message.includes('source=cli')));
    assert.equal(warnLogs(harness).length, 0);
  });

  await test('CLI fallback (no MCP, no snapshot) injects from a real taodb store', async () => {
    const dataDir = path.join(tmpRoot, 'cli-fallback');
    const text = 'CLI-FALLBACK: 接口变更必须先写迁移测试';
    await seedConstraintViaMcp(dataDir, { text });
    await deleteSnapshot(dataDir);
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: BINARY, dataDir, timeoutMs: 8000 });
    const agent = makeAgent({ id: 'agent-cli' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 1);
    assertBriefMessage(agent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('falling back to CLI')));
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('injected brief') && entry.message.includes('source=cli')));
    assert.equal(warnLogs(harness).length, 0);
  });

  await test('CLI fallback respects custom user/project namespace', async () => {
    const dataDir = path.join(tmpRoot, 'cli-namespace');
    const text = 'CLI-NAMESPACE: 自定义命名空间约束';
    await seedConstraintViaMcp(dataDir, { user: 'alice', project: 'proj-x', text });
    await deleteSnapshot(dataDir, 'alice', 'proj-x');
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: BINARY, dataDir, user: 'alice', project: 'proj-x', timeoutMs: 8000 });
    const agent = makeAgent({ id: 'agent-cli-ns' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 1);
    assertBriefMessage(agent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('source=cli')));
  });

  await test('empty store via CLI fallback injects nothing and does not warn', async () => {
    const dataDir = path.join(tmpRoot, 'empty-cli');
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: BINARY, dataDir, timeoutMs: 8000 });
    const agent = makeAgent({ id: 'agent-empty' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    assert.equal(warnLogs(harness).length, 0);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('no brief to inject') && entry.message.includes('source=cli') && entry.message.includes('items=0')));
  });

  await test('real MCP running (holding store lock): brief injects from the MCP snapshot', async () => {
    const dataDir = path.join(tmpRoot, 'mcp-live');
    const text = 'MCP-LIVE-SNAPSHOT: 真实会话约束';
    const session = makeMcpSession(dataDir);
    try {
      await session.ready;
      await session.initialize();
      await session.remember(text);
      const snapFile = snapshotPath(dataDir, 'default', 'default');
      const snapRaw = JSON.parse(await fs.readFile(snapFile, 'utf8'));
      assert.equal(snapRaw.schema, SNAPSHOT_SCHEMA);
      assert.equal(snapRaw.user, 'default');
      assert.equal(snapRaw.project, 'default');
      assert.ok(snapRaw.brief && Array.isArray(snapRaw.brief.items), 'snapshot should carry BriefOutput');
      assert.ok(snapRaw.brief.items.length >= 1);
      assert.ok(snapRaw.brief.brief.includes(text));
      const harness = makeContext();
      const dispose = apply(harness.ctx, { binary: BINARY, dataDir, timeoutMs: 8000 });
      const agent = makeAgent({ id: 'agent-mcp-live' });
      await fire(harness, agent);
      dispose();
      assert.equal(agent.injected.length, 1);
      // Snapshot carries the MCP-side default brief parameters (1200/400/64), not
      // the host row's tokenBudget/alwaysBudget (those apply to the CLI fallback).
      assertBriefMessage(agent.injected[0], text, { budget: 1200 });
      assert.ok(infoLogs(harness).some((entry) => entry.message.includes('injected brief') && entry.message.includes('source=snapshot')));
      assert.equal(warnLogs(harness).length, 0);
      assert.equal(session.proc.exitCode, null, 'MCP should still be alive (holding the lock) during snapshot injection');
    } finally {
      await session.close();
    }
  });

  await test('MCP lock + missing snapshot: lock failure warns and skips, then recovers after MCP closes', async () => {
    const dataDir = path.join(tmpRoot, 'mcp-lock');
    const text = 'MCP-LOCK-RECOVER: 持锁期间的约束';
    const session = makeMcpSession(dataDir);
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: BINARY, dataDir, timeoutMs: 8000 });
    try {
      await session.ready;
      await session.initialize();
      await session.remember(text);
      await deleteSnapshot(dataDir);
      const lockedAgent = makeAgent({ id: 'agent-locked' });
      await fire(harness, lockedAgent);
      assert.equal(lockedAgent.injected.length, 0, 'must skip while locked and snapshot is unavailable');
      const warns = warnLogs(harness);
      assert.ok(warns.length >= 1, 'lock failure should be logged as warn');
      const lockWarn = warns.some((entry) => entry.message.includes('[taodb-hook] brief failed')
        && (entry.message.includes('already open') || entry.message.includes('Cannot acquire lock') || entry.message.includes('占用')));
      assert.ok(lockWarn, 'warn should surface the redb lock cause: ' + JSON.stringify(warns.map((entry) => entry.message)));
    } finally {
      await session.close();
    }
    const recoveredAgent = makeAgent({ id: 'agent-recovered' });
    await fire(harness, recoveredAgent);
    dispose();
    assert.equal(recoveredAgent.injected.length, 1);
    assertBriefMessage(recoveredAgent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('injected brief') && entry.message.includes('source=cli')));
  });

  await test('subagent sessions are skipped (no snapshot read, no CLI run, no warn)', async () => {
    const dataDir = path.join(tmpRoot, 'subagent');
    await writeSnapshot(dataDir, 'default', 'default', makeBriefOutput('SUBAGENT-MUST-NOT-SEE'));
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: '/nonexistent/taodb-must-not-run', dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-sub', origin: 'subagent' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('[taodb-hook] skipped subagent')));
    assert.equal(warnLogs(harness).length, 0);
  });

  await test('enabled=false registers no listener, logs disabled, and does not inject', async () => {
    const harness = makeContext();
    const dispose = apply(harness.ctx, {
      enabled: false,
      binary: '/nonexistent/taodb-must-not-run',
      dataDir: path.join(tmpRoot, 'disabled'),
    });
    assert.equal(harness.handlers.has('agent/created'), false);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('[taodb-hook] disabled')));
    assert.ok(!infoLogs(harness).some((entry) => entry.message.includes('[taodb-hook] ready')));
    dispose();
  });

  await test('missing binary without snapshot warns and does not throw', async () => {
    const dataDir = path.join(tmpRoot, 'missing-binary');
    const missing = path.join(tmpRoot, 'does-not-exist', 'taodb');
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: missing, dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-missing' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    const warns = warnLogs(harness);
    assert.ok(warns.some((entry) => entry.message.includes('[taodb-hook] brief failed') && entry.message.includes('binary not found: ' + missing)), JSON.stringify(warns));
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('falling back to CLI')));
  });

  await test('timeout warns and does not throw', async () => {
    const dataDir = path.join(tmpRoot, 'timeout');
    const slow = path.join(tmpRoot, 'slow-taodb.sh');
    await fs.writeFile(slow, '#!/bin/sh\nexec sleep 5\n', { mode: 0o755 });
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: slow, dataDir, timeoutMs: 150 });
    const agent = makeAgent({ id: 'agent-timeout' });
    const started = Date.now();
    await fire(harness, agent);
    const elapsed = Date.now() - started;
    dispose();
    assert.ok(elapsed < 4000, 'should time out quickly; elapsed=' + elapsed);
    assert.equal(agent.injected.length, 0);
    const warns = warnLogs(harness);
    assert.ok(warns.some((entry) => entry.message.includes('[taodb-hook] brief failed') && entry.message.includes('timed out after 150ms')), JSON.stringify(warns));
  });

  await test('non-zero exit warns and does not throw', async () => {
    const dataDir = path.join(tmpRoot, 'exit7');
    const failing = path.join(tmpRoot, 'exit7-taodb.sh');
    await fs.writeFile(failing, '#!/bin/sh\necho "fake taodb exploded" >&2\nexit 7\n', { mode: 0o755 });
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: failing, dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-exit7' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    const warns = warnLogs(harness);
    assert.ok(
      warns.some((entry) => entry.message.includes('[taodb-hook] brief failed') && entry.message.includes('exit code 7') && entry.message.includes('fake taodb exploded')),
      JSON.stringify(warns),
    );
  });

  await test('malformed CLI JSON warns and does not throw', async () => {
    const dataDir = path.join(tmpRoot, 'badjson');
    const badJson = path.join(tmpRoot, 'badjson-taodb.sh');
    await fs.writeFile(badJson, '#!/bin/sh\necho "this is not json"\n', { mode: 0o755 });
    const harness = makeContext();
    const dispose = apply(harness.ctx, { binary: badJson, dataDir, timeoutMs: 2000 });
    const agent = makeAgent({ id: 'agent-badjson' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 0);
    const warns = warnLogs(harness);
    assert.ok(warns.some((entry) => entry.message.includes('[taodb-hook] brief failed') && entry.message.includes('not valid JSON')), JSON.stringify(warns));
  });

  await test('snapshot respects custom user/project namespace', async () => {
    const dataDir = path.join(tmpRoot, 'snapshot-ns');
    const text = 'SNAP-NAMESPACE: 自定义命名空间快照';
    await writeSnapshot(dataDir, 'alice', 'proj-x', makeBriefOutput(text));

    const otherHarness = makeContext();
    const disposeOther = apply(otherHarness.ctx, {
      binary: '/nonexistent/taodb-must-not-run',
      dataDir,
      user: 'bob',
      project: 'other',
      timeoutMs: 2000,
    });
    const otherAgent = makeAgent({ id: 'agent-ns-other' });
    await fire(otherHarness, otherAgent);
    disposeOther();
    assert.equal(otherAgent.injected.length, 0);
    assert.ok(infoLogs(otherHarness).some((entry) => entry.message.includes('falling back to CLI')));

    const harness = makeContext();
    const dispose = apply(harness.ctx, {
      binary: '/nonexistent/taodb-must-not-run',
      dataDir,
      user: 'alice',
      project: 'proj-x',
      timeoutMs: 2000,
    });
    const agent = makeAgent({ id: 'agent-ns' });
    await fire(harness, agent);
    dispose();
    assert.equal(agent.injected.length, 1);
    assertBriefMessage(agent.injected[0], text);
    assert.ok(infoLogs(harness).some((entry) => entry.message.includes('source=snapshot')));
  });
} finally {
  await fs.rm(tmpRoot, { recursive: true, force: true });
}

const failed = results.filter((entry) => entry.status === 'fail');
const passed = results.length - failed.length;
console.log('');
console.log(passed + '/' + results.length + ' passed' + (failed.length ? ' (' + failed.length + ' failed)' : ''));

if (REPORT_PATH) {
  const report = {
    generated_at: startedAt,
    finished_at: new Date().toISOString(),
    binary: BINARY,
    binary_version: BINARY_VERSION,
    node: process.version,
    platform: process.platform + ' ' + process.arch,
    tests: results,
    total: results.length,
    passed,
    failed: failed.length,
    temp_dir_cleaned: true,
  };
  await fs.mkdir(path.dirname(path.resolve(REPORT_PATH)), { recursive: true });
  await fs.writeFile(path.resolve(REPORT_PATH), JSON.stringify(report, null, 2) + '\n');
  console.log('report: ' + path.resolve(REPORT_PATH));
}
process.exit(failed.length ? 1 : 0);
