(theme => {
  const marker = "data-herdr-live-theme";
  const quoteFamily = name => '"' + CSS.escape(name) + '"';
  const face = (role, fallback) => {
    const asset = Object.hasOwn(theme.bundledFaces, role.family) && theme.bundledFaces[role.family];
    return `
      font-family: ${quoteFamily(asset ? "Herdr Live " + asset : role.family)}, ${fallback};
      font-size: ${role.sizeDip * theme.zoom}px;
      font-weight: ${role.weight};
      ${role.lineHeight === null ? "" : `line-height: ${role.lineHeight};`}
    `;
  };
  const sans = "system-ui, sans-serif"; // CSS generic fallbacks, not a local font choice
  const mono = "monospace";
  const bundled = Object.values(theme.bundledFaces).map(asset => `
    @font-face {
      font-family: ${quoteFamily("Herdr Live " + asset)};
      src: url("/assets/${asset}.ttf") format("truetype");
      font-weight: ${theme.faceWeightRange};
      font-display: swap;
    }
  `).join("");
  const css = `
@layer {
  ${bundled}
  :where(html) {
    background-color: ${theme.background};
    color: ${theme.foreground};
    color-scheme: ${theme.dark ? "dark" : "light"};
    ${face(theme.body, sans)}
    accent-color: ${theme.accent};
    scrollbar-color: ${theme.dim} ${theme.background};
  }
  :where(h1) { ${face(theme.h1, sans)} }
  :where(h2) { ${face(theme.h2, sans)} }
  :where(h3, h4, h5, h6) { ${face(theme.h3, sans)} }
  :where(b, strong) { font-weight: ${theme.strongWeight}; }
  /* Inline code must not contribute a second line box to the host paragraph. */
  :where(code, kbd, samp) { ${face(theme.inlineCode, mono)} line-height: 0; }
  :where(strong, b) :where(code, kbd, samp) { font-weight: ${theme.strongWeight}; }
  :where(pre) { ${face(theme.blockCode, mono)} }
  :where(pre code, pre kbd, pre samp) { font: inherit; }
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
