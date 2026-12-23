import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { loadPlugins } from "../lib/plugins";
import { AgentIcon } from "./AgentIcon";

vi.mock("../lib/api", () => ({
  api: {
    agentPlugins: vi.fn(async () => [
      {
        id: "toy-logo",
        name: "Toy Logo",
        custom: false,
        icon: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="currentColor"/></svg>',
        logo: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="black"/></svg>',
      },
      {
        id: "toy-mask",
        name: "Toy Mask",
        custom: false,
        icon: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="12" height="12" x="2" y="2" fill="currentColor"/></svg>',
      },
    ]),
  },
}));

describe("AgentIcon", () => {
  it("renders plugin.logo as an img with accessible alt text matching title", async () => {
    await loadPlugins();
    const withTitle = renderToStaticMarkup(<AgentIcon kind="toy-logo" size={18} title="Toy Logo" />);
    expect(withTitle).toContain("<img");
    expect(withTitle).toContain('class="agent-icon agent-logo"');
    expect(withTitle).toContain('alt="Toy Logo"');
    expect(withTitle).toContain('title="Toy Logo"');
    expect(withTitle).toContain('src="data:image/svg+xml,');

    const withoutTitle = renderToStaticMarkup(<AgentIcon kind="toy-logo" />);
    expect(withoutTitle).toContain('alt=""');

    const masked = renderToStaticMarkup(<AgentIcon kind="toy-mask" title="Toy Mask" />);
    expect(masked).toContain('class="agent-icon agent-mask"');
    expect(masked).toContain('aria-label="Toy Mask"');
  });
});
