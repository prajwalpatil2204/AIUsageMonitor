import { describe, it, expect, afterEach, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { SessionsPage, SESSION_LIMIT, buildToolOptions } from "./Sessions";
import { api } from "../services/ipc";
import type { SessionRow } from "../types";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const recent = new Date().toISOString();

const rows: SessionRow[] = [
  {
    sessionId: "s-claude",
    toolId: "claude-code",
    toolName: "Claude Code",
    providerId: "anthropic",
    project: "proj-alpha",
    title: "Claude session",
    startedAt: recent,
    lastActivityAt: recent,
    models: ["claude-opus-4-5"],
    requests: 3,
    totalTokens: 12_000,
    estimatedCostUsd: 0.12,
    unpricedRequests: 0,
  },
  {
    sessionId: "s-opencode",
    toolId: "opencode",
    toolName: "OpenCode",
    providerId: "openrouter",
    project: "proj-beta",
    title: "OpenCode session",
    startedAt: recent,
    lastActivityAt: recent,
    models: ["deepseek/deepseek-v3"],
    requests: 5,
    totalTokens: 20_000,
    estimatedCostUsd: 0.03,
    unpricedRequests: 0,
  },
];

describe("buildToolOptions", () => {
  it("uses human names as labels and keeps each tool once", () => {
    expect(
      buildToolOptions([
        { toolId: "opencode", toolName: "OpenCode" },
        { toolId: "claude-code", toolName: "Claude Code" },
        { toolId: "opencode", toolName: "OpenCode" },
      ]),
    ).toEqual([
      { value: "claude-code", label: "Claude Code" },
      { value: "opencode", label: "OpenCode" },
    ]);
  });

  it("falls back to the tool id when no name is supplied", () => {
    expect(buildToolOptions([{ toolId: "codex-cli", toolName: "" }])).toEqual([
      { value: "codex-cli", label: "codex-cli" },
    ]);
  });
});

describe("SessionsPage tool filter", () => {
  it("keeps every tool option after filtering and shows tool names, not ids", async () => {
    const sessionsSpy = vi
      .spyOn(api, "sessions")
      .mockImplementation(async (toolId: string | null) =>
        toolId ? rows.filter((r) => r.toolId === toolId) : rows,
      );

    render(<SessionsPage />);

    // Wait for the first load.
    expect(await screen.findByText("Claude session")).toBeInTheDocument();
    expect(screen.getByText("OpenCode session")).toBeInTheDocument();

    const select = screen.getByLabelText("Filter by tool") as HTMLSelectElement;
    const labels = Array.from(select.options).map((o) => o.textContent);
    expect(labels).toEqual(["All tools", "Claude Code", "OpenCode"]);
    const values = Array.from(select.options).map((o) => o.value);
    expect(values).toEqual(["all", "claude-code", "opencode"]);

    // Filter to one tool: the row list narrows, but both tools stay selectable
    // and are still labelled with their human names.
    fireEvent.change(select, { target: { value: "claude-code" } });
    await waitFor(() => expect(screen.queryByText("OpenCode session")).not.toBeInTheDocument());
    expect(screen.getByText("Claude session")).toBeInTheDocument();

    const afterLabels = Array.from(select.options).map((o) => o.textContent);
    expect(afterLabels).toEqual(["All tools", "Claude Code", "OpenCode"]);

    // The list is fetched with the larger session limit.
    expect(sessionsSpy).toHaveBeenCalledWith(null, SESSION_LIMIT);
    expect(sessionsSpy).toHaveBeenCalledWith("claude-code", SESSION_LIMIT);
    expect(SESSION_LIMIT).toBe(500);
  });

  it("labels the sessions tile as Latest sessions when the limit is reached", async () => {
    const many: SessionRow[] = Array.from({ length: SESSION_LIMIT }, (_, i) => ({
      ...rows[0],
      sessionId: `s-${i}`,
      title: `Session ${i}`,
    }));
    vi.spyOn(api, "sessions").mockResolvedValue(many);

    render(<SessionsPage />);
    expect(await screen.findByText("Latest sessions")).toBeInTheDocument();
    expect(screen.queryByText("Session history")).toBeInTheDocument();
  });
});
