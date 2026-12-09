import typographyFixture from "../docs/fixtures/typography.json";

// Model the herdr sizing exports at the default UI font size (10.5 pt).
export const defaultUiFontPixels = 14;

export const herdrUi = {
  typography: () => typographyFixture.snapshot,
  uiText: Object.freeze({
    caption: "0.75rem",
    secondary: "0.875rem",
    body: "1rem",
    heading: "1.125rem",
    title: "1.375rem",
  }),
  uiSize: (designPx: number) => `${designPx / defaultUiFontPixels}rem`,
  uiPixels: (designPx: number) => designPx,
};
