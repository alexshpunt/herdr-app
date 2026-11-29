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
const out = [];
p.threads.forEach((th, ti) => {
  if (only && !only.includes(ti)) return;
  const n = th.samples.length; if (!n) return;
  let inWin = 0;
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
    return (frameName[f] = (lib >= 0 ? p.libs[lib].name.replace(/\.(exe|dll)$/, "") + "!" : "") + name);
  };
  const stackName = new Array(th.stackTable.length);
  const incl = new Map(), self = new Map();
  const seen = new Set();
  for (let i = 0; i < n; i++) {
    const tm = th.samples.time[i]; if (tm < t0 || tm > t1) continue;
    inWin++;
    let st = th.samples.stack[i]; if (st == null || st < 0) continue;
    const selfName = nameOf(th.stackTable.frame[st]);
    self.set(selfName, (self.get(selfName) || 0) + 1);
    seen.clear();
    for (; st >= 0 && st != null; st = th.stackTable.prefix[st]) {
      const nm = nameOf(th.stackTable.frame[st]);
      if (!seen.has(nm)) { seen.add(nm); incl.set(nm, (incl.get(nm) || 0) + 1); }
    }
  }
  out.push({ ti, th, inWin, incl, self });
});
const msw = (t1 - t0);
for (const o of out.sort((a, b) => b.inWin - a.inWin).slice(0, only ? 99 : 6)) {
  console.log(`\n=== thread ${o.ti} "${o.th.name}" tid ${o.th.tid}: ${o.inWin} samples (${(o.inWin * 0.5).toFixed(0)} ms cpu of ${msw.toFixed(0)} ms)`);
  const fmt = (m, label) => {
    console.log(`-- ${label}`);
    [...m.entries()].filter(([k]) => !filter || filter.test(k)).sort((a, b) => b[1] - a[1]).slice(0, top)
      .forEach(([k, v]) => console.log(String((v * 0.5).toFixed(0)).padStart(7) + " ms  " + k.slice(0, 150)));
  };
  fmt(o.incl, "inclusive"); fmt(o.self, "self");
}
