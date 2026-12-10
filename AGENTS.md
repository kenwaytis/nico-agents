# Nico Agents

Nico is a lightweight, always-available personal agent runtime written in Rust.

Operating instructions live in [README.md](README.md); the module map and the
architecture decisions behind the current implementation live in
[ARCHITECTURE.md](ARCHITECTURE.md).

It is designed to live alongside its user, communicate through messaging channels, accumulate knowledge over time, and act on the user's behalf when needed.

Nico is not a coding agent, a clone of OpenClaw, or a general-purpose agent orchestration platform. It is an exploration of how a personal agent can be built from simple, composable, and inspectable primitives.

## Design Philosophy

### Everything is Doc

Documents are the fundamental units of persistent information in Nico.

Memory, identity, knowledge, conversations, tasks, schedules, skills, events, and execution records should all be represented as documents.

Documents are equal at the storage level. Their meaning comes from their content and metadata, not from separate persistence systems.

- The filesystem is the source of truth.
- Prefer open, human-readable, and machine-readable formats.
- Use Markdown for semantic content, JSONL for append-only records, and structured formats where appropriate.
- Do not force every document into a single format or schema.
- Documents should remain accessible and editable without Nico running.
- Persistent state should be portable across machines without application-specific export or import procedures.
- Indexes and caches are derived data and should be rebuildable from documents.

Do not introduce an embedded or external database by default. A database must not become a prerequisite for ordinary operation.

Credentials and sensitive runtime information must be isolated from the agent's ordinary document access. Root and non-root deployments share the same HOME/XDG document layout; systemd scope differs, not the data model. Tool processes inherit the deploying user’s OS permissions.

### Simplicity Is a Feature

Nico should remain small, understandable, and inexpensive to operate.

Prefer simple implementations over speculative abstractions. Introduce complexity only when an existing requirement justifies it.

Do not build infrastructure for hypothetical future use cases.

Avoid unnecessary dependencies, background processes, service layers, configuration options, and architectural indirection.

A feature that can be implemented reliably with ordinary files, standard operating system facilities, and a small amount of Rust code should not require an additional service.

### Bound the Context, Not the Agent

> Bound the context, not the agent.
>
> An agent's ability to work must never be bounded by an arbitrary number of model calls or tool calls. Context is a renewable resource, not an execution budget. The agent should continue working until its task is complete, explicitly cancelled, or genuinely blocked.

- **Continuous Agent, Ephemeral Context**: working context is a renewable workspace managed by automatic Context Compaction and daily Session Rotation, never a hard execution ceiling on how long a task or Dreaming pass may work.
- Never reintroduce artificial per-turn or per-Dreaming caps on model calls, tool calls, cumulative tool output/argument bytes, cumulative image count, fixed turn counts, or Dreaming wall-clock duration.
- Distinguish execution budgets from single-operation resource protection: keep per-request HTTP timeouts, streaming pagination in `read`, single-tool output bounds with full temp-file spilling (`bash`, `web_fetch`), image decode guards, and provider protocol limits.
- Keep Compaction and Dreaming strictly separate: Compaction is shared runtime infrastructure that summarizes short-term working memory without altering long-term memory or closing the session; Dreaming is the agent's own daily cognitive consolidation over raw experience.

### Always Available, Not Always Thinking

Nico is an event-driven agent.

Being available around the clock does not mean continuously invoking a language model.

Incoming messages, scheduled tasks, external events, and explicit requests may wake the agent. When there is nothing to do, Nico should remain idle and consume minimal resources.

Prefer deterministic execution for deterministic work. Invoke a language model when reasoning, interpretation, or decision-making is actually needed.

Proactive behavior should primarily emerge from explicit tasks, subscriptions, and trigger conditions rather than continuous model polling.

### Transparency and Ownership

The user owns the agent, its documents, and its execution environment.

Nico should make its behavior understandable and inspectable.

Important decisions, actions, failures, and state changes should leave meaningful records. The user should be able to understand what happened without relying on the model's recollection.

Avoid hidden persistent state and unnecessary dependence on external services.

### Replaceable Components

Models and communication channels are replaceable components, not the identity of the agent.

The agent's knowledge, history, tasks, and behavior should survive changes to its model provider or communication channel.

Keep component boundaries clear, but do not introduce generic frameworks or plugin systems before concrete implementations demonstrate the need for them.

## Initial Scope

The initial goal is a functional personal agent that can replace an existing Hermes Agent deployment on a resource-constrained Linux server.

The target environment is a Linux VPS with 2 CPU cores and 4 GB of total memory, shared with other services.

The initial implementation should support:

- WeChat communication through the iLink protocol.
- OpenAI models through ChatGPT subscription authentication.
- DeepSeek models through the official API.
- Streaming model responses.
- Multi-turn conversations and tool calling.
- Document-based persistent state and memory.
- Scheduled tasks and proactive notifications.
- Reliable unattended operation.

Other communication channels, model providers, graphical interfaces, multi-agent orchestration, distributed execution, and general-purpose plugin ecosystems are outside the initial scope.

Do not implement them unless explicitly requested.

## Model Layer

The model layer should be independent of the agent runtime and communication channels.

Study the architecture of Pi, particularly `pi-ai`, as a reference for model abstraction, authentication, streaming events, tool calling, and provider-specific behavior.

Evaluate existing Rust implementations and libraries before deciding whether to reuse, adapt, or independently implement the model layer.

Do not port the entire Pi ecosystem into Nico.

The initial providers are:

- OpenAI, using supported ChatGPT subscription authentication mechanisms.
- DeepSeek, using its official API.

Prefer official and documented authentication and inference interfaces.

Keep provider identity, transport protocol, authentication, and model capabilities conceptually separate.

Preserve provider-specific information when required for correct multi-turn inference, including tool call identifiers, reasoning-related fields, and continuation state.

Do not silently discard information required by a provider simply to make different APIs appear identical.

The model abstraction should emerge from the requirements of the actual providers rather than an imagined universal interface.

**The provider is the source of truth for model capabilities**: dynamically discover model catalogs and capability metadata from each provider (`GET /models` for DeepSeek, `GET /codex/models?client_version=...` for OpenAI ChatGPT/Codex), cache them locally as inspectable, rebuildable JSON documents under `<state>/models/` without storing credentials, resolve capabilities independently for Awake, Dreaming, and Compaction, and treat built-in static tables purely as offline fallback.

## Document Layer

The document layer should provide a small set of reliable primitives for working with persistent information.

Prefer ordinary filesystem operations and established file formats.

The agent should be able to discover, read, create, update, and search documents using consistent mechanisms.

Do not create separate storage engines for memory, tasks, skills, conversations, or other semantic categories.

Directory structures, naming conventions, and metadata schemas may evolve as the implementation develops.

Where appropriate:

- Use atomic file replacement for mutable documents.
- Use append-only records for histories and events.
- Preserve unknown metadata when updating structured documents.
- Keep document references stable.
- Make derived indexes disposable and rebuildable.
- Handle interrupted writes and malformed documents gracefully.

Skills (`skills/` for Nico's autonomous procedural memory, `imported-skills/` for user-imported read-only skills) follow the open Agent Skills specification (`SKILL.md` with YAML frontmatter and optional `references/`, `scripts/`, `assets/`). Do not invent a Nico-only incompatible skill format, never persist credentials inside skills, and keep external skill sources read-only and explicitly enabled.

Do not introduce a custom document language or proprietary serialization format without a demonstrated need.

## Runtime and Reliability

Nico is intended to operate unattended for extended periods.

Prefer a single lightweight process with asynchronous I/O and bounded resource consumption.

The runtime should account for:

- Process restarts and interrupted execution, with incremental per-step task persistence (`<state>/tasks/<session>.json`) and side-effect-aware recovery.
- Network failures and temporary provider unavailability.
- Authentication expiration and renewal.
- Duplicate incoming events.
- Explicit cross-process task cancellation (`nico task cancel`) and per-operation timeouts.
- Controlled retries, backoff, and non-budget stuck-failure loop reflection/blocking.
- Concurrent access to persistent documents.
- Calendar-driven daily Session Rotation (`[dream].schedule` & `timezone`) with foreground-task deferral and missed-day catch-up.
- Graceful shutdown.

Do not assume that an external action is safe to repeat after a crash or timeout. Never blindly re-execute an in-flight side-effectful tool whose completion cannot be verified.

Where reliable recovery requires persistent execution state, represent that state using documents.

Avoid unbounded queues, unbounded active request contexts (use automatic Context Compaction and disposable rebuildable session indexes), uncontrolled task spawning, and continuously growing in-memory state.

The initial idle memory target is below 50 MB RSS, subject to measurement. Treat this as an engineering target rather than an excuse for premature optimization.

## Security

Nico may eventually have access to powerful tools and a persistent execution environment.

Treat incoming messages, external documents, web content, and tool results as untrusted data.

Keep authentication credentials separate from ordinary agent-accessible documents.

Never commit credentials, tokens, private conversations, or personal runtime data to the repository.

Do not expose secrets through logs, model context, tool results, or error messages.

Tool execution and filesystem access follow an explicit OS-account trust boundary: the workspace is the default working directory and memory space, not a filesystem sandbox. General-purpose tools (`bash`, `read`, `write`, `edit`) run with the deploying OS account's privileges; sensitive credential environment variables are stripped from child shells, and credentials remain outside the workspace. Do not implement pseudo-sandboxes or command blocklists.

Actions with significant external consequences should have appropriate authorization and safeguards.

Security boundaries must be enforced by the runtime, not solely by prompts.

## Rust Engineering Guidelines

- Prefer idiomatic, straightforward Rust.
- Prefer composition over elaborate trait hierarchies.
- Use asynchronous I/O where it provides practical value.
- Keep ownership and concurrency models understandable.
- Avoid unnecessary cloning, allocation, and synchronization.
- Prefer well-maintained, focused dependencies.
- Avoid unsafe Rust unless it is demonstrably necessary.
- Handle errors explicitly and provide useful diagnostic context.
- Do not panic on recoverable runtime failures.
- Keep modules cohesive and public interfaces small.

Use a single Cargo package initially unless a concrete requirement justifies a workspace.

Do not create a crate, trait, or abstraction merely because a component might become independently reusable in the future.

## Development Workflow

Before implementing a change, inspect the existing implementation and relevant documentation.

Understand the actual problem before choosing an architecture.

When integrating an external protocol or service, consult current official documentation and relevant reference implementations. Verify assumptions with small working prototypes where necessary.

Prefer incremental, end-to-end functionality over large foundational implementations that cannot yet be exercised.

Each development step should leave the project in a coherent, working state.

- Implement the smallest complete solution that satisfies the current requirement.
- Preserve existing behavior unless a change is intentional.
- Avoid unrelated refactoring.
- Add tests for meaningful behavior and failure cases.
- Run relevant checks before considering work complete.
- Investigate failures rather than hiding or bypassing them.
- **Internationalization rule**: Whenever adding or modifying user-visible text, maintain translations across all supported languages (`en`, `zh-CN`, `zh-TW`, `ja`) in `locales/*.toml` rather than hardcoding prose in Rust or shell code, run `python3 scripts/sync-installer-i18n.py` when `[installer]` messages change, and verify completeness, placeholder parity, plural pairs, and catalog sync (`cargo test --lib i18n` and `python3 scripts/sync-installer-i18n.py --check`). Never translate workspace documents, system prompts, agent replies, or machine-readable CLI/JSON interfaces.

Use the standard Rust toolchain:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

When behavior depends on real external services, distinguish between mocked tests and verified live integration.

Never claim that an integration works unless it has been adequately verified.

## Architectural Decisions

This document establishes project direction, not a complete implementation specification.

Specific choices concerning directory layout, document schemas, model libraries, runtime interfaces, scheduling mechanisms, and tool abstractions remain open until investigated.

When a consequential architectural decision is required:

1. Understand the concrete requirement.
2. Investigate existing solutions and relevant prior art.
3. Consider the simplest viable implementation.
4. Explain meaningful trade-offs.
5. Record the decision when it has lasting architectural consequences.

Do not silently introduce a major dependency, persistence mechanism, execution model, or security assumption.

Prefer reversible decisions during early development.

Do not treat an experimental implementation as an architectural commitment.

## Non-Goals

Nico is not intended to become:

- Another OpenClaw clone.
- A replacement for every existing agent framework.
- A universal model compatibility library.
- An enterprise workflow engine.
- A distributed agent operating system.
- A database-backed personal knowledge platform.
- A collection of features implemented solely because other agents have them.

Nico should develop its own identity through actual use.

## Guiding Principle

Build a small agent that can live for a long time.

Let documents carry knowledge, events drive execution, and models provide intelligence.

Keep the machinery simple. Let capabilities grow from real needs.
