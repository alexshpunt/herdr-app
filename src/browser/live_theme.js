(theme => {
  const marker = "data-herdr-live-theme";
  const family = theme.font === "Geist"
    ? '"Herdr Live Geist"'
    : '"' + CSS.escape(theme.font) + '"';
  const css = `
@layer {
  @font-face {
    font-family: "Herdr Live Geist";
    src: url("/assets/geist.ttf") format("truetype");
    font-display: swap;
  }
  :where(html) {
    background-color: ${theme.background};
    color: ${theme.foreground};
    color-scheme: ${theme.dark ? "dark" : "light"};
    font-family: ${family}, system-ui, sans-serif;
    accent-color: ${theme.accent};
    scrollbar-color: ${theme.dim} ${theme.background};
  }
  :where(a:any-link) {
    color: ${theme.accent};
  }
  :where(button, input, select, textarea) {
    font: inherit;
  }
  :where(button, input:is(
    :not([type]), [type=text i], [type=search i], [type=email i],
    [type=tel i], [type=url i], [type=password i], [type=number i],
    [type=button i], [type=submit i], [type=reset i]
  ), select, textarea) {
    color: ${theme.foreground};
    background-color: ${theme.raised};
    border: 1px solid ${theme.input};
    border-radius: 6px;
    outline-color: ${theme.ring};
  }
  :where(button, input, select, textarea):where(:disabled) {
    opacity: 0.6;
  }
}
`;
  function install() {
    const head = document.head;
    if (!head) return false;
    let style = head.querySelector("style[" + marker + "]");
    if (!style) {
      style = document.createElement("style");
      style.setAttribute(marker, "");
      style.textContent = css;
      head.prepend(style);
    } else {
      style.textContent = css;
    }
    return true;
  }
  // With Wry's document-start injection, the parser may not have made a head
  // yet. Insert our first, anonymous layer before any authored style sheets.
  if (!install()) {
    const observer = new MutationObserver(() => {
      if (install()) observer.disconnect();
    });
    observer.observe(document, { childList: true, subtree: true });
  }
})
