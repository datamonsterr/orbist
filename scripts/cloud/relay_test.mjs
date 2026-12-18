import assert from "node:assert/strict";
import {DatabaseSync} from "node:sqlite";
import {readFileSync} from "node:fs";
import relay from "./relay.mjs";
const db = new DatabaseSync(":memory:");
db.exec(readFileSync(new URL("schema.sql",import.meta.url),"utf8"));
const env = {SESSION_TOKEN:"a".repeat(64), COORDINATOR_TOKEN:"b".repeat(64),EXPIRES:"2099-01-01",
  DB:{prepare:sql=>({bind:(...args)=>({
    first:()=>db.prepare(sql).get(...args),
    all:()=>({results:db.prepare(sql).all(...args)}),
    run:()=>({meta:db.prepare(sql).run(...args)})
  })})}};
const call = (name,value,token=env.SESSION_TOKEN,path="mcp") => relay.fetch(
  new Request("https://example.invalid/"+path,{method:"POST",headers:{authorization:"Bearer "+token},
    body:JSON.stringify({method:"tools/call",params:{name,arguments:{value}}})}),env);
assert.equal((await call("report_progress","Testing","wrong")).status,403);
assert.equal((await call("report_progress","Testing")).status,200);
assert.equal((await call("post_result","feature")).status,200);
assert.equal((await call("post_result","feature")).status,403);
assert.equal((await call("","","a".repeat(64),"read")).status,403);
const read = async()=> (await call("","",env.COORDINATOR_TOKEN,"read")).json();
assert.deepEqual((await read()).map(e=>e.value),["Testing","feature"]);
env.SESSION_TOKEN="c".repeat(64);
assert.deepEqual(await read(),[]);
env.EXPIRES="2000-01-01";
assert.equal((await call("report_progress","Testing")).status,403);
env.EXPIRES="2099-01-01";
const approve = async id => (await relay.fetch(new Request("https://example.invalid/answer",{
  method:"POST",headers:{authorization:"Bearer "+env.COORDINATOR_TOKEN},
  body:JSON.stringify({id,value:"allow"})
}),env)).json();
const timer = globalThis.setTimeout;
try {
  globalThis.setTimeout = resolve => resolve();
  assert.equal((await (await call("","",env.SESSION_TOKEN,"gate")).json()).allow,false);
  let approved;
  globalThis.setTimeout = async resolve => {
    const [pending] = await read();
    approved = pending.id;
    await approve(approved);
    resolve();
  };
  assert.equal((await (await call("","",env.SESSION_TOKEN,"gate")).json()).allow,true);
  assert.equal((await approve(approved)).approved,false);
} finally {
  globalThis.setTimeout = timer;
}
for (const value of ["continue","stop"]) {
  const response = await relay.fetch(new Request("https://example.invalid/answer", {
    method:"POST",headers:{authorization:"Bearer "+env.COORDINATOR_TOKEN},
    body:JSON.stringify({value})
  }),env);
  assert.equal(response.status,200);
}
for (const value of ["continue","stop","Empty"]) {
  const message = await (await call("check_inbox")).json();
  assert.equal(message.result.content[0].text,value);
}
