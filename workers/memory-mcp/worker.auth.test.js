// Regression tests for worker auth guards.
// Run with: node --test workers/memory-mcp/worker.auth.test.js
// These tests mock Cloudflare Workers globals and never contact external services.

import test from "node:test";
import assert from "node:assert/strict";

import worker, { MemoryStore } from "./worker.js";

const originalResponse = globalThis.Response;
const originalHeaders = globalThis.Headers;

globalThis.Response = class Response {
  constructor(body, init = {}) {
    this.body = body;
    this.status = init.status ?? 200;
    this.headers = new Headers(init.headers || {});
  }
  static json(body, init = {}) {
    return new this(JSON.stringify(body), {
      ...init,
      headers: { "Content-Type": "application/json", ...(init.headers || {}) },
    });
  }
  async json() {
    return JSON.parse(this.body);
  }
};

globalThis.Headers = class Headers {
  constructor(init = {}) {
    this.map = new Map(Object.entries(init));
  }
  get(name) {
    return this.map.get(String(name).toLowerCase()) ?? null;
  }
  set(name, value) {
    this.map.set(String(name).toLowerCase(), String(value));
  }
};

function request(url, headers = {}, method = "POST") {
  return {
    url,
    method,
    headers: {
      get: (name) => headers[name] ?? headers[String(name).toLowerCase()] ?? null,
    },
    json: async () => ({}),
    text: async () => "{}",
    arrayBuffer: async () => new ArrayBuffer(0),
  };
}

const env = {
  MEMORY_TOKEN: "valid-token",
  MEMORY: { idFromName: () => "id", get: () => ({ fetch: async () => Response.json({ ok: true, result: {} }) }) },
  RATE_LIMITER: { idFromName: () => "id", get: () => ({ fetch: async () => Response.json({ allowed: true }) }) },
};

test("memory-mcp rejects undefined token binding", async () => {
  const res = await worker.fetch(
    request("https://example.test/mcp", { Authorization: "Bearer undefined" }),
    { ...env, MEMORY_TOKEN: undefined },
  );
  assert.equal(res.status, 401);
});

test("memory-mcp rejects empty token binding", async () => {
  const res = await worker.fetch(
    request("https://example.test/mcp", { Authorization: "Bearer " }),
    { ...env, MEMORY_TOKEN: "" },
  );
  assert.equal(res.status, 401);
});

test("memory-mcp rejects wrong token", async () => {
  const res = await worker.fetch(
    request("https://example.test/mcp", { Authorization: "Bearer wrong" }),
    env,
  );
  assert.equal(res.status, 401);
});

test("memory-mcp accepts valid Bearer token", async () => {
  const res = await worker.fetch(
    request("https://example.test/mcp", { Authorization: "Bearer valid-token" }),
    env,
  );
  assert.equal(res.status, 200);
});


test("MemoryStore delete_observations reports actual removed count", async () => {
  let stored = {
    entities: [{ name: "a", entityType: "note", observations: ["keep", "drop"] }],
    relations: [],
  };
  let puts = 0;
  const store = new MemoryStore({
    storage: {
      get: async () => stored,
      put: async (_k, v) => {
        puts += 1;
        stored = v;
      },
    },
  });
  const delReq = {
    json: async () => ({
      op: "delete_observations",
      args: { deletions: [{ entityName: "a", observations: ["drop", "missing1", "missing2"] }] },
    }),
  };
  const delRes = await store.fetch(delReq);
  const delData = await delRes.json();
  assert.deepEqual(delData.result.removed, [{ entityName: "a", count: 1 }]);
  assert.deepEqual(stored.entities[0].observations, ["keep"]);
  assert.equal(puts, 1);

  const readRes = await store.fetch({ json: async () => ({ op: "read_graph", args: {} }) });
  const readData = await readRes.json();
  assert.equal(readData.result.entities.length, 1);
  assert.equal(puts, 1);
});

test("memory-mcp returns JSON-RPC Invalid Request (-32600) for null or primitive bodies", async () => {
  const nullReq = {
    url: "https://example.test/mcp",
    method: "POST",
    headers: {
      get: (name) => (String(name).toLowerCase() === "authorization" ? "Bearer valid-token" : null),
    },
    text: async () => "null",
  };
  const res = await worker.fetch(nullReq, env);
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.equal(body.error?.code, -32600);
});

test.after(() => {
  globalThis.Response = originalResponse;
  globalThis.Headers = originalHeaders;
});
