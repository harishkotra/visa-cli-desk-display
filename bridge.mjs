import { execFileSync, spawn } from 'node:child_process';
import { timingSafeEqual } from 'node:crypto';
import { accessSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const args = process.argv.slice(2);
if (args.some((arg) => arg !== '--check' && arg !== '--demo')) {
  throw new Error('Usage: node bridge.mjs [--demo] [--check]');
}
const checkOnly = args.includes('--check');
const demo = args.includes('--demo');
const mode = demo ? 'demo' : 'live';
const demoSummaries = {
  status: 'DEMO - Sample data\nAgent: demo-device\nStatus: Ready',
  history: 'DEMO - Sample data\nPurchase: Sample API\nAmount: 0.25 OUSD',
};
const token = process.env.VISACLI_DEVICE_TOKEN ?? '';
if (!checkOnly && !/^[a-f0-9]{64}$/.test(token)) {
  throw new Error('Set VISACLI_DEVICE_TOKEN to 64 lowercase hexadecimal digits.');
}

function visaEntry() {
  const entry = process.env.VISACLI_MCP_ENTRY ?? join(
    execFileSync('npm', ['root', '-g'], { encoding: 'utf8', timeout: 5000 }).trim(),
    '@visa/cli/dist/mcp-server/index.js',
  );
  try {
    accessSync(entry);
  } catch {
    throw new Error('Visa CLI MCP entry missing. Install @visa/cli or set VISACLI_MCP_ENTRY.');
  }
  return entry;
}

const entry = demo ? undefined : visaEntry();

function callVisa(name) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [entry], { stdio: ['pipe', 'pipe', 'ignore'] });
    const lines = createInterface({ input: child.stdout });
    const timer = setTimeout(() => finish(new Error('Visa CLI timed out.')), 8000);
    let bytes = 0;
    let finished = false;

    function finish(error, result) {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      lines.close();
      child.kill();
      if (error) reject(error);
      else resolve(result);
    }

    function send(message) {
      child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...message }) + '\n');
    }

    child.stdout.on('data', (chunk) => {
      bytes += chunk.length;
      if (bytes > 1024 * 1024) finish(new Error('Visa CLI response too large.'));
    });
    child.on('error', () => finish(new Error('Could not start Visa CLI.')));
    child.stdin.on('error', () => finish(new Error('Visa CLI closed its input.')));
    child.on('close', () => finish(new Error('Visa CLI closed before replying.')));
    lines.on('line', (line) => {
      if (finished) return;
      try {
        const message = JSON.parse(line);
        if (message.id !== 1 && message.id !== 2) return;
        if (message.error || !message.result) {
          finish(new Error('Visa CLI rejected the request.'));
          return;
        }
        if (message.id === 1) {
          send({ method: 'notifications/initialized' });
          send({ id: 2, method: 'tools/call', params: { name, arguments: {} } });
          return;
        }
        const structured = message.result.structuredContent;
        if (message.result.isError || structured?.ok === false) {
          finish(new Error('Visa CLI action unavailable. Check CLI setup.'));
          return;
        }
        if (name === 'status' && structured?.connected !== true) {
          finish(new Error('Visa CLI agent needs setup. Run visa connect on the Mac.'));
          return;
        }
        const summary = message.result.content?.find((item) => item.type === 'text')?.text;
        if (typeof summary !== 'string' || !summary.trim()) {
          finish(new Error('Visa CLI returned no display summary.'));
          return;
        }
        const text = summary
          .replace(/https?:\/\/[^\s]+/gi, '[link omitted]')
          .replace(/[\u2018\u2019]/g, "'")
          .replace(/[\r\t]+/g, ' ')
          .replace(/[^\x20-\x7e\n]/g, '?')
          .trim();
        finish(null, text.length > 210 ? text.slice(0, 207) + '...' : text);
      } catch {
        finish(new Error('Invalid response from Visa CLI.'));
      }
    });
    send({
      id: 1, method: 'initialize',
      params: {
        protocolVersion: '2025-06-18',
        capabilities: {},
        clientInfo: { name: 'visacli-device-bridge', version: '0.1.0' },
      },
    });
  });
}

if (checkOnly) {
  try {
    console.log(demo ? demoSummaries.status : await callVisa('status'));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
} else {
  const actions = new Map([['/status', 'status'], ['/activity', 'history']]);
  let busy = false;
  createServer(async (req, res) => {
    function reply(status, body) {
      res.writeHead(status, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
      res.end(JSON.stringify(body));
    }

    const supplied = Buffer.from(req.headers['x-device-token'] ?? '');
    if (supplied.length !== token.length || !timingSafeEqual(supplied, Buffer.from(token))) {
      return reply(401, { error: 'Device token rejected.' });
    }
    if (req.method !== 'GET') return reply(405, { error: 'Use GET.' });
    const action = actions.get(req.url);
    if (req.url !== '/health' && !action) return reply(404, { error: 'Unknown route.' });
    if (busy) return reply(503, { error: 'Visa CLI busy. Tap K0 to retry.' });

    busy = true;
    try {
      const tool = action ?? 'status';
      const text = demo ? demoSummaries[tool] : await callVisa(tool);
      reply(200, action ? { text } : { ok: true, service: 'visacli-device-bridge', mode });
    } catch (error) {
      reply(502, { error: error.message });
    } finally {
      busy = false;
    }
  }).listen(Number(process.env.VISACLI_BRIDGE_PORT ?? 8000), '0.0.0.0', () => {
    console.log(`VisaCLI device bridge listening (${mode})`);
  });
}
