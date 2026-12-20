# Contract: sessions surface — logical session ledger (B3)

Version: 1. Scope: consuming `herdr-plugins.session/v1` through
`plugin_call` (ADR-0011 boundary, pinned at
`rebuildup/hoxay-plugins@9427010ce823ffa57047945ba1f9f4205fe184f8` on
`release-0-13-0`; the contract landed after the v0.9.0 pin used by the
other plugin surfaces and is unreleased at this writing). Upstream
spec: `hoxay-plugins/docs/contracts/session-v1.md` (program #472,
tickets #473–#479).

The plugin owns the **harness/provider/execution-independent logical
session ledger**: identity, native bindings, lineage (parent/fork),
execution observations, and external refs. It never owns PTYs,
agents, workspaces, or transcripts, and never requires herdr — the
ledger is a CLI + JSON + file store.

## Operations consumed

Commands are flat `plugin_call` command words; the plugin emits one
JSON document on stdout:

- `capability` → eager per-machine probe. Reports `contract`
  (`herdr-plugins.session/v1`), `version`, `commands`,
  `mutation_commands`, limits (`max_bindings_per_session`, etc.) and
  `herdr_required: false`.
- `list [--limit N] [--status S] [--external K=V ...]
  [--binding NS=REF ...]` → compact summary rows (`id`, `status`,
  `revision`, `origin`, `parent`, `created_at`, `updated_at`,
  `bindings`/`executions` counts, `last_runtime`) plus `total`. This
  surface calls `list --limit 500` (the CLI clamp) eagerly per
  machine; the reverse-lookup filters (`--external`, `--binding`)
  landed for Agent Router/plugin consumers and are not used here.
- `show <session-id>` → full record (`objective`, `parent`,
  `bindings[]`, `executions[]`, `external_refs[]`) plus a `resolution`
  block that reports binding conflicts and always marks native
  liveness `unchecked` — the layer never verifies whether the native
  session still exists. Fetched lazily per expanded row.

The store requires `capability`, `list`, and `show` in `commands`.

## Mutations consumed (hoxay#990)

`SESSIONS_MUTATION_COMMANDS` allows exactly `close` and `fork` —
the safe human subset. `sessionsSupportsMutation` still fails closed
unless the local allowlist, the plugin's `mutation_commands`, and
`commands` all agree, so older plugin builds render read-only.

- `close <id> --expected-revision N [--note]` — terminal status via a
  confirm dialog. The revision comes from the expanded `show` record;
  a `stale_revision`/`session_closed` rejection reloads the detail and
  list instead of retrying blind.
- `fork <id> [--relationship fork|branch|continue] [--note]` — mints a
  child session; the parent record is not mutated and the child
  inherits no bindings.

## Operations NOT consumed

- Mutations: `create`, `adopt`, `bind`, `observe`, `transfer`.
  The GUI has no honest runtime/surface context to record an
  execution or native binding, and adoption flows belong to the Agent
  Router — these stay CLI/agent-side.
- `history` — the derived chronological view; `show` already carries
  the bindings/executions the surface renders.
- `continue-plan` — resume instructions are consumed by the Agent
  Router, not rendered today.

## Navigation semantics

A binding whose `session_namespace` starts with
`herdr.agent_session:` was adopted from a live herdr agent session;
its `session_ref` is the composite `agent:kind:value` (the same triple
as snapshot `AgentSessionInfo`). When the host snapshot still
contains an agent/pane with that triple, the row offers an "Open
pane" jump through `selectWorkspace` + `pane.focus` — the same path
as the goto picker. Unresolvable bindings render read-only with
"native session not found"; the logical layer's `unchecked` liveness
is surfaced honestly rather than treated as dead.

Non-herdr namespaces (`conversations:<provider>`,
`agent_router.*`-style external refs, `provider_session` bindings into
harness stores) render as data only — resolving them is each
consumer's own contract.

## Error honesty

- Plugin boundary taxonomy is shared (`pluginErrors.ts`):
  not_installed / disabled / incompatible / unreachable stay
  distinct; plugin-side `kind` values stay `error` with verbatim
  detail.
- A `list` failure keeps the machine `ready` with `listError` set and
  the previous rows — a transient outage never un-renders the
  surface. A malformed document is `request failed`, never an empty
  success.
- `show` failures are per-row error states, not surface failures.
- `total` vs rendered rows is shown verbatim when the page bound
  truncates (`total > sessions.length`).

## Freshness

Same as usage.ts: refresh on session-snapshot pushes (debounced,
15s per-machine floor — plugin CLIs spawn per refresh), on machine
`online`, and on machine set changes. `show` detail entries are
dropped when their machine leaves.
