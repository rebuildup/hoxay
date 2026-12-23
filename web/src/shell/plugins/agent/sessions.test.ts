import { describe, expect, test } from "bun:test";

import type { SessionSnapshot } from "../../../../../shared/protocol.ts";
import {
  SESSIONS_CONTRACT_PREFIX,
  SESSIONS_MUTATION_COMMANDS,
  SESSIONS_PLUGIN_ID,
  classifySessionsError,
  herdrAgentSessionFromBinding,
  resolveSessionBindingTarget,
  sessionDetailFromDoc,
  sessionShowArgs,
  sessionsCapabilityFromDoc,
  sessionsCloseArgs,
  sessionsForkArgs,
  sessionsListArgs,
  sessionsListFromDoc,
  sessionsSupports,
  sessionsSupportsMutation,
} from "./sessions.ts";

const CONTRACT = "herdr-plugins.session/v1";

describe("sessionsCapabilityFromDoc", () => {
  test("parses contract, version, commands, mutation_commands", () => {
    const cap = sessionsCapabilityFromDoc({
      contract: CONTRACT,
      version: "0.1.0",
      commands: ["capability", "list", "show", "create"],
      mutation_commands: ["create", "adopt", "close"],
    });
    expect(cap.contractOk).toBe(true);
    expect(cap.contract).toBe(CONTRACT);
    expect(cap.version).toBe("0.1.0");
    expect(cap.commands.has("list")).toBe(true);
    expect(cap.mutationCommands.has("adopt")).toBe(true);
  });

  test("foreign contract reports contractOk=false", () => {
    const cap = sessionsCapabilityFromDoc({ contract: "herdr-plugins.other/v9" });
    expect(cap.contractOk).toBe(false);
  });

  test("missing fields degrade to empty sets, never throw", () => {
    const cap = sessionsCapabilityFromDoc({});
    expect(cap.contractOk).toBe(false);
    expect(cap.commands.size).toBe(0);
  });
});

describe("sessionsListFromDoc", () => {
  test("parses summary rows and total", () => {
    const parsed = sessionsListFromDoc({
      contract: CONTRACT,
      command: "list",
      ok: true,
      sessions: [
        {
          id: "ses_01JABC",
          status: "active",
          revision: 3,
          origin: "adopt",
          parent: null,
          created_at: "2026-02-01T00:00:00.000Z",
          updated_at: "2026-02-02T00:00:00.000Z",
          bindings: 2,
          executions: 1,
          last_runtime: "herdr",
        },
        { id: "ses_02JDEF", status: "closed", revision: 1 },
      ],
      total: 2,
      generated_at: "2026-02-02T01:00:00.000Z",
    });
    expect(parsed).not.toBeNull();
    expect(parsed?.total).toBe(2);
    expect(parsed?.sessions).toHaveLength(2);
    const first = parsed?.sessions[0];
    expect(first?.id).toBe("ses_01JABC");
    expect(first?.status).toBe("active");
    expect(first?.bindings).toBe(2);
    expect(first?.executions).toBe(1);
    expect(first?.lastRuntime).toBe("herdr");
    expect(first?.parent).toBeNull();
    const second = parsed?.sessions[1];
    expect(second?.status).toBe("closed");
    expect(second?.origin).toBe("");
  });

  test("foreign contract rejects", () => {
    expect(sessionsListFromDoc({ contract: "herdr-plugins.handoff/v1", sessions: [] })).toBeNull();
  });

  test("malformed rows are skipped, not fatal", () => {
    const parsed = sessionsListFromDoc({
      contract: CONTRACT,
      sessions: [{ id: "ses_ok", status: "active" }, { nope: true }, "junk"],
      total: 3,
    });
    expect(parsed?.sessions).toHaveLength(1);
    expect(parsed?.sessions[0]?.id).toBe("ses_ok");
  });
});

describe("sessionDetailFromDoc", () => {
  const DOC = {
    contract: CONTRACT,
    command: "show",
    ok: true,
    session: {
      contract: CONTRACT,
      id: "ses_01JABC",
      revision: 4,
      status: "active",
      created_at: "2026-02-01T00:00:00.000Z",
      updated_at: "2026-02-02T00:00:00.000Z",
      origin: "adopt",
      objective: { refs: ["task-1"], note: "migrate ledger" },
      parent: { session_id: "ses_parent", relationship: "fork" },
      bindings: [
        {
          binding_id: "bnb_1",
          kind: "provider_session",
          session_namespace: "herdr.agent_session:host /tmp/herdr.sock",
          session_ref: "claude:session:uuid-1",
          run_ref: null,
          cwd: "/repo",
          first_seen_at: "2026-02-01T00:00:00.000Z",
          last_seen_at: "2026-02-02T00:00:00.000Z",
          status: "active",
          source: "adopted",
        },
        { binding_id: "bnb_bad" },
      ],
      executions: [
        {
          seq: 1,
          observed_at: "2026-02-01T01:00:00.000Z",
          runtime: "herdr",
          host: "macbook",
          surface: { kind: "pane", refs: { pane_id: "w1:p1" } },
          route: "route-a",
          generation: { agent_session: "claude:session:uuid-1", seq: 7 },
          external: [{ kind: "agent_router_attempt", value: "t1/a1" }],
          intent: "primary",
        },
      ],
      external_refs: [{ kind: "agent_router_task", value: "task-1" }],
    },
  };

  test("parses full session record", () => {
    const detail = sessionDetailFromDoc(DOC);
    expect(detail).not.toBeNull();
    expect(detail?.id).toBe("ses_01JABC");
    expect(detail?.objective.note).toBe("migrate ledger");
    expect(detail?.objective.refs).toEqual(["task-1"]);
    expect(detail?.parent?.sessionId).toBe("ses_parent");
    expect(detail?.parent?.relationship).toBe("fork");
    expect(detail?.bindings).toHaveLength(1);
    expect(detail?.bindings[0]?.sessionNamespace).toContain("herdr.agent_session:");
    expect(detail?.executions).toHaveLength(1);
    expect(detail?.executions[0]?.surface.refs["pane_id"]).toBe("w1:p1");
    expect(detail?.executions[0]?.generation?.agentSession).toBe("claude:session:uuid-1");
    expect(detail?.executions[0]?.external[0]?.kind).toBe("agent_router_attempt");
    expect(detail?.externalRefs[0]?.kind).toBe("agent_router_task");
  });

  test("foreign contract and missing session reject", () => {
    expect(sessionDetailFromDoc({ contract: "x/v1", session: {} })).toBeNull();
    expect(sessionDetailFromDoc({ contract: CONTRACT })).toBeNull();
  });
});

describe("gating", () => {
  const cap = sessionsCapabilityFromDoc({
    contract: CONTRACT,
    commands: ["capability", "list", "show"],
    mutation_commands: ["create", "close"],
  });
  const fullCap = sessionsCapabilityFromDoc({
    contract: CONTRACT,
    commands: ["capability", "list", "show", "close", "fork"],
    mutation_commands: ["create", "close", "fork"],
  });

  test("sessionsSupports reflects advertised commands", () => {
    expect(sessionsSupports(cap, "list")).toBe(true);
    expect(sessionsSupports(cap, "bogus")).toBe(false);
    expect(sessionsSupports(null, "list")).toBe(false);
    expect(sessionsSupports(undefined, "list")).toBeNull();
  });

  test("mutation gating requires allowlist ∩ mutation_commands ∩ commands (#990)", () => {
    expect(SESSIONS_MUTATION_COMMANDS).toEqual(["close", "fork"]);
    // Advertised but not allowlisted → refused.
    expect(sessionsSupportsMutation(cap, "create")).toBe(false);
    // Allowlisted + mutation-advertised but missing from `commands` → refused.
    const noCommands = sessionsCapabilityFromDoc({
      contract: CONTRACT,
      commands: ["capability", "list", "show"],
      mutation_commands: ["close", "fork"],
    });
    expect(sessionsSupportsMutation(noCommands, "close")).toBe(false);
    // Fully advertised → allowed.
    expect(sessionsSupportsMutation(fullCap, "close")).toBe(true);
    expect(sessionsSupportsMutation(fullCap, "fork")).toBe(true);
    // Mutation-advertised but command missing → refused.
    const partial = sessionsCapabilityFromDoc({
      contract: CONTRACT,
      commands: ["capability", "list", "show", "close"],
      mutation_commands: ["close", "fork"],
    });
    expect(sessionsSupportsMutation(partial, "fork")).toBe(false);
    expect(sessionsSupportsMutation(null, "close")).toBe(false);
    expect(sessionsSupportsMutation(undefined, "close")).toBeNull();
  });
});

describe("argv builders", () => {
  test("sessionsListArgs defaults to limit 500", () => {
    expect(sessionsListArgs()).toEqual(["list", "--limit", "500"]);
    expect(sessionsListArgs({ status: "active", limit: 50 })).toEqual([
      "list",
      "--limit",
      "50",
      "--status",
      "active",
    ]);
  });

  test("sessionShowArgs passes the id positionally", () => {
    expect(sessionShowArgs("ses_01JABC")).toEqual(["show", "ses_01JABC"]);
  });

  test("sessionsCloseArgs is CAS-guarded with optional note", () => {
    expect(sessionsCloseArgs("ses_01JABC", { expectedRevision: 7 })).toEqual([
      "close",
      "ses_01JABC",
      "--expected-revision",
      "7",
    ]);
    expect(
      sessionsCloseArgs("ses_01JABC", { expectedRevision: 7, note: "done" }),
    ).toEqual([
      "close",
      "ses_01JABC",
      "--expected-revision",
      "7",
      "--note",
      "done",
    ]);
  });

  test("sessionsForkArgs carries relationship and note", () => {
    expect(sessionsForkArgs("ses_01JABC")).toEqual(["fork", "ses_01JABC"]);
    expect(
      sessionsForkArgs("ses_01JABC", { relationship: "branch", note: "alt path" }),
    ).toEqual(["fork", "ses_01JABC", "--relationship", "branch", "--note", "alt path"]);
  });
});

describe("herdrAgentSessionFromBinding", () => {
  test("parses the adopt composite agent:kind:value", () => {
    expect(
      herdrAgentSessionFromBinding({
        sessionNamespace: "herdr.agent_session:host /tmp/herdr.sock",
        sessionRef: "claude:session:uuid-1",
      }),
    ).toEqual({ agent: "claude", kind: "session", source: "agent_session", value: "uuid-1" });
  });

  test("value may contain colons (paths/composite ids)", () => {
    const parsed = herdrAgentSessionFromBinding({
      sessionNamespace: "herdr.agent_session:h s",
      sessionRef: "codex:id:C:\\Users\\x\\sess",
    });
    expect(parsed?.agent).toBe("codex");
    expect(parsed?.kind).toBe("id");
    expect(parsed?.value).toBe("C:\\Users\\x\\sess");
  });

  test("non-herdr namespaces and malformed refs return null", () => {
    expect(
      herdrAgentSessionFromBinding({
        sessionNamespace: "conversations:claude",
        sessionRef: "a:b:c",
      }),
    ).toBeNull();
    expect(
      herdrAgentSessionFromBinding({
        sessionNamespace: "herdr.agent_session:h s",
        sessionRef: "nocolons",
      }),
    ).toBeNull();
    expect(
      herdrAgentSessionFromBinding({
        sessionNamespace: "herdr.agent_session:h s",
        sessionRef: "a:b:",
      }),
    ).toBeNull();
  });
});

describe("resolveSessionBindingTarget", () => {
  const snapshot = {
    agents: [
      {
        agent: "claude",
        agent_session: { agent: "claude", kind: "session", source: "x", value: "uuid-1" },
        agent_status: "idle",
        focused: false,
        pane_id: "w1:p1",
        revision: 1,
        tab_id: "w1:t1",
        terminal_id: "t1",
        workspace_id: "w1",
      },
    ],
    panes: [],
    layouts: [],
    tabs: [],
    workspaces: [],
    protocol: 1,
    version: "test",
  } as unknown as SessionSnapshot;

  const binding = {
    sessionNamespace: "herdr.agent_session:h s",
    sessionRef: "claude:session:uuid-1",
  };

  test("resolves a live agent_session to its pane target", () => {
    const target = resolveSessionBindingTarget("mac", binding, snapshot);
    expect(target).toEqual({
      machine: "mac",
      workspaceId: "w1",
      tabId: "w1:t1",
      paneId: "w1:p1",
      agentSession: { agent: "claude", kind: "session", source: "agent_session", value: "uuid-1" },
    });
  });

  test("returns null for non-herdr bindings, missing agents, absent snapshot", () => {
    expect(
      resolveSessionBindingTarget("mac", { sessionNamespace: "x:y", sessionRef: "a:b:c" }, snapshot),
    ).toBeNull();
    expect(
      resolveSessionBindingTarget(
        "mac",
        { sessionNamespace: "herdr.agent_session:h s", sessionRef: "claude:session:gone" },
        snapshot,
      ),
    ).toBeNull();
    expect(resolveSessionBindingTarget("mac", binding, null)).toBeNull();
    expect(resolveSessionBindingTarget("mac", binding, undefined)).toBeNull();
  });
});

describe("classifySessionsError", () => {
  test("boundary codes map to shared reasons", () => {
    expect(classifySessionsError({ code: "plugin_not_installed" }).reason).toBe("not_installed");
    expect(classifySessionsError({ code: "plugin_disabled" }).reason).toBe("disabled");
    expect(classifySessionsError({ code: "plugin_timeout" }).reason).toBe("unreachable");
    expect(classifySessionsError({ code: "plugin_incompatible" }).reason).toBe("incompatible");
  });

  test("plugin domain kinds stay error with verbatim detail", () => {
    const err = Object.assign(new Error("state corrupt"), { code: "plugin_error" });
    const classified = classifySessionsError(err);
    expect(classified.reason).toBe("error");
    expect(classified.detail).toContain("state corrupt");
  });
});

describe("plugin identity", () => {
  test("plugin id and contract prefix are the pinned contract", () => {
    expect(SESSIONS_PLUGIN_ID).toBe("rebuildup.sessions");
    expect(SESSIONS_CONTRACT_PREFIX).toBe("herdr-plugins.session/");
    expect(CONTRACT.startsWith(SESSIONS_CONTRACT_PREFIX)).toBe(true);
  });
});
