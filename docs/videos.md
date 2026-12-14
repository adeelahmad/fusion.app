# Videos

**Short screen recordings planned for this site. None are recorded yet.**

**What.** The list of demo videos the docs will link to, each with what it shows and the page it belongs on. Most have a
"Video coming" box on their page already.

**Where.** Recorded from the built-in demo (`fusion demo load --use`, or **Explore the demo** on the first screen), so
no real person's data is on screen. The script for the 90-second README video is in [demo-video.md](demo-video.md).

**Why.** Some things are quicker to see than to read: a click path, a canvas, a merge.

**How.** Each video is recorded on a Mac at 1440×900, light theme, large cursor, notifications off, with no
Settings tokens, node keys or home folder paths on screen.

!!! info "Status"
    💡 Every video below is planned. None has been recorded.

```mermaid
flowchart LR
  s[Script] --> r[Record from the demo] --> c[Check: no personal data] --> p[Replace the placeholder]
```

*Each placeholder is replaced once its video is recorded and checked.*

## The list

| Video | Length | Shows | Page |
|---|---|---|---|
| Fusion in two minutes | 2 min | Explore the demo, a search that plays from the matching word, a person's page, a workflow, a correction in a dataset | [Home](index.md) |
| Install on a Mac | 90 s | The DMG, dragging Fusion to Applications, getting past Gatekeeper, the Welcome screen, Explore the demo | [Quick start](get-started/index.md) |
| Add a watched folder | 90 s | Library › Watched folders › Add a folder, the first files appearing, a transcript opening | [Quick start](get-started/index.md) |
| A recording from folder to people | 90 s | One file going through the transcription flow until its speakers and faces are linked to people | [One recording, step by step](architecture/one-recording.md) |
| Name a person from a voice and a face | 90 s | Naming a speaker, Sounds like them, turning on face recognition, naming lookalike faces, both on one person | [People are the hub](concepts/people.md) |
| Build a flow on the canvas | 2 min | Copying a built-in workflow, adding a node, a refused connection, a dry run, a run's page, replay from a step | [Flows, nodes and runs](concepts/flows.md), [Build a flow](extend/build-a-flow.md) |
| Make a dataset and fine-tune | 2 min | Keeping and throwing out examples, masked names, Finish, Export, a Learning turn with held-out scores | [Datasets and learning](concepts/datasets-and-learning.md) |
| Install a plugin and set its key | 60 s | Adding a plugin, approving it, putting its key in Settings, its node in the palette | [Build a plugin](extend/build-a-plugin.md) |
| Connect ChatGPT to Fusion with OAuth | 90 s | Turning on the MCP server, a tunnel, adding the connector, an answer that cites a recording | [HTTP API and MCP](extend/api-and-mcp.md) |
| Add a node and run a sandbox there | 2 min | Settings › Nodes › Add a node over SSH, the setup steps, a sandbox placed on that node | [Several machines](architecture/multi-machine.md) |
| Check the sandbox and watch a VM appear | 60 s | `fusion sandbox check`, then a tool run that shows its VM on the Sandboxes page | [The sandbox](security/sandbox.md) |
| Move secrets into the Keychain and back | 45 s | Moving stored keys into the operating system's secret store and back | [Secrets and keys](security/secrets-and-keys.md) |

Every row has a "Video coming" box on its page. Add a row here whenever a page gets a new one.

## See also

- [Quick start](get-started/index.md)
- [The 90-second video script](demo-video.md)
