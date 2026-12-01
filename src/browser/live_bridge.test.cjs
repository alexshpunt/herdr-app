const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');

function page(initialState = null) {
  const messages = [];
  const listeners = {};
  const root = { nodeType: 1, scrollHeight: 600, clientHeight: 300, scrollTop: 0 };
  const document = { documentElement: root, scrollingElement: root, body: null };
  const window = {
    ipc: { postMessage: (message) => messages.push(JSON.parse(message)) },
    addEventListener: (type, callback) => { listeners[type] = callback; },
    getComputedStyle: (element) => {
      if (element.nodeType !== 1) throw new TypeError('Expected an Element');
      return { overflowY: element.overflowY ?? 'visible' };
    },
  };
  const context = {
    window, document, __pierdrInitialState: initialState, TextEncoder,
    ResizeObserver: class { observe() {} },
    MutationObserver: class { observe() {} },
  };
  vm.runInNewContext(readFileSync(require.resolve('./live_bridge.js'), 'utf8'), context);
  return { window, root, messages, listeners };
}

function wheel(listeners, deltaY, path = [], overrides = {}) {
  const event = {
    deltaX: 0, deltaY, deltaMode: 0, defaultPrevented: false, cancelable: true, ctrlKey: false,
    clientX: 37, clientY: 41,
    ...overrides,
    composedPath: () => path,
    preventDefault() { this.defaultPrevented = true; },
  };
  listeners.wheel(event);
  return event;
}

test('state survives recreation and is copied at the bridge boundary', () => {
  const first = page({ count: 1 });
  const restored = first.window.pierdr.loadState();
  restored.count = 2;
  assert.equal(first.window.pierdr.loadState().count, 1);
  first.window.pierdr.saveState(restored);
  restored.count = 3;
  const saved = first.messages.find((message) => message.type === 'saveState');
  assert.equal(saved.value.count, 2);
  assert.equal(page(saved.value).window.pierdr.loadState().count, 2);
  assert.throws(() => first.window.pierdr.saveState(undefined));
});

test('oversized state is rejected instead of appearing saved', () => {
  const { window } = page({ count: 1 });
  assert.throws(() => window.pierdr.saveState('x'.repeat(1024 * 1024)));
  assert.equal(window.pierdr.loadState().count, 1);
});

test('wheel stays in nested scrollable content until it reaches its boundary', () => {
  const { root, messages, listeners } = page();
  const nested = { nodeType: 1, overflowY: 'auto', scrollTop: 20, scrollHeight: 200, clientHeight: 100 };
  root.scrollTop = 300;
  assert.equal(wheel(listeners, 40, [nested, root]).defaultPrevented, false);
  assert.equal(messages.filter((message) => message.type === 'wheel').length, 0);
  nested.scrollTop = 100;
  assert.equal(wheel(listeners, 40, [nested, root]).defaultPrevented, true);
  assert.equal(messages.filter((message) => message.type === 'wheel').length, 1);
  assert.equal(wheel(listeners, -40, [nested, root]).defaultPrevented, false);
});

test('reports actual content height and forwards boundary wheel units', () => {
  const { root, messages, listeners } = page();
  assert.equal(messages.find((message) => message.type === 'height').height, 600);
  root.scrollTop = 300;
  const event = wheel(listeners, 120, [root]);
  assert.equal(event.defaultPrevented, true);
  const message = messages.find((message) => message.type === 'wheel');
  assert.equal(message.deltaY, 120);
  assert.equal(message.deltaMode, 0);
  assert.equal(message.clientX, 37);
  assert.equal(message.clientY, 41);
});

test('reports content smaller than the viewport instead of the viewport height', () => {
  const messages = [];
  const root = { nodeType: 1, scrollHeight: 420, clientHeight: 420 };
  const body = { nodeType: 1, scrollHeight: 180, offsetHeight: 180, getBoundingClientRect: () => ({ top: 8 }) };
  const document = { documentElement: root, scrollingElement: root, body };
  const window = {
    scrollY: 0,
    ipc: { postMessage: (message) => messages.push(JSON.parse(message)) },
    addEventListener() {},
    getComputedStyle: () => ({ marginBottom: '8px' }),
  };
  vm.runInNewContext(readFileSync(require.resolve('./live_bridge.js'), 'utf8'), {
    window, document, __pierdrInitialState: null,
    ResizeObserver: class { observe() {} }, MutationObserver: class { observe() {} },
  });
  assert.equal(messages.find((message) => message.type === 'height').height, 196);
});

test('non-elements in the composed path are ignored and zoom gestures stay in the page', () => {
  const { root, messages, listeners, window } = page();
  root.scrollTop = 300;
  const text = { nodeType: 3, scrollHeight: 100 };
  const document = { nodeType: 9, scrollHeight: 100 };
  const path = [text, root, document, window];
  assert.equal(wheel(listeners, 40, path, { ctrlKey: true }).defaultPrevented, false);
  assert.equal(messages.filter((message) => message.type === 'wheel').length, 0);
  assert.equal(wheel(listeners, 40, path).defaultPrevented, true);
  assert.equal(messages.filter((message) => message.type === 'wheel').length, 1);
});
