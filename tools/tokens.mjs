// Real per-agent token usage and cost from Claude Code subagent transcripts; usage: node tokens.mjs <transcripts-dir> <label=agentId> ...
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const [DIR, ...pairs] = process.argv.slice(2);
if (!DIR || !pairs.length) { console.error('usage: node tokens.mjs <transcripts-dir> <label=agentId> ...'); process.exit(1); }
// Opus 5.5 first-party rates, $ per million tokens (claude-api skill, cached 2026-11-03).
const RATE = { input: 4, output: 20, cache_read: 0.2, cache_write_5m: 5, cache_write_1h: 8 };

const out = {};
for (const arg of pairs) {
  const [label, id] = arg.split('=');
  const lines = readFileSync(join(DIR, `agent-${id}.jsonl`), 'utf8').split('\n').filter(Boolean).map(l => JSON.parse(l));
  // Streaming can log one message over several lines; keep the last usage seen per message id.
  const byMsg = new Map();
  const tools = {};
  let builds = 0, buildFails = 0, first = null, last = null;
  for (const e of lines) {
    const ts = e.timestamp && Date.parse(e.timestamp);
    if (ts) { first ??= ts; last = ts; }
    const m = e.message;
    if (e.type === 'assistant' && m?.usage) byMsg.set(m.id ?? `${byMsg.size}`, m.usage);
    for (const c of Array.isArray(m?.content) ? m.content : []) {
      if (c.type === 'tool_use') {
        tools[c.name] = (tools[c.name] || 0) + 1;
        if (c.name === 'Bash' && /cargo (build|check|run)/.test(c.input?.command || '')) builds++;
      }
      if (c.type === 'tool_result' && c.is_error) buildFails++;
    }
  }
  const t = { input: 0, cache_read: 0, cache_write_5m: 0, cache_write_1h: 0, output: 0 };
  for (const u of byMsg.values()) {
    t.input += u.input_tokens || 0;
    t.output += u.output_tokens || 0;
    t.cache_read += u.cache_read_input_tokens || 0;
    const cc = u.cache_creation;
    if (cc) { t.cache_write_5m += cc.ephemeral_5m_input_tokens || 0; t.cache_write_1h += cc.ephemeral_1h_input_tokens || 0; }
    else t.cache_write_5m += u.cache_creation_input_tokens || 0;
  }
  const cost = Object.fromEntries(Object.entries(t).map(([k, v]) => [k, +(v * RATE[k] / 1e6).toFixed(4)]));
  const total = +Object.values(cost).reduce((a, b) => a + b, 0).toFixed(4);
  const all = Object.values(t).reduce((a, b) => a + b, 0);
  out[label] = {
    api_calls: byMsg.size, tokens: t, tokens_total: all,
    share: Object.fromEntries(Object.entries(t).map(([k, v]) => [k, +(100 * v / all).toFixed(1) + '%'])),
    cost_usd: cost, cost_total_usd: total,
    wall_s: first && last ? +((last - first) / 1000).toFixed(0) : null,
    tool_calls: tools, cargo_runs: builds, tool_errors: buildFails,
  };
}
console.log(JSON.stringify(out, null, 2));
