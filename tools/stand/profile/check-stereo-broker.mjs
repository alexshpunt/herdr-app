// Match the standalone broker's resolution of Pi peers to the chosen Pi CLI.
import { registerHooks } from 'node:module';
import { realpathSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const [stereo, entry] = process.argv.slice(2);
const root = pathToFileURL(`${realpathSync(stereo)}/`).href;
const cli = pathToFileURL(realpathSync(entry)).href;
registerHooks({
  resolve(specifier, context, nextResolve) {
    if ((specifier === '@earendil-works/pi-tui' || specifier === '@earendil-works/pi-coding-agent') &&
        context.parentURL?.startsWith(root)) {
      return nextResolve(specifier, { ...context, parentURL: cli });
    }
    return nextResolve(specifier, context);
  },
});
await import(new URL('scripts/serve-herdr-rpc-preview.ts', root).href);
