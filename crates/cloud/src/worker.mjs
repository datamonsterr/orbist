const JSON_HEADERS = { "content-type": "application/json" };

const reply = (status, body) =>
  new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: JSON_HEADERS,
  });

const hex = (buffer) =>
  [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, "0")).join("");

const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));

const authorized = (request, env) => {
  const given = request.headers.get("authorization") ?? "";
  const wanted = `Bearer ${env.SYNC_TOKEN}`;
  if (given.length !== wanted.length) return false;
  let diff = 0;
  for (let i = 0; i < wanted.length; i += 1) diff |= given.charCodeAt(i) ^ wanted.charCodeAt(i);
  return diff === 0;
};

const prepare = (env) =>
  env.DB.batch([
    env.DB.prepare(
      "CREATE TABLE IF NOT EXISTS state(workspace TEXT PRIMARY KEY, epoch INTEGER NOT NULL, writable INTEGER NOT NULL)",
    ),
    env.DB.prepare(
      "CREATE TABLE IF NOT EXISTS copies(workspace TEXT NOT NULL, revision INTEGER NOT NULL, manifest TEXT NOT NULL, sealed TEXT NOT NULL, confirmed_at INTEGER NOT NULL, PRIMARY KEY(workspace, revision))",
    ),
    env.DB.prepare(
      "CREATE TABLE IF NOT EXISTS chunks(workspace TEXT NOT NULL, digest TEXT NOT NULL, body BLOB, PRIMARY KEY(workspace, digest))",
    ),
    env.DB.prepare(
      "CREATE TABLE IF NOT EXISTS receipts(workspace TEXT NOT NULL, operation TEXT NOT NULL, epoch INTEGER NOT NULL, digest TEXT NOT NULL, PRIMARY KEY(workspace, operation))",
    ),
  ]);

const state = async (env, workspace) => {
  const row = await env.DB.prepare("SELECT epoch, writable FROM state WHERE workspace = ?")
    .bind(workspace)
    .first();
  return row ?? { epoch: 1, writable: 1 };
};

const storeChunk = async (env, workspace, digest, bytes) => {
  if (env.BLOBS) {
    await env.BLOBS.put(`${workspace}/${digest}`, bytes);
    await env.DB.prepare("INSERT OR IGNORE INTO chunks(workspace, digest, body) VALUES(?, ?, NULL)")
      .bind(workspace, digest)
      .run();
    return;
  }
  await env.DB.prepare("INSERT OR IGNORE INTO chunks(workspace, digest, body) VALUES(?, ?, ?)")
    .bind(workspace, digest, [...new Uint8Array(bytes)])
    .run();
};

const loadChunk = async (env, workspace, digest) => {
  if (env.BLOBS) {
    const object = await env.BLOBS.get(`${workspace}/${digest}`);
    return object ? await object.arrayBuffer() : null;
  }
  const row = await env.DB.prepare("SELECT body FROM chunks WHERE workspace = ? AND digest = ?")
    .bind(workspace, digest)
    .first();
  return row ? new Uint8Array(row.body).buffer : null;
};

const receiptFor = async (env, workspace, operation) =>
  env.DB.prepare("SELECT epoch, digest FROM receipts WHERE workspace = ? AND operation = ?")
    .bind(workspace, operation)
    .first();

const bind = async (env, workspace, operation, epoch, digest) => {
  const prior = await receiptFor(env, workspace, operation);
  if (prior) return prior.digest === digest ? { prior } : { conflict: true };
  await env.DB.prepare(
    "INSERT INTO receipts(workspace, operation, epoch, digest) VALUES(?, ?, ?, ?)",
  )
    .bind(workspace, operation, epoch, digest)
    .run();
  return {};
};

const store = async (request, env, workspace) => {
  if (env.WORKSPACES) {
    return env.WORKSPACES.get(env.WORKSPACES.idFromName(workspace)).fetch(request);
  }
  const db = env.DB;
  await db.prepare("CREATE TABLE IF NOT EXISTS stores(workspace TEXT PRIMARY KEY, version INTEGER, body BLOB)").run();
  if (request.method === "GET") {
    const row = await db.prepare("SELECT version, body FROM stores WHERE workspace=?").bind(workspace).first();
    if (!row) return reply(204);
    const bytes = new Uint8Array(8 + row.body.length);
    new DataView(bytes.buffer).setBigUint64(0, BigInt(row.version));
    bytes.set(row.body, 8);
    return new Response(bytes);
  }
  const version = Number(request.headers.get("x-orbist-version") ?? "-1");
  if (request.method !== "PUT" || !Number.isSafeInteger(version) || version < 0) return reply(400);
  const body = await request.arrayBuffer();
  if (body.byteLength < 40 || body.byteLength > 20000000) return reply(413);
  const result = version === 0
    ? await db.prepare("INSERT OR IGNORE INTO stores VALUES (?,1,?)").bind(workspace,body).run()
    : await db.prepare("UPDATE stores SET version=version+1,body=? WHERE workspace=? AND version=?").bind(body,workspace,version).run();
  return reply(result.meta.changes === 1 ? 204 : 409);
};

export class Workspace {
  constructor(ctx) {
    this.ctx = ctx;
  }
  async fetch(request) {
    return this.ctx.blockConcurrencyWhile(async () => {
      const storage = this.ctx.storage;
      const row = await storage.get("store");
      if (request.method === "GET") return row ? new Response(row) : reply(204);
      const version = Number(request.headers.get("x-orbist-version") ?? "-1");
      const current = row ? Number(new DataView(row).getBigUint64(0)) : 0;
      if (request.method !== "PUT" || current !== version) return reply(409);
      const bytes = new Uint8Array(await request.arrayBuffer());
      if (bytes.length < 40 || bytes.length > 20000000) return reply(413);
      const next = new Uint8Array(8 + bytes.length);
      new DataView(next.buffer).setBigUint64(0, BigInt(version + 1));
      next.set(bytes, 8);
      await storage.put("store", next.buffer);
      return reply(204);
    });
  }
}

const route = async (request, env) => {
  const url = new URL(request.url);
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "v1") return reply(404);
  if (parts[1] === "workspaces" && parts[3] === "store" && /^[1-9][0-9]{0,18}$/.test(parts[2])) {
    return store(request, env, parts[2]);
  }
  await prepare(env);
  if (parts[1] === "offers") {
    const scopes = env.BLOBS ? ["Worker", "D1", "R2"] : ["Worker", "D1"];
    const capabilities = ["Sync", "History", "Backup", "Relay", "Inbox", "Discovery"];
    return reply(
      200,
      capabilities.map((capability) => ({ capability, scopes, limits: [], status: null })),
    );
  }
  if (parts[1] !== "workspaces" || !parts[2]) return reply(404);
  const workspace = parts[2];
  const operation = request.headers.get("x-orbist-operation") ?? "0";
  const epoch = Number(request.headers.get("x-orbist-epoch") ?? "0");
  const expected = Number(request.headers.get("x-orbist-expected") ?? "0");
  const current = await state(env, workspace);
  const action = parts[3];

  if (action === "head" && request.method === "GET") {
    const row = await env.DB.prepare(
      "SELECT revision, manifest, confirmed_at FROM copies WHERE workspace = ? ORDER BY revision DESC LIMIT 1",
    )
      .bind(workspace)
      .first();
    return row ? reply(200, row) : reply(404);
  }

  if (action === "chunks" && request.method === "PUT") {
    if (!current.writable || epoch !== current.epoch) return reply(410);
    const bytes = await request.arrayBuffer();
    const digest = await sha256(bytes);
    if (digest !== parts[4]) return reply(422);
    const bound = await bind(env, workspace, operation, epoch, digest);
    if (bound.conflict) return reply(409);
    await storeChunk(env, workspace, digest, bytes);
    return reply(200, { digest });
  }

  if (action === "chunks" && request.method === "GET") {
    const bytes = await loadChunk(env, workspace, parts[4]);
    return bytes ? new Response(bytes, { status: 200 }) : reply(404);
  }

  if (action === "publish" && request.method === "POST") {
    if (!current.writable || epoch !== current.epoch) return reply(410);
    const body = await request.json();
    const sealed = Uint8Array.from(atob(body.sealed), (c) => c.charCodeAt(0));
    const manifest = await sha256(sealed);
    const latest = await env.DB.prepare(
      "SELECT revision, manifest FROM copies WHERE workspace = ? ORDER BY revision DESC LIMIT 1",
    )
      .bind(workspace)
      .first();
    const have = latest ? latest.revision : 0;
    if (latest && latest.manifest === manifest) {
      return reply(200, { revision: latest.revision, manifest, confirmed_at: Date.now() });
    }
    if (have !== expected || body.revision !== have + 1) return reply(412);
    for (const chunk of body.chunks) {
      if (!(await loadChunk(env, workspace, chunk))) return reply(422);
    }
    const bound = await bind(env, workspace, operation, epoch, manifest);
    if (bound.conflict) return reply(409);
    const confirmed = Date.now();
    await env.DB.prepare(
      "INSERT INTO copies(workspace, revision, manifest, sealed, confirmed_at) VALUES(?, ?, ?, ?, ?)",
    )
      .bind(workspace, body.revision, manifest, body.sealed, confirmed)
      .run();
    return reply(200, { revision: body.revision, manifest, confirmed_at: confirmed });
  }

  if (action === "transition" && request.method === "POST") {
    const body = await request.json();
    const prior = await receiptFor(env, workspace, operation);
    const latest = await env.DB.prepare(
      "SELECT manifest FROM copies WHERE workspace = ? ORDER BY revision DESC LIMIT 1",
    )
      .bind(workspace)
      .first();
    const proof = body.proof ?? "";
    const preimage = new TextEncoder().encode(body.step);
    const proofBytes = proof ? Uint8Array.from(proof.match(/../g).map((h) => parseInt(h, 16))) : [];
    const joined = new Uint8Array(preimage.length + proofBytes.length);
    joined.set(preimage);
    joined.set(proofBytes, preimage.length);
    const digest = await sha256(joined);
    if (prior) return prior.digest === digest ? reply(200, prior) : reply(409);
    if (epoch !== current.epoch) return reply(410);
    const head = latest ? latest.manifest : "0".repeat(64);
    if (body.proof && body.proof !== head) return reply(422);
    let { writable } = current;
    let next = current.epoch;
    if (body.step === "freeze" && writable) writable = 0;
    else if (body.step === "fence" && !writable) next += 1;
    else if ((body.step === "activate" || body.step === "resume") && !writable) writable = 1;
    else return reply(423);
    await env.DB.prepare(
      "INSERT OR REPLACE INTO state(workspace, epoch, writable) VALUES(?, ?, ?)",
    )
      .bind(workspace, next, writable)
      .run();
    await bind(env, workspace, operation, epoch, digest);
    return reply(200, { epoch, digest });
  }

  if (action === "receipts" && request.method === "GET") {
    const row = await receiptFor(env, workspace, parts[4]);
    return row ? reply(200, row) : reply(404);
  }

  if (action === "prune" && request.method === "POST") {
    const body = await request.json();
    await env.DB.prepare(
      "DELETE FROM copies WHERE workspace = ? AND revision <= (SELECT max(revision) FROM copies WHERE workspace = ?) - ?",
    )
      .bind(workspace, workspace, Math.max(body.keep, 1))
      .run();
    const used = await env.DB.prepare(
      "SELECT coalesce(sum(length(sealed)), 0) AS used FROM copies WHERE workspace = ?",
    )
      .bind(workspace)
      .first();
    return reply(200, { resource: "Storage", used: used.used, limit: null, reset: null });
  }

  return reply(404);
};

async function github(request, env, name) {
  const source = JSON.parse(env.ORBIST_GITHUB_HOOKS ?? "[]").find((s) => s.name === name);
  if (!source?.secret || !env.ORBIST_HOOK_HOME?.startsWith("https://")) return reply(404);
  const signature = request.headers.get("x-hub-signature-256") ?? "";
  if (!/^sha256=[a-f0-9]{64}$/.test(signature)) return reply(401);
  if (Number(request.headers.get("content-length")) > 2097152) return reply(413);
  const bytes = await request.arrayBuffer();
  if (bytes.byteLength > 2097152) return reply(413);
  const key = await crypto.subtle.importKey(
    "raw", new TextEncoder().encode(source.secret),
    { name: "HMAC", hash: "SHA-256" }, false, ["verify"],
  );
  const tag = Uint8Array.from(signature.slice(7).match(/../g), (v) => parseInt(v, 16));
  if (!(await crypto.subtle.verify("HMAC", key, tag, bytes))) return reply(401);
  const headers = new Headers();
  for (const field of ["x-github-delivery", "x-github-event", "x-hub-signature-256"]) {
    headers.set(field, request.headers.get(field) ?? "");
  }
  return fetch(new URL(`/hooks/github/${name}`, env.ORBIST_HOOK_HOME), {
    method: "POST", headers, body: bytes, redirect: "error",
  });
}

export default {
  async fetch(request, env) {
    try {
      const hook = /^\/hooks\/github\/([a-zA-Z0-9_-]+)$/.exec(new URL(request.url).pathname);
      if (hook && request.method === "POST") return await github(request, env, hook[1]);
      if (!authorized(request, env)) return reply(401);
      return await route(request, env);
    } catch {
      return reply(500);
    }
  },
};
