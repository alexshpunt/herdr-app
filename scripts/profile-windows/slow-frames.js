// node an.js <t0 epoch ms> <t1 epoch ms> [threadIndexList] [topN] [filter]
const fs = require("fs"), zlib = require("zlib");
const dir = (process.env.PROFILE_DIR || ".").replace(/\/?$/, "/");
const p = JSON.parse(zlib.gunzipSync(fs.readFileSync(dir + "prof.json.gz")));
const s = JSON.parse(fs.readFileSync(dir + "prof.json.syms.json", "utf8"));
const t0 = +process.argv[2] - p.meta.startTime, t1 = +process.argv[3] - p.meta.startTime;
const only = process.argv[4] && process.argv[4] !== "all" ? process.argv[4].split(",").map(Number) : null;
const top = +process.argv[5] || 30;
const filter = process.argv[6] ? new RegExp(process.argv[6]) : null;
// debug_name+id -> sorted symbol table
const symByKey = new Map();
for (const d of s.data) symByKey.set(d.debug_name + "|" + (d.code_id || ""), d.symbol_table);
const libSyms = p.libs.map(l => symByKey.get(l.debugName + "|" + (l.codeId || "")) || null);
function lookup(table, rva) {
  let lo = 0, hi = table.length - 1, best = -1;
  while (lo <= hi) { const m = (lo + hi) >> 1; if (table[m].rva <= rva) { best = m; lo = m + 1; } else hi = m - 1; }
  return best >= 0 && rva < table[best].rva + Math.max(table[best].size, 1) ? s.string_table[table[best].symbol] : null;
}
const appRows = fs.readFileSync(dir + "syms.tsv", "utf8").split("\n").filter(Boolean).map(l => { const [a, b, c] = l.split("\t"); return [+a, +b, c]; });
const out0 = [];

const th = p.threads[0];
const frameName = new Array(th.frameTable.length);
const nameOf = (f) => {
  if (frameName[f] !== undefined) return frameName[f];
  const fn = th.frameTable.func[f], res = th.funcTable.resource[fn];
  const lib = res >= 0 ? th.resourceTable.lib[res] : -1;
  let name = th.stringArray[th.funcTable.name[fn]];
  if (lib >= 0 && p.libs[lib].name === "herdr-app.exe") {
    const rva = th.frameTable.address[f];
    let lo = 0, hi = appRows.length - 1, best = -1;
    while (lo <= hi) { const m = (lo + hi) >> 1; if (appRows[m][0] <= rva) { best = m; lo = m + 1; } else hi = m - 1; }
    if (best >= 0) name = appRows[best][2];
  } else if (lib >= 0 && libSyms[lib]) { const sym = lookup(libSyms[lib], th.frameTable.address[f]); if (sym) name = sym; }
  return (frameName[f] = (lib >= 0 ? p.libs[lib].name.replace(/\.(exe|dll)$/, "") + "!" : "") + name.slice(0, 110));
};
const stackNames = (st) => { const a = []; for (; st >= 0 && st != null; st = th.stackTable.prefix[st]) a.push(nameOf(th.stackTable.frame[st])); return a; };
const ts = th.samples.time, sk = th.samples.stack;
// runs of busy samples (not blocked in NtUserGetMessage)
const runs = []; let cur = null;
for (let i = 0; i < ts.length; i++) {
  if (ts[i] < t0 || ts[i] > t1) continue;
  const names = stackNames(sk[i]);
  const idle = names[0].includes("NtUserGetMessage") || names[0].includes("NtWaitFor") || names[0].includes("WaitForSingle") || names[0].includes("MsgWait");
  if (idle) { if (cur) { runs.push(cur); cur = null; } continue; }
  if (cur && ts[i] - cur.end > 1.5) { runs.push(cur); cur = null; }
  if (!cur) cur = { start: ts[i], end: ts[i], samples: [] };
  cur.end = ts[i]; cur.samples.push(names);
}
if (cur) runs.push(cur);
const minMs = +process.argv[4] || 20;
const long = runs.filter(r => r.end - r.start >= minMs);
console.log("runs", runs.length, "long(>=" + minMs + "ms)", long.length, "durations", long.map(r => (r.end - r.start).toFixed(0)).join(","));
{
  const ks = ["call_render_once", "render_range", "JS_Call", "shape_text", "compute_layout", "::paint", "materialize_node"];
  for (const [label, set] of [["long", long], ["short", runs.filter(r => r.end - r.start < minMs)]]) {
    const tot = new Array(ks.length).fill(0); let ms = 0;
    for (const r of set) { ms += (r.end - r.start); ks.forEach((k, i) => { tot[i] += r.samples.filter(n => n.some(x => x.includes(k))).length * 0.5; }); }
    console.log(label, "runs", set.length, "busy ms", ms.toFixed(0), "avg run ms", (ms / set.length).toFixed(1), ks.map((k, i) => k.slice(0, 12) + "=" + (tot[i] / set.length).toFixed(2)).join(" "));
  }
}
const keys = ["call_render_once", "render_range", "JS_Call", "Window::draw", "taffy::", "Window::paint_glyph", "TextShaping", "request_layout", "::paint", "layout_text|shape_line|LineLayoutCache|layout_line"];
console.log("run ms | " + keys.map(k => k.slice(0, 12)).join(" | "));
for (const r of long.slice(0, 30)) {
  const c = keys.map(k => { const re = new RegExp(k); return r.samples.filter(n => n.some(x => re.test(x))).length * 0.5; });
  console.log((r.end - r.start).toFixed(0).padStart(5), c.map(x => String(x.toFixed(0)).padStart(5)).join(" "));
}
{
  const selfMap = new Map(), inclMap = new Map(); let n = 0;
  for (const r of long) for (const names of r.samples) {
    if (!names.some(x => x.includes("call_render_once"))) continue;
    n++; selfMap.set(names[0], (selfMap.get(names[0]) || 0) + 1);
    // first host (non-quickjs) frame below call_render: the children of call_render
    for (const nm of new Set(names)) inclMap.set(nm, (inclMap.get(nm) || 0) + 1);
  }
  console.log("--- inside call_render_once, samples", n, "(" + n * 0.5 + " ms)");
  console.log("self:"); [...selfMap.entries()].sort((a, b) => b[1] - a[1]).slice(0, 25).forEach(([k, v]) => console.log(String(v * 0.5).padStart(7), k));
  console.log("incl (non-generic):"); [...inclMap.entries()].filter(([k]) => !/prepaint|gpui::view|update_|detect_acc|window_proc|user32|win32|ntdll|ntoskrnl|kernel32|lang_start|main|__rust|run$/.test(k)).sort((a, b) => b[1] - a[1]).slice(0, 40).forEach(([k, v]) => console.log(String(v * 0.5).padStart(7), k));
}
{
  const selfMap = new Map(), inclMap = new Map(); let n = 0;
  for (const r of long) for (const names of r.samples) {
    if (names.some(x => x.includes("JS_Call") || x.includes("call_render_once") || x.includes("render_range"))) continue;
    n++; selfMap.set(names[0], (selfMap.get(names[0]) || 0) + 1);
    for (const nm of new Set(names)) inclMap.set(nm, (inclMap.get(nm) || 0) + 1);
  }
  console.log("=== outside JS in long runs: samples", n, "(" + n * 0.5 + " ms)");
  console.log("self:"); [...selfMap.entries()].sort((a, b) => b[1] - a[1]).slice(0, 30).forEach(([k, v]) => console.log(String(v * 0.5).padStart(7), k.slice(0, 120)));
  console.log("incl (non-generic):"); [...inclMap.entries()].filter(([k]) => !/closure|gpui::view|update_|detect_acc|window_proc|user32|win32|ntdll|ntoskrnl|kernel32|lang_start|__rust|run$|with_optional|Drawable::|AnyElement|impl\\$|^herdr-app!main$|herdr_app::main|scrt/.test(k)).sort((a, b) => b[1] - a[1]).slice(0, 45).forEach(([k, v]) => console.log(String(v * 0.5).padStart(7), k.slice(0, 120)));
}
const incl = new Map(); let total = 0;
for (const r of long) for (const names of r.samples) { total++; for (const n of new Set(names)) incl.set(n, (incl.get(n) || 0) + 1); }
console.log("samples in long runs", total);
[...incl.entries()].sort((a, b) => b[1] - a[1]).slice(0, +process.argv[5] || 60).forEach(([k, v]) => console.log(String(v).padStart(6), (100 * v / total).toFixed(0).padStart(4) + "%", k));
