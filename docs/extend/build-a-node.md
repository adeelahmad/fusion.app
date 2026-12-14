# Build a node

**A built-in node is one Rust struct with a spec and a `run`, plus one line that registers it; the engine, the canvas and the docs take it from there.**

**What.** A tutorial: write a new workflow node (a "step" in the code) from scratch, register it, test it, document it and run the gates. The worked example is a real node, **Links and addresses** (`text.links`), and the new node you build is a small sibling of it, **Hashtags** (`text.hashtags`).

**Where.** Built-in nodes live in the fusion-steps crate, `rust/steps/src/`. The contract they implement (`Step`, `StepSpec`, `Port`, `StepError`) is in fusion-flow, `rust/flow/src/step.rs`, `rust/flow/src/types.rs` and `rust/flow/src/error.rs`.

**Why.** Fusion's rule is "infrastructure before features": a new node needs nothing beyond its own code and one registration line (CLAUDE.md, non-negotiable 3). If your node needs a change anywhere else in the core, fix the abstraction first.

**How.** You describe the node once in a `StepSpec` (kind, version, role, ports, settings), implement `Step::run`, and add the node to its module's `steps()` list. The catalogue checks the spec, the engine schedules, memoizes, retries and commits, and the canvas builds the palette entry and the settings form from `GET /api/flows/steps`.

!!! note "Hashtags is a tutorial node"
    `text.hashtags` does not exist in the code. Everything it uses (`text_in`, `the_text`, `push_once`, `GROUP`, the test helpers) does, in `rust/steps/src/words.rs` and `rust/steps/src/tests/`. Its code is `text.links` changed as little as possible.

## The node lifecycle

```mermaid
flowchart TB
  subgraph Build["In the binary"]
    A["StepSpec and run"] --> B["words::steps()"]
    B --> C["fusion_steps::steps()"]
    C --> D["Catalog::register"]
    D --> E["Runner::start"]
  end
  subgraph Canvas["In the web app"]
    E --> F["GET /api/flows/steps"]
    F --> G["Palette and settings form"]
    G --> H["Flow saved"]
  end
  subgraph Run["In a run"]
    H --> I["Validate and compile"]
    I --> J{"Memo hit?"}
    J -- yes --> K["cached"]
    J -- no --> L["Step::run"]
    L --> M["Port and role check"]
    M --> N[("Catalogue commit")]
    K --> N
  end
```

*A node is checked when it is registered, listed for the canvas from the running catalogue, and checked again on every run before its outputs are kept.*

| Stage | What happens | Code | Status |
|---|---|---|---|
| Spec | Kind, version, title, doc, group, role, ports, settings schema, lane | `StepSpec` in `rust/flow/src/step.rs` | ✅ |
| Register | The module's `steps()` list, gathered by `fusion_steps::steps()`, then `Catalog::register`, which refuses a bad spec | `rust/steps/src/lib.rs`, `rust/flow/src/catalog.rs` | ✅ |
| App start | `fusion_steps::catalog()`, then the Python node, refine, mail, documents, learning and plugin nodes are added | `rust/app/src/flows.rs` | ✅ |
| Palette | `Catalog::describe` answers `GET /api/flows/steps`; the canvas groups steps by role, then by group | `web/src/flows/model.ts` (`loadSteps`), `web/src/flows/Palette.tsx` | ✅ |
| Settings form | Built from the spec's `params` JSON Schema | `web/src/flows/ParamsForm.tsx` | ✅ |
| Run | Readiness, memo lookup, `run`, the port check and the role check, then one catalogue commit | `rust/flow/src/sched.rs` | ✅ |
| Docs | `docs/nodes/steps.json` refreshed from a running app; `docs/nodes/catalogue.md` written from it | `rust/tools/nodes_doc.py` | ✅ |

## Before you start

- Read `MEMORY.md`, the plan's §0 and §13 (`rust/research/fusion-plan-2026-12-02.md`) and the newest paragraphs of `rust/HANDOFF.md`, as CLAUDE.md asks.
- Pick the module your node belongs in. Text nodes go in `rust/steps/src/words.rs`, picture nodes in `picture_ops.rs`, video nodes in `clips.rs`, sound nodes in `sound.rs`, control nodes in `control.rs`, and so on (`rust/steps/src/lib.rs` lists them all).
- Check the node isn't there already: `docs/nodes/catalogue.md` lists every step. ADR-087 split bundled nodes into small ones rather than adding near-copies.
- Check the node is allowed (see [What a node may not do](node-reference.md#what-a-node-may-and-may-not-do)): no new node infers emotion, age, gender or other personal traits from faces or voices, and built-in nodes run local models.
- Set up the environment: never use `/tmp`.

```sh
mkdir -p "$HOME/scratch/tmp" "$HOME/scratch/fixtures"
export TMPDIR=$HOME/scratch/tmp PARITY_FIXTURES=$HOME/scratch/fixtures
```

## The worked example: `text.links`

`text.links` reads a text and puts out the web addresses, email addresses and domains in it. It is small, has no model, and shows every part a node has. Its code is in `rust/steps/src/words.rs`.

<details markdown="1">
<summary>How text.links is defined, registered, typed, memoized, tested, documented and listed (3 minutes)</summary>

| Part | In `text.links` | Where |
|---|---|---|
| Pure function | `pub fn links(text: &str) -> LinksFound`: the logic with no engine types, so it is easy to test | `rust/steps/src/words.rs` |
| Struct | `pub struct Links { spec: StepSpec }`, with `Links::new()` building the spec and `Default` calling `new` | `rust/steps/src/words.rs` |
| Kind and version | `StepSpec::new("text.links", 1, Class::Cpu)` | same |
| Palette text | `.title("Links and addresses")`, `.doc(...)`, `.group(GROUP)` where `GROUP` is `"take-in/text"` | same |
| Role | `.role(Role::Extract)`: it may keep facts, derived files and text to index | same |
| Ports | In: `text_in()`, an optional `text` of type `Text`. Out: `urls`, `emails`, `domains`, each `Json` | same |
| Settings | `.params(json!({"type": "object", "properties": {}}))`: none | same |
| Memo | Left on (the `StepSpec::new` default): its outputs depend only on its inputs and settings | `rust/flow/src/step.rs` |
| Run | `the_text(&ctx, &inputs)?` (the `text` input, else the text found in the resource), then `links(...)`; keeps a `link` text to index and a `links` fact | `rust/steps/src/words.rs` |
| Registration | `Arc::new(Links::new())` in `words::steps()`, which `fusion_steps::steps()` extends with `out.extend(words::steps())` | `rust/steps/src/words.rs`, `rust/steps/src/lib.rs` |
| Unit test | `keywords_links_clean` calls `words::links(...)` directly | `rust/steps/src/tests/atoms.rs` |
| Step test | `text_nodes_read_their_input` runs the step with `run_step` on a copy of the fixture home | `rust/steps/src/tests/atoms.rs` |
| Pinned lists | Its kind in `the_built_in_steps_and_the_pipeline_flow`; its role in `every_built_in_step_has_its_role` | `rust/steps/src/tests/units.rs`, `rust/steps/src/tests/roles.rs` |
| Default flow | Node `links` in the built-in `text-analysis` flow, fed by `clean.text` | `text_analysis_json()` in `rust/steps/src/builtin.rs` |
| Docs | Its entry in `docs/nodes/steps.json` and its row in `docs/nodes/catalogue.md`; a row in `docs/nodes/analysis-atoms.md` | `docs/nodes/` |
| ADR | ADR-087 names it among the 22 analysis atoms | `rust/DECISIONS.md` |
| Palette | Under **Extract**, sub-group **Take in › Text**, shown as "Text → Json, Json, Json" | `web/src/flows/Palette.tsx` |

</details>

## Step 1: write the logic as a plain function

Keep the work in a function that knows nothing about the engine. It is the part you test most. This one sits in `rust/steps/src/words.rs`, after `text.links`, and reuses its `push_once` helper.

```rust
// ------------------------------------------------------------------------------------------------ text.hashtags

/// Hashtags (`#word`) in a text, lower case, each once, in order; shorter than `min_len` letters left out.
pub fn hashtags(text: &str, min_len: usize) -> Vec<String> {
    let mut found = Vec::new();
    for raw in text.split_whitespace() {
        let Some(rest) = raw.strip_prefix('#') else {
            continue;
        };
        let tag = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_lowercase();
        if tag.chars().count() >= min_len {
            push_once(&mut found, tag);
        }
    }
    found
}
```

## Step 2: describe the node with a `StepSpec`

A node is a struct that holds its spec. `StepSpec::new(kind, version, class)` gives the defaults (role `Derive`, no ports, no settings, memoized, not a gate); the builder methods set the rest.

```rust
/// `text.hashtags`: the hashtags in a text.
pub struct Hashtags {
    spec: StepSpec,
}

impl Hashtags {
    pub fn new() -> Hashtags {
        Hashtags {
            spec: StepSpec::new("text.hashtags", 1, Class::Cpu)
                .title("Hashtags")
                .doc(
                    "Finds the hashtags (#word) in a text (a post, an email, a screen recording's OCR), each once \
                     in lower case: kept as the fact hashtags.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(text_in())
                .output(Port::new("hashtags", PortType::Json).doc("[tag]"))
                .params(json!({"type": "object", "properties": {
                    "min_len": {"type": "integer", "minimum": 1, "maximum": 50, "default": 2,
                                "title": "Shortest tag (letters)"}
                }})),
        }
    }
}

impl Default for Hashtags {
    fn default() -> Hashtags {
        Hashtags::new()
    }
}
```

What each part does:

| Builder | What it sets | Rule |
|---|---|---|
| `StepSpec::new("text.hashtags", 1, Class::Cpu)` | Kind, version, lane | Kind: lower-case words of letters, digits, `_` and `-`, joined by dots (`kind_ok`). Version starts at 1. Lanes: `Gpu`, `Cpu`, `Io`, `Remote` |
| `.title`, `.doc` | The palette's name and help text | Plain English: say what it does and what it keeps |
| `.group("take-in/text")` | Where the palette lists it under its role | `top/sub`; known words are in `GROUP_WORDS` in `web/src/flows/model.ts`, others are capitalised |
| `.role(Role::Extract)` | What the core may keep from it | See [Roles](node-reference.md#roles) |
| `.input(...)`, `.output(...)` | Typed ports | Port names: a lower-case word of letters, digits and `_` (`port_name_ok`) |
| `.params(json!(...))` | The settings, as a JSON Schema object | The canvas builds its form from it; defaults are filled in before `run` |
| `.memo(false)` | Turns the memo off | Only for nodes that look elsewhere (the file system, the clock) or act. An `Output` node must set it |

The `Default` impl is there because clippy asks for one beside a public `new()` with no arguments, and every node in `words.rs` has it.

Other builder methods, used by bigger nodes: `.accepts(Predicate)` (which resources it takes), `.map_over(port)` (shards over a list input), `.batch(n)`, `.source_first(fact)`, `.retry(RetryPolicy)`, `.gate(true)` (a review node), `.remote(server)` and `.memory_mb(mb)`. The [node reference](node-reference.md) explains each.

## Step 3: implement `Step::run`

`Step` has one required method besides `spec`: `run`. It gets a `StepCtx` (the resource, the settings with defaults filled in, the run, the cancel token, a work folder, a progress callback, the checkpoint) and the `Inputs` the edges brought, and gives back `StepOutputs`.

```rust
#[async_trait::async_trait]
impl Step for Hashtags {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let min_len = usize::try_from(ctx.params.get("min_len").and_then(Value::as_u64).unwrap_or(2))
            .unwrap_or(2)
            .clamp(1, 50);
        let tags = hashtags(&the_text(&ctx, &inputs)?, min_len);
        let mut out = StepOutputs::default();
        if !tags.is_empty() {
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: json!({"hashtags": tags}),
                confidence: None,
            });
        }
        Ok(out.value("hashtags", json!(tags)))
    }
}
```

- **Values** go on output ports with `.value(port, v)`. A value on a port the spec doesn't declare fails the item for good ("it put out values on ports it doesn't have").
- **Catalogue writes** go in `facts`, `texts`, `derivatives`, `children`, `made` or `meta`. The node's role decides which are allowed (`Role::allows`); anything else fails the item with kind `role`.
- **Settings** come in `ctx.params` with the schema's defaults already filled in. Read them defensively anyway (`unwrap_or`, `clamp`), as `text.keywords` does.
- **Slow, blocking work** (a file, a model, a program) goes through `crate::meta::blocking(&ctx, move || ...)`, which runs it off the async threads and stops early when the item is cancelled.

The other `Step` methods have defaults you override only when needed: `ready` (say `Readiness::Blocked("ffprobe".into())` when a tool is missing, as `meta.probe` does), `lane` (a lane per server, as the LLM steps do), `memo_extra`, `memory_mb`, `shards` and `merge`.

## Step 4: fail without `unwrap` or `panic`

fusion-steps denies `clippy::unwrap_used`, `expect_used`, `panic`, `todo` and `unimplemented` outside tests (`rust/steps/src/lib.rs`). Return a `StepError` instead; its class tells the engine what to do next.

| Constructor | Use it when | What the engine does |
|---|---|---|
| `StepError::transient(msg)` | Something passing: a busy database, a timeout | Tries again after 60, 300 and 1800 s (±20%), then fails |
| `StepError::rate_limited(secs, msg)` | A server said Retry-After | Tries again after that long |
| `StepError::pending(secs, msg)` | Long work not finished yet | Calls again after `secs` with its checkpoint; no try counted |
| `StepError::permanent(msg)` | The input can't work: no text, a bad file | Fails; tried again only when asked or when the resource changes |
| `StepError::blocked(needs, msg)` | A tool, a server or the budget is missing | Waits; looked at again every 600 s and on a capability event |
| `StepError::cancelled()` | The cancel token fired | Cancels (or back to ready on a pause) |

Add a short kind with `.with_kind("no file")` and detail with `.with_detail(...)`. Real example from `text.embed` (`rust/steps/src/meaning.rs`):

```rust
let app = app_of(ctx.env).ok_or_else(|| {
    StepError::permanent("text.embed runs only in the app").with_kind("host")
})?;
```

A panic inside `run` is caught and counted as a crash; after two crashes the item fails for good. Don't rely on it: it is the engine's safety net, not an error path.

## Step 5: the memo key and versioning

The memo is on unless you turn it off. Before an item runs, the engine works out its key and looks it up; a hit is `cached` and `run` is not called. The key (ADR-025, `fusion_flow::memo::key`) is the SHA-256 of:

```text
<kind>|<version>|<params without defaults>|<input digests>|<shard>
```

- **Inputs** always include `@resource` (the file's SHA-256, or its content key) and a digest of each input an edge fed. So `text.hashtags` fed by `clean.text` gets a new key whenever the tidied text changes.
- **Params equal to their default are left out.** Adding a setting later with a default doesn't change old keys. Changing a default does change what the node does, so treat it as a version change.
- **Bump the version** (`StepSpec::new("text.hashtags", 2, ...)`) whenever the outputs change for the same inputs and settings: a bug fix in `hashtags()`, a new output, a changed default. Old memo rows then no longer match and the work is done again.
- **`memo_extra`**: if the outputs depend on something that is neither a setting nor an edge (a model chosen in Settings › AI, text read off the resource that can change while the file stays the same), return it from `Step::memo_extra`. `text.entities` does (`extra_for` in `rust/steps/src/llm.rs`).
- A flow node may pin a version (`"version": 1`); if the registered version differs, the flow shows a problem until it is updated.

## Step 6: the one registration line

Add the node to its module's list. In `rust/steps/src/words.rs`:

```rust
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Keywords::new()),
        Arc::new(Links::new()),
        Arc::new(Clean::new()),
        Arc::new(Sentiment::new()),
        Arc::new(Entities::new()),
        Arc::new(Hashtags::new()), // the new line
    ]
}
```

`fusion_steps::steps()` already has `out.extend(words::steps())`, so nothing else in the code changes: the catalogue, the API, the palette and the settings form pick it up. A node in a **new** module also needs `pub mod <module>;` and `out.extend(<module>::steps());` in `rust/steps/src/lib.rs`.

!!! warning "The tests pin every kind and role"
    Two tests list every built-in step on purpose, so a new or renamed kind is always a deliberate change. Add one line to each (Step 7). This is the only place outside your own code that changes.

## Step 7: tests

Tests live in `rust/steps/src/tests/`. Add three things.

**1. The function on its own** (in `atoms.rs`, beside `keywords_links_clean`):

```rust
#[test]
fn hashtags_found_once() {
    assert_eq!(
        words::hashtags("Launch day! #Fusion #rust, #fusion again and #a", 2),
        vec!["fusion", "rust"]
    );
}
```

**2. The step, as the engine calls it** (as `text_nodes_read_their_input` does). `fixture(&d)` copies the fixture home (`rust/fixture/home`) into a fresh folder, so the fixture is never opened in place; `dir()` makes that folder under `TMPDIR`.

```rust
#[tokio::test(flavor = "multi_thread")]
async fn hashtags_step_reads_its_input() -> Result<()> {
    let d = dir("atoms-hashtags")?;
    let (_home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let r = ResourceView {
        id: 1,
        kind: "document".into(),
        ..ResourceView::default()
    };
    let text = Values::from([("text".to_string(), json!("Team meeting 2026-03-02 #Planning #q2"))]);
    let out = run_step(&words::Hashtags::new(), &env, &r, json!({}), text, &Kept::default())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["hashtags"], json!(["planning", "q2"]));
    Ok(())
}
```

`run_step` calls `run` directly with the defaults filled in. It does not run the engine's port and role checks, so keep your outputs to the declared ports and to what your role allows.

**3. The pinned lists:**

- `rust/steps/src/tests/units.rs`: add `"text.hashtags",` to the sorted list in `the_built_in_steps_and_the_pipeline_flow` (between `"text.entities"` and `"text.keywords"`).
- `rust/steps/src/tests/roles.rs`: add `("text.hashtags", Extract),` to `every_built_in_step_has_its_role`.

## Step 8: put it in a default flow (optional)

CLAUDE.md asks that every capability is an optional node with a default flow. If a built-in flow fits, add a node and an edge to it in `rust/steps/src/builtin.rs` and bump that flow's `version`. For `text-analysis`:

```json
{"id": "hashtags", "step": "text.hashtags", "title": "Hashtags"}
```

```json
{"from": "clean.text", "to": "hashtags.text"}
```

Changing a built-in flow changes what people see, so say so in the release note. The test `the_built_in_steps_and_the_pipeline_flow` compiles every built-in flow against the catalogue.

## Step 9: regenerate the node docs

The node catalogue page is generated. `docs/nodes/steps.json` is a snapshot of `GET /api/flows/steps` from a running app, and `rust/tools/nodes_doc.py` writes `docs/nodes/catalogue.md` from it. The Pages workflow (`.github/workflows/pages.yml`) runs `nodes_doc.py --check` and fails if the page is stale.

```sh
make run    # in another terminal: start Fusion with your node
# then, from the repo root (use your home folder and the API's port):
curl -s -H "Authorization: Bearer $(cat <home>/web.token)" -H 'X-Fusion: 1' \
  http://127.0.0.1:<api port>/api/flows/steps | python3 -I rust/tools/nodes_doc.py --save
python3 -I rust/tools/nodes_doc.py           # rewrite docs/nodes/catalogue.md
python3 -I rust/tools/nodes_doc.py --check   # exits 1 if the page is stale
```

If you changed a built-in flow, refresh `docs/nodes/flows.json` too, from `GET /api/flows` with `--save-flows`. Then add a row to the hand-written page for its family (here `docs/nodes/analysis-atoms.md`).

!!! note
    `--check` only compares `catalogue.md` with `steps.json`. It does not compare `steps.json` with the code, so refreshing the snapshot from a build that has your node is up to you.

## Step 10: run the gates

For every crate you touched (here `rust/steps`):

```sh
cd rust/steps
export CARGO_TARGET_DIR=$PWD/../app/target TMPDIR=$HOME/scratch/tmp
cargo fmt --check
cargo clippy --release --all-targets -- -D warnings
cargo test --release
```

Then, from `rust/app`, the cross-checks, and delete their targets afterwards:

```sh
cd ../app
sh ../tools/maccheck/check.sh
sh ../tools/wincheck/check.sh
rm -rf target/aarch64-apple-darwin target/x86_64-pc-windows-gnu
```

Keep every `Cargo.lock` current (CI builds with `--locked`). If you touched the canvas, `npm --prefix web run build`. The end-to-end gates (`flows_e2e`, `pages_sweep` and the rest in `rust/tools`) are listed in CLAUDE.md; `flows_e2e` is described in [Build a flow](build-a-flow.md#test-it).

## Step 11: record it

| What | Where | Why |
|---|---|---|
| An ADR | `rust/DECISIONS.md` | The kind name, its port names and its setting names are carried by saved flows: a one-way door that needs the owner's OK |
| A release note | `changes.d/<topic>.md`, one bullet | CHANGES.md is written from these at release |
| A dated paragraph | `rust/HANDOFF.md` | What changed, gate results, what's left |
| Commit and PR title | `feat(steps): ...` | Conventional Commits, checked by the hook (`make hooks`) and CI |

## Checklist

- [ ] Logic in a plain function, tested on its own.
- [ ] `StepSpec` with a kind that will never change, version 1, plain-English title and doc, the right role and group.
- [ ] Typed ports; settings as a JSON Schema with defaults.
- [ ] Memo on, unless the node looks elsewhere or acts; `memo_extra` for anything outside settings and edges.
- [ ] `StepError` with the right class; no `unwrap`, `expect` or `panic!`.
- [ ] One line in the module's `steps()`.
- [ ] Lines in `units.rs` and `roles.rs`; a `run_step` test on a copied fixture.
- [ ] `steps.json` refreshed, `catalogue.md` rewritten, `--check` passes.
- [ ] fmt, clippy and tests pass; mac and windows cross-checks run and cleaned up.
- [ ] ADR, release note, HANDOFF paragraph.

## See also

- [Node reference](node-reference.md): ports, roles, settings, memo keys, retries and leases, and the rules.
- [Build a flow](build-a-flow.md): use your node on the canvas and in a saved flow.
- [Build a plugin](build-a-plugin.md): a node outside the binary's code, from a manifest.
- [Every workflow step](../nodes/catalogue.md) and [Analysis atoms](../nodes/analysis-atoms.md).
- The engine's own notes: `rust/flow/README.md`.
