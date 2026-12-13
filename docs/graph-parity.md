# KnowledgeEngine's graph in Fusion, feature by feature

What KnowledgeEngine's graph did, and where it is in pytts 2.13 (Fusion's name then). Everything listed is in; where pytts does it
differently, the last column says how.

## The map

| KnowledgeEngine | Fusion | Notes |
|---|---|---|
| The graph drawn on a 2D canvas | Graph > Map (`web/src/graph/`) | WebGL through three.js: one draw for all nodes, one for all links; the layout (d3-force-3d) in a Web Worker. Tried with 61,000 nodes and 265,000 links. The old canvas map is kept for browsers with WebGL off. |
| — | 2D / 3D switch | 3D: perspective camera you orbit; the same layout with depth. |
| Force layout | Layout: Force | Pause / play, shake, fit. |
| Tree top-down, left-right, radial | Layout: Tree, top-down / left-right / Radial tree | Eased into place and held; Other links on or off. |
| BFS / DFS, depth 1-10 or all, direction any / out / in, root | The same, beside the layout | Root: the best-linked node, the selected one, or right click > Use as tree root. |
| Clusters layout (Louvain, loose ends, names, halos, panel) | Layout: Clusters | Louvain in the page; halos with names that don't overlap; the Clusters panel with modularity; a halo click picks the cluster. |
| Stored communities colouring | Colour: by group (levels 1-4) | Hierarchical Leiden, built on the Groups tab. |
| Explore (trail, keys 1-7 and ←, Follow, evidence per link, More (n) with hubs) | Walk through > Explore | Next steps ranked by recordings in common, each with the line behind the link (`/api/graph/link-evidence`). |
| Auto tour (play, speed, queue / path) | Walk through > Auto tour | BFS queue or DFS path marked; click a node to jump. |
| Select: box, Alt-lasso, Shift / Cmd to add | Select | Clusters as units too. |
| Selection: Rename, Reprocess (Rebuild / Refine), Export zip, Merge, Path, Clear | The bar under a selection | Rename: names and voices; Merge: same type, into the one said most; Again…: build or refine their recordings. |
| View rules: seen in N+ recordings, show recordings, owner names, type words, short names, day / month names, ticked frequent names (with a review) | Seen in, Recordings, Leave out, Names said everywhere… | Settings: `graph_owner_names`, `graph_frequent_share`. |
| "hidden:" counts line | "Left out:" under the legend | Click a count to show them again. |
| Recording filter (dim) | What one recording added | Big maps ask the API (`/api/graph/in-recording`). |
| Labels with density rule (degree × zoom² ≥ 6) and collision avoidance | Names | The walk's, the selection's and the path's names always show. |
| Legend toggles | The legend | Shows or hides a type. |
| Zoom, fit, full view (Esc), PNG, SVG | The map's toolbar | |
| Context menus: Walk from here, Use as tree root, Start from here, Unpin, Stats for nerds | Right click | Also Path from the selected one, Open its page, Ask about it; on the background: fit, unpin all, freeze, shake. |
| Node tooltip with date span; link tooltip; arrows; drag to pin | The same | |
| Stats for nerds | Right click the background | Nodes, links, density, components, PageRank's most central, modularity, layout, frames. |

## Around the map

| KnowledgeEngine | Fusion | Notes |
|---|---|---|
| Possible duplicates: tiers A / B / C, rules B1-B8, People / Other, undo | Graph > Same thing? | `graph_dupes.py`; Look again, Take back the last, paging. |
| Hierarchical Leiden communities | Graph > Groups | `graph_groups.py`: levels, sizes, modularity, period, recordings; How… sets max / min size, levels, resolution, seed; Show on the map (`scope=group`). |
| Claims | Graph > Claims | `graph_claims.py`: read by AI, only claims whose quote is in the lines; subject and object matched to the graph; your status kept. |
| Snapshots | Graph > History > Snapshots | Take, go back to (the current graph kept first), delete. |
| Entity page: notes, AI dossier, source viewer with highlights and stepper | `/graph/node/:id` | Profile cites lines; a citation pointing at no line is taken out. |
| GraphMate chat tools | Ask (the chat's AI) | graph_search, graph_node, graph_neighbours, graph_path. |
| Global search (Cmd-K) | Cmd-K / Ctrl-K anywhere | Recordings, people, graph names, collections, claims, pages. |
| SQL console | System > SQL | Off unless `sql_console`; read-only file, an authorizer that allows only reading, one statement, 1000 rows, 5 s. |
| Graph ops: paths, neighbourhoods, centrality, components | Path (map), `/api/graph/path`, `/api/graph/centrality`, Stats for nerds | |
| Exports | Data: JSON, GraphML, nodes / links CSV, Mermaid; a selection as a zip | |
| Live build progress | Jobs (System > At work; each job's own progress where it was started) | |
