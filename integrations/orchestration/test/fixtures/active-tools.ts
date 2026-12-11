// Test-only probe: reports what Pi would declare to the model, from inside the turn.
import type { ExtensionAPI } from '@earendil-works/pi-coding-agent';
import { Type } from 'typebox';

export default function activeTools(pi: ExtensionAPI) {
  pi.registerTool({
    name: 'active_tools_probe', label: 'active tools probe', description: 'Lists the active and the registered tools.',
    parameters: Type.Object({}),
    async execute() {
      const active = pi.getActiveTools();
      const all = pi.getAllTools().map(tool => tool.name);
      return { content: [{ type: 'text', text: 'listed' }], details: { active, all } };
    },
  });
}
