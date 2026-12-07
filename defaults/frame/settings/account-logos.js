// Logos of the model providers in Account → Model providers. The marks are from Simple Icons (CC0 1.0, simpleicons.org),
// one-colour vectors that the window tints with the theme. A provider without one (OpenAI has none in the set, and
// Pi's catalog has providers nobody draws a mark for) gets a monogram of its initials instead. No Herdr imports.

// provider id -> file in logos/ (without .svg)
const LOGOS = {
  anthropic: "anthropic",
  "github-copilot": "githubcopilot",
  "cloudflare-ai-gateway": "cloudflare",
  "cloudflare-workers-ai": "cloudflare",
  deepseek: "deepseek",
  google: "googlegemini",
  "google-vertex": "googlecloud",
  huggingface: "huggingface",
  "kimi-coding": "kimi",
  moonshotai: "kimi",
  "moonshotai-cn": "kimi",
  meta: "meta",
  minimax: "minimax",
  "minimax-cn": "minimax",
  mistral: "mistralai",
  nvidia: "nvidia",
  openrouter: "openrouter",
  "qwen-token-plan": "qwen",
  "qwen-token-plan-cn": "qwen",
  "qwen-token-plan-individual": "qwen",
  "qwen-token-plan-individual-cn": "qwen",
  "vercel-ai-gateway": "vercel",
  xai: "x",
  xiaomi: "xiaomi",
  "xiaomi-token-plan-ams": "xiaomi",
  "xiaomi-token-plan-cn": "xiaomi",
  "xiaomi-token-plan-sgp": "xiaomi",
};

/** The icon name (for `I(name)`, relative to frame/settings) of a provider's logo, or null for the monogram. */
export function logoFor(providerId) {
  const file = Object.hasOwn(LOGOS, providerId) ? LOGOS[providerId] : null;
  return file ? `logos/${file}` : null;
}

export const LOGO_IDS = Object.keys(LOGOS);
