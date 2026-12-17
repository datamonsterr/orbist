// One environment per task. D1 serializes completion with concurrent writes.
const tools = {
  report_progress: ["Working", "Testing", "Pushed", "Tool completed"],
  ask_coordinator: ["Need input", "Need approval"],
  check_inbox: [],
  post_result: null,
};
const reply = (value, status = 200) => Response.json(value, {status});
const digest = async value => Array.from(new Uint8Array(await crypto.subtle.digest(
  "SHA-256", new TextEncoder().encode(value))), n => n.toString(16).padStart(2, "0")).join("");

export default {
  async fetch(request, env) {
    const path = new URL(request.url).pathname;
    const coordinator = ["/read", "/ack", "/answer"].includes(path);
    const token = coordinator ? env.COORDINATOR_TOKEN : env.SESSION_TOKEN;
    if (request.method !== "POST" || !/^[a-f0-9]{64}$/.test(token) ||
        env.COORDINATOR_TOKEN === env.SESSION_TOKEN ||
        await digest(request.headers.get("authorization")) !== await digest("Bearer " + token) ||
        (!coordinator && !(Date.now() < Date.parse(env.EXPIRES)))) return reply({}, 403);
    const scope = await digest(env.SESSION_TOKEN);
    const query = (sql, ...params) => env.DB.prepare(sql).bind(scope, ...params);
    const closed = "SELECT 1 FROM events WHERE scope=? AND name='post_result'";
    if (!coordinator && await query(closed).first()) return reply({}, 403);
    const body = await request.json();
    if (path === "/read") return reply((await query(
      "SELECT id,name,value FROM events WHERE scope=? AND seen=0 AND name NOT IN ('answer','approved') ORDER BY name='gate' DESC,id LIMIT 50"
    ).all()).results);
    if (path === "/ack") {
      await query("UPDATE events SET seen=1 WHERE scope=? AND id=?", body.id).run();
      return reply({});
    }
    if (path === "/gate") {
      const nonce = crypto.randomUUID();
      await query("INSERT INTO events(scope,name,value) VALUES (?,'gate',?)", nonce).run();
      // A bounded rendezvous. Delayed approvals cannot authorize a later call.
      await new Promise(resolve => setTimeout(resolve, 20000));
      const permission = await query(
        "DELETE FROM events WHERE scope=? AND name='approved' AND value=? RETURNING id", nonce
      ).first();
      await query("DELETE FROM events WHERE scope=? AND name='gate' AND value=?", nonce).run();
      return reply({allow: !!permission && Date.now() < Date.parse(env.EXPIRES) && !await query(closed).first()});
    }
    if (path === "/answer" && body.value === "allow") {
      const row = await query(
        "UPDATE events SET name='approved',seen=1 WHERE scope=? AND name='gate' AND id=? AND created>=unixepoch()-20 RETURNING id",
        body.id
      ).first();
      return reply({approved: !!row});
    }
    if (path !== "/mcp" && path !== "/answer") return reply({}, 404);
    const result = data => reply({jsonrpc:"2.0", id:body.id, result:data});
    if (body.method === "initialize") return result({protocolVersion:"2025-03-26",
      capabilities:{tools:{}}, serverInfo:{name:"orbist",version:"1"}});
    if (body.method === "notifications/initialized") return new Response(null,{status:202});
    if (body.method === "tools/list") return result({tools:Object.entries(tools).map(([name, choices]) => ({
      name, description:name === "post_result" ? "Final pushed branch name. Closes session." : name,
      inputSchema:{type:"object",properties:name === "check_inbox" ? {} :
        {value:choices ? {type:"string",enum:choices} : {type:"string"}},
        required:name === "check_inbox" ? [] : ["value"],additionalProperties:false}
    }))});
    const content = text => result({content:[{type:"text",text}]});
    if (!coordinator && body.method !== "tools/call") return reply({},400);
    const name = coordinator ? "answer" : body.params?.name;
    const value = coordinator ? body.value : body.params?.arguments?.value;
    if (name === "check_inbox") {
      const row = await query(
        "UPDATE events SET seen=1 WHERE id=(SELECT id FROM events WHERE scope=? AND name='answer' AND seen=0 ORDER BY id LIMIT 1) RETURNING value"
      ).first();
      return content(row?.value ?? "Empty");
    }
    if (typeof value !== "string" || !(coordinator ? ["continue","stop"].includes(value) :
        name === "post_result" ? /^[a-zA-Z0-9][a-zA-Z0-9_./-]{0,180}$/.test(value) :
        Object.hasOwn(tools,name) && tools[name].includes(value))) return reply({},400);
    const write = await query("INSERT INTO events(scope,name,value) SELECT ?,?,? WHERE NOT EXISTS ("+closed+")",
                              name,value,scope).run();
    return write.meta.changes ? content("Queued") : reply({},403);
  }
};
