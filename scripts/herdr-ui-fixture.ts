import typeFixture from "../docs/fixtures/typography.json";

// Model legacy layout measurements on the 14 DIP design base.
export const defaultUiFontPixels = 14;

export const herdrUi = {
  typography: (key?: string) => {
    const snapshot = typeFixture.snapshot;
    if (key === undefined) return snapshot;
    if (key === "weights") return snapshot.weights;
    return snapshot.roles[key as keyof typeof snapshot.roles];
  },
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
