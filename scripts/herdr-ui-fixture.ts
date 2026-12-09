import typeFixture from "../docs/fixtures/typography.json";

// Model legacy layout measurements on the 14 DIP design base.
export const defaultUiFontPixels = 14;

const snapshot = typeFixture.snapshot;
type Key = keyof typeof snapshot.roles;

function typography(): typeof snapshot;
function typography(key: "weights"): typeof snapshot.weights;
function typography<K extends Key>(key: K): (typeof snapshot.roles)[K];
function typography(key?: Key | "weights") {
  if (key === undefined) return snapshot;
  if (key === "weights") return snapshot.weights;
  return snapshot.roles[key];
}

export const herdrUi = {
  typography,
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
