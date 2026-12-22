// Shared WebView2 Chrome DevTools Protocol helper for UI tests.
import dgram from "node:dgram";
import net from "node:net";

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export async function freePort(udp = false) {
  const s = udp ? dgram.createSocket("udp4") : net.createServer();
  await new Promise((r) => (udp ? s.bind(0, "127.0.0.1", r) : s.listen(0, "127.0.0.1", r)));
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
}

export async function connectCdp(port = process.env.RHYPER_DEVTOOLS_PORT || 9333) {
  const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const page = pages.find((p) => p.type === "page");
  if (!page) throw new Error(`no page target on CDP port ${port}`);
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  let id = 0;
  const pending = new Map();
  const failAll = (err) => { for (const [, rej] of pending) rej(err); pending.clear(); };
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    const entry = pending.get(d.id);
    if (!entry) return;
    pending.delete(d.id);
    if (d.error) entry[1](new Error(`${d.error.message} (${d.error.code})`));
    else entry[0](d);
  };
  ws.onclose = () => failAll(new Error("CDP WebSocket closed"));
  ws.onerror = (e) => failAll(e instanceof Error ? e : new Error("CDP WebSocket error"));
  const cdp = (method, params = {}) => new Promise((res, rej) => {
    const reqId = ++id;
    pending.set(reqId, [res, rej]);
    ws.send(JSON.stringify({ id: reqId, method, params }));
  });
  async function js(expr) {
    const d = await cdp("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
    if (d.result?.exceptionDetails) {
      throw new Error(d.result.exceptionDetails.exception?.description || d.result.exceptionDetails.text || "JS evaluation failed");
    }
    return d.result?.result?.value;
  }
  return { ws, cdp, js, close: () => ws.close() };
}
