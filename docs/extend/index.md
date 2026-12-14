# Extend Fusion

**You can add to Fusion without changing its core: a node, a flow, a plugin, some Python, or a client that talks to its API or MCP server.**

**What.** The places where your own code or another program plugs into the `fusion` binary, what each one is for, and which one to pick.

**Where.** Plugins live in `rust/plugins` (the sandbox, manifest and install) and in a folder of your own. The HTTP API's routes are wired in `rust/app/src/units/mod.rs` and answered mostly by `rust/reads`. The MCP server is `rust/mcp`. Built-in steps are in `rust/steps`.

**Why.** Fusion is one binary with no runtime to install (CLAUDE.md, non-negotiable 1). Cloud AI services come only as plugins (non-negotiable 2), and a new node needs only its own files and one registration line (non-negotiable 3). The extension points below keep those rules.

**How.** Everything that does work is a node on the flow engine. A plugin adds nodes that run in a WebAssembly sandbox inside the binary. Outside programs reach Fusion through the HTTP API, the read-only MCP server, or a webhook.

```mermaid
flowchart LR
  subgraph Outside["Outside the binary"]
    PF["Plugin folder"]
    Script["Script or agent"]
    MC["MCP client"]
    Svc["Outside service"]
    AI["AI endpoint"]
  end
  subgraph Bin["fusion binary"]
    API["HTTP API :8767"]
    MCP["MCP server :8769"]
    Hook["POST /hooks/id"]
    Eng["Flow engine"]
    Steps["Built-in nodes"]
    Box["WebAssembly sandbox"]
    Py["Python node"]
    LLM["AI client"]
  end
  PF -->|"plugin.yml and .wasm"| Box
  Script --> API
  MC --> MCP
  Svc --> Hook
  API --> Eng
  Hook --> Eng
  Eng --> Steps
  Eng --> Box
  Eng --> Py
  Steps --> LLM
  LLM -->|"Settings › AI"| AI
  Box -->|declared hosts only| Svc
```

*Plugins and Python run in the sandbox under the engine; scripts, agents and services come in through the API, MCP or a webhook.*

## The extension points

| Point | What you write | Where it plugs in | Code | Status |
|---|---|---|---|---|
| Built-in node | A Rust step and one registration line | The engine's step catalogue | `rust/steps`, `rust/flow` | ✅ built |
| Flow | A flow (JSON) made on the canvas or by hand | The engine; triggers start it | `rust/flow`, `rust/app/src/flows.rs` | ✅ built |
| Plugin node (WebAssembly) | `plugin.yml` and a `.wasm` module | A step `plugin.<id>.<node>` beside the built-in ones | `rust/plugins/src/wasm.rs`, `rust/plugins/src/folder.rs` | ✅ built |
| Plugin node (outside program) | `plugin.yml` with `exec` | Same, but runs only once the owner allows it | `rust/plugins/src/program.rs` | ⚙️ built, runs as the owner with no OS sandbox yet |
| Plugin hooks | `hooks` in `plugin.yml` | One flow per hook, off until turned on | `rust/plugins/src/folder.rs` | ✅ built |
| Compute plugin | A plugin node in the group `compute/train` or `compute/finetune` | Fine-tuning (`/api/tune`): Fusion calls the node itself, outside a flow | `rust/plugins/compute` | ✅ built (RunPod, AWS SageMaker, Lambda, Azure ML, OpenAI-compatible) |
| Python node | Pure Python in the `code.python` node | The same WebAssembly sandbox, CPython 3.12 for WASI | `rust/plugins/src/python.rs` | ⚙️ built; pure Python only, no network |
| HTTP API | Any HTTP client | `127.0.0.1:8767`, with Fusion's token | `rust/app/src/units/mod.rs`, `rust/reads` | ✅ built |
| MCP tools | An MCP client (Claude, ChatGPT, Cursor) | `/mcp` on `127.0.0.1:8769`, optional tunnel | `rust/mcp/src/tools.rs` | ✅ built, read-only |
| Webhooks | One HTTP call with the hook's token | `POST /hooks/<id>` starts, resumes or sends an event to a workflow | `rust/steps/src/hooks.rs`, `rust/app/src/guard.rs` | ✅ built |
| AI endpoint | A provider and address in Settings › AI | The AI client every model step uses | `rust/reads/src/llm.rs` | ✅ built |
| Plugin UI, themes, tasks, scoped API tokens | (ADR-027's plan) | | | 💡 planned only |

## Which one do I need?

| You want to... | Use | Read |
|---|---|---|
| Add a new kind of work that ships with Fusion | A built-in node | [Build a node](build-a-node.md), [Node reference](node-reference.md) |
| Chain existing nodes, run them on new files or on a schedule | A flow | [Build a flow](build-a-flow.md), [Hooks and triggers](../hooks-and-triggers.md) |
| Add a node without rebuilding Fusion, or share it with others | A plugin | [Build a plugin](build-a-plugin.md), [Plugin reference](plugin-reference.md) |
| Call a cloud service (an AI API, a GPU provider) from a flow | A plugin that declares its hosts | [Build a plugin](build-a-plugin.md) |
| Try a small transformation without a build step | The Python node (`code.python`) | [Node catalogue](../nodes/catalogue.md) |
| Drive Fusion from a script or agent on this computer | The HTTP API | [API and MCP](api-and-mcp.md) |
| Let an AI assistant search and read your archive | The MCP server | [API and MCP](api-and-mcp.md) |
| Let another service start or resume a workflow | A webhook | [Hooks and triggers](../hooks-and-triggers.md) |
| Use another model for summaries, Ask and graph work | A provider in Settings › AI | See below |

!!! note "Cloud AI is a plugin, never core"
    Built-in nodes run local models. A node that calls a cloud service is a plugin that names the hosts it reaches in `permissions.network`, and the owner sees them before it is installed. The compute plugins (ADR-041) are the worked examples. The one exception is the model endpoint in Settings › AI, which stays switchable between local and remote providers.

<details markdown="1">
<summary>AI endpoints in Settings › AI (1 minute)</summary>

The AI client (`rust/reads/src/llm.rs`) talks to any OpenAI-compatible endpoint and to Anthropic's Messages API. It reads these settings: `ai_provider`, `ai_base_url`, `ai_model`, `ai_api_key`, `ai_api_version`, `ai_timeout`, `ai_temperature`, `ai_max_tokens` and `ai_reasoning`.

| Provider (`ai_provider`) | Address it fills in | Key needed |
|---|---|---|
| `ollama` | `http://localhost:11434/v1` | No |
| `lmstudio` | `http://localhost:1234/v1` | No |
| `openai` | `https://api.openai.com/v1` | Yes |
| `anthropic` | `https://api.anthropic.com/v1` | Yes |
| `openrouter` | `https://openrouter.ai/api/v1` | Yes |
| `azure` | Yours (`https://<resource>.openai.azure.com/...`) | Yes |
| `custom` | Yours (llama.cpp's server, vLLM, Groq...) | Depends |

This is a setting, not an extension point you code against: to add a new kind of AI service, write a plugin. Paid calls go through the AI budgets ([AI budgets](../user/ai-budgets.md)).

</details>

<details markdown="1">
<summary>How plugin nodes become steps (1 minute)</summary>

- Fusion reads `<home>/plugins/<id>/` and the folders linked in `<home>/plugins.json` when the flow runner starts (`rust/plugins/src/home.rs`).
- Each node becomes a `fusion_flow::contract::ExecStep` with the kind `plugin.<plugin id>.<node id>`. It schedules, retries, memoizes, cancels and waits (`pending`) the same way a built-in step does.
- The node's `role` decides what Fusion keeps from its reply (facts, files, texts, found resources, made things). A plugin never writes the catalogue itself; the engine does.
- On the canvas a plugin node is listed under its `group`, or `plugins/<role>` when the manifest gives none.

</details>

## See also

- [Build a plugin](build-a-plugin.md): a tutorial with the real `hello` example.
- [Plugin reference](plugin-reference.md): every manifest field, the sandbox and secrets.
- [API and MCP](api-and-mcp.md): the HTTP API, the MCP server, OAuth and webhooks in.
- [Build a node](build-a-node.md), [Node reference](node-reference.md), [Build a flow](build-a-flow.md).
- [Hooks and triggers](../hooks-and-triggers.md), [Workflows](../workflows.md), [Approvals](../approvals.md).
