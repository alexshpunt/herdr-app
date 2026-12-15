import assert from 'node:assert/strict';
import test from 'node:test';
import { openArgs, showsReview } from '../open.mjs';
import { createRequestNamer } from '../requested.mjs';
import { createReviewRouter } from '../router.mjs';

const review = { url: 'http://localhost:19432/', id: 'pn-1', session: 's1', terminal: 't7', space: 'sp-one' };
test('a button’s review opens in the tab that button opened for the requesting agent', () => {
  assert.deepEqual(openArgs({ ...review, app: 'review', tabName: 'Annotate diff' }), {
    mod: 'plannotator-browser', app: 'review', for: 't7', space: 'sp-one', focus: false,
    title: 'Annotate diff', props: { url: 'http://localhost:19432/', session: 's1', review: 'pn-1' },
  });
});
test('a review the agent opens itself gets a new Plannotator tab', () => {
  const args = openArgs(review);
  assert.equal(args.app, undefined);
  assert.equal(args.reuse, 'none');
  assert.equal(args.focus, false);
  assert.equal(args.title, 'Plannotator');
  // Without its space, Herdr resolves the terminal id alone.
  assert.equal(openArgs({ ...review, space: undefined }).space, undefined);
});
test('review events, including button requests, route to background app opens', async () => {
  const namer = createRequestNamer();
  const calls = [];
  const router = createReviewRouter('s1', {
    open: async event => {
      calls.push(openArgs({ ...review, ...event }));
      return { kind: 'embedded', pane: event.id };
    },
    close: async () => {},
  });
  try {
    for (const [action, button] of [
      ['annotate', undefined], ['code-review', undefined], ['annotate-last', undefined],
      ['code-review', 'review'], ['annotate-last', 'last'],
    ]) {
      if (button) namer.expect(button);
      const event = namer.name({ ...review, id: `pn-${calls.length}`, piSessionId: 's1', action });
      router.opened(event);
      assert.equal((await router.request(event.url)).kind, 'embedded');
      const args = calls.at(-1);
      assert.equal(args.focus, false, action);
      assert.equal(args.app, button, action);
      if (!button) assert.equal(args.reuse, 'none', action);
    }
  } finally { await router.shutdown(); }
});
test('a closed review closes its tab only while the tab still shows it', () => {
  const ls = id => ({ spaces: [{ id: 's', tabs: [{ terminals: [], apps: [{ pane: 'p1', mod: 'plannotator-browser', app: 'review', props: { review: id } }] }] }] });
  assert.equal(showsReview(ls('pn-1'), 'p1', 'pn-1'), true);
  assert.equal(showsReview(ls('pn-2'), 'p1', 'pn-1'), false, 'a later review reused the tab');
  assert.equal(showsReview(ls('pn-1'), 'p9', 'pn-1'), false, 'the tab was closed');
});
