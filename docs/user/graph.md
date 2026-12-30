# The graph: views, 3D and refining with AI

**Graph**, in the bar down the left, shows the people, places and things in your files and how they connect. The map
fills the window. The full reference is in the [guide](guide.md#the-knowledge-graph); this page is the quick tour.

Home links to it under the search box. On a person's or a topic's page, **Graph** opens the map on them, with what they
link to around them.

![The graph turned in 3D](../screenshots/brochure/graph3d.jpg)

## Views

- **Map, List, Table**: the same graph drawn, listed or as a table you can sort.
- **Force, Groups, Tree**: how the map is laid out. **Tree** starts from one item (a root you pick) and shows what it
  reaches step by step, top-down, left-right or radial, to the depth you set.
- **3D**: tick it and drag to turn the map. Everything else works the same.
- **Walk through**: go from item to item along the links, or let the auto tour do it.
- **Show items seen in**: hide names that come up in only one recording. **Labels**, **Rules** and **Recordings**
  narrow it further.
- **Export**: PNG, SVG, or the data as JSON, GraphML, CSV or Mermaid.

![A tree from one person](../screenshots/brochure/graphtree.jpg)

## Selecting and refining with AI

Pick the box or lasso tool above the map and drag over items, or Shift-click them. The selection panel can
**Rename**, **Merge**, show the **Path** between two, **Export**, and **Reprocess**: **Read their recordings again**,
or **Refine their recordings with AI**, which has a model read them again and fix the graph. It runs in the
background; **Jobs** in the header shows how it goes. Right-click an item to walk from it, use it as the tree's
root, start from it, or ask about it.

![A box selection and Reprocess › Refine their recordings with AI](../screenshots/brochure/graphrefine.jpg)

## The other tabs

- **Possible doubles**: pairs that may be one thing under two names; Same merges them, Different keeps them apart.
- **Groups**: people, things and recordings that hang together, found from who talks with whom and what they
  mention (Leiden, level by level). **Find groups again** after new recordings.
- **Claims**: what the recordings say is so, read by AI, each with the words that say it.
- **Chats**: a question about the people, places and things in your recordings.
- **Changes to undo**: snapshots of the whole graph to go back to, merges and what was removed.

Claims, Ask and refining with AI need a model in **Settings › AI**.

![Groups](../screenshots/brochure/graphgroups.jpg)
