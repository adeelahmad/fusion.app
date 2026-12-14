# Concepts

**Six ideas explain almost everything in Fusion: resources, people, workflows, datasets, learning and how things are
organised.**

**What.** The words Fusion's pages, settings and API use, and how they fit together. Each idea has a page with a
diagram; the [glossary](glossary.md) has every term in one table.

**Where.** These pages describe the user's view. How the parts are built (crates, databases, the engine) is in
[Architecture](../architecture.md).

**Why.** Once you know that every file is a resource, that every voice and face belongs to a person, and that every
step is a node in a workflow, the rest of the app reads the same way everywhere.

**How.** Files come in as resources, workflows understand them, the results link to people and things, you organise
and correct them, and your corrections become datasets that train models you own.

```mermaid
flowchart LR
  subgraph org[Organising]
    res[Resources] --> wf[Workflows]
    wf --> ppl((People))
    wf --> gr[Graph things]
    ppl --> ds[Datasets]
    gr --> ds
  end
  ds --> learn[Learning]
  learn -->|better model| wf
```

*Workflows turn resources into knowledge about people and things; datasets and learning feed better models back
into the workflows. Namespaces, homes, kinds and tags organise all of it.*

| Concept | In one line | Page |
|---|---|---|
| Resources | Every file Fusion takes in or makes, with its facts and the things derived from it | [Resources, derivatives, sources and kinds](resources.md) |
| People | One person record joins voices, faces, names and mentions | [People are the hub](people.md) |
| Workflows | Nodes joined on a canvas, started by triggers, recorded as runs | [Workflows, nodes, triggers and runs](flows.md) |
| Datasets and learning | Versioned, masked examples; small models trained and checked on held-out data | [Datasets and learning](datasets-and-learning.md) |
| Organising | Namespaces, homes, kinds, tags, topics and collections | [Organising](organising.md) |
| Words | Every user-facing term, A to Z | [Glossary](glossary.md) |

!!! note "Two meanings of node and kind"
    A **node** is a step on the workflow canvas, and also another computer running Fusion that shares the work
    ([Nodes](../user/nodes.md)). A **kind** is what sort of file a resource is (audio, video, image...), and also
    what a thing in the graph is (a person, a place, an event). Each page says which it means.

## See also

- [Quick start](../get-started/index.md)
- [Getting around](../user/getting-around.md)
- [Architecture](../architecture.md)
