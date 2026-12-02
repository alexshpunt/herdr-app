
export function spawnStream(command, args, options) {
  if (typeof command !== "string" || command === "") throw new TypeError("spawnStream: command must be a string");
  const id = _streamOpen(command, (args ?? []).map(String), options ?? {});
  const lineHandlers = [];
  const exitHandlers = [];
  let started = false;
  let exit = null;
  let delivered = false;
  const fail = (what, error) => { try { globalThis.console?.error?.("spawnStream " + what + " threw:", error); } catch (_) {} };
  const finish = () => {
    delivered = true;
    for (const handler of exitHandlers.slice()) { try { handler(exit); } catch (error) { fail("onExit", error); } }
  };
  const pump = async () => {
    for (;;) {
      let batch = null;
      try { batch = await _streamNext(id); }
      catch (error) { exit = { code: null, signal: null, stderr: "", killed: false, error: String(error?.message ?? error) }; }
      if (batch) {
        for (const line of batch.lines) {
          for (const handler of lineHandlers.slice()) { try { handler(line); } catch (error) { fail("onLine", error); } }
        }
        if (batch.exit) exit = batch.exit;
      }
      if (exit) { finish(); return; }
    }
  };
  const start = () => { if (!started) { started = true; Promise.resolve().then(pump); } };
  const remove = (list, handler) => () => { const at = list.indexOf(handler); if (at >= 0) list.splice(at, 1); };
  return {
    onLine(handler) {
      if (typeof handler !== "function") throw new TypeError("onLine: a function is expected");
      lineHandlers.push(handler);
      start();
      return remove(lineHandlers, handler);
    },
    onExit(handler) {
      if (typeof handler !== "function") throw new TypeError("onExit: a function is expected");
      if (delivered) { Promise.resolve().then(() => { try { handler(exit); } catch (error) { fail("onExit", error); } }); return () => {}; }
      exitHandlers.push(handler);
      start();
      return remove(exitHandlers, handler);
    },
    write(line) { _streamWrite(id, String(line)); },
    kill() { _streamKill(id); },
  };
}
