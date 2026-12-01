// Host prepends `const __pierdrInitialState = <JSON>;` before this script.
// IPC protocol (JSON strings): {type:'saveState', value:<JSON>},
// {type:'height', height:<CSS pixels>}, and
// {type:'wheel', deltaX:<number>, deltaY:<number>, deltaMode:0|1|2,
//  clientX:<number>, clientY:<number>}.
// The host must validate every message; page scripts can send IPC themselves.
(() => {
  const postMessage = window.ipc.postMessage.bind(window.ipc);
  const send = (message) => postMessage(JSON.stringify(message));
  const copyJson = (value) => {
    const encoded = JSON.stringify(value);
    if (encoded === undefined) throw new TypeError('Page state must be a JSON value');
    return JSON.parse(encoded);
  };
  let state = copyJson(__pierdrInitialState);

  window.pierdr = Object.freeze({
    saveState(value) {
      const next = copyJson(value);
      const message = JSON.stringify({ type: 'saveState', value: next });
      if (new TextEncoder().encode(message).length > 1024 * 1024) {
        throw new RangeError('Page state exceeds the host message limit');
      }
      postMessage(message);
      state = next;
    },
    loadState() {
      return copyJson(state);
    },
  });

  let lastHeight = -1;
  const reportHeight = () => {
    const root = document.documentElement;
    const body = document.body;
    // The root's scrollHeight is at least the viewport height. Measuring the
    // body separately lets a short page shrink instead of reporting its slot.
    const bodyHeight = body
      ? body.getBoundingClientRect().top + window.scrollY
        + Math.max(body.scrollHeight, body.offsetHeight)
        + (parseFloat(window.getComputedStyle(body).marginBottom) || 0)
      : 0;
    const overflowHeight = root && root.scrollHeight > root.clientHeight ? root.scrollHeight : 0;
    if (!body && !overflowHeight) return;
    const height = Math.ceil(Math.max(0, bodyHeight, overflowHeight));
    if (height !== lastHeight) {
      lastHeight = height;
      send({ type: 'height', height });
    }
  };
  const resizeObserver = new ResizeObserver(reportHeight);
  let observedRoot = null;
  let observedBody = null;
  const observeDocument = () => {
    if (document.documentElement && document.documentElement !== observedRoot) {
      observedRoot = document.documentElement;
      resizeObserver.observe(observedRoot);
    }
    if (document.body && document.body !== observedBody) {
      observedBody = document.body;
      resizeObserver.observe(observedBody);
    }
    if (observedRoot) reportHeight();
  };
  new MutationObserver(observeDocument).observe(document, { childList: true, subtree: true });
  observeDocument();

  const canScroll = (element, deltaY, isRoot) => {
    if (!element || element.nodeType !== 1) return false;
    const overflow = window.getComputedStyle(element).overflowY;
    if (!['auto', 'scroll', 'overlay'].includes(overflow) && !(isRoot && overflow === 'visible')) return false;
    const maximum = element.scrollHeight - element.clientHeight;
    return maximum > 0 && (deltaY < 0 ? element.scrollTop > 0 : element.scrollTop < maximum);
  };
  window.addEventListener('wheel', (event) => {
    if (event.defaultPrevented || !event.cancelable || event.ctrlKey || !event.deltaY) return;
    const root = document.scrollingElement;
    for (const element of event.composedPath()) {
      if (element === root) continue;
      if (canScroll(element, event.deltaY, false)) return;
    }
    if (canScroll(root, event.deltaY, true)) return;
    event.preventDefault();
    send({ type: 'wheel', deltaX: event.deltaX, deltaY: event.deltaY, deltaMode: event.deltaMode,
      clientX: event.clientX, clientY: event.clientY });
  }, { passive: false });
})();
