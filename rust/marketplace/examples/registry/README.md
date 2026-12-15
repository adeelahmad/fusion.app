# Fusion marketplace

Workflows and plugins for [Fusion](https://fusion.app.adeelahmad.net), shared by the people who use it. Fusion reads
this repository as its **official** registry: everything merged here shows on every Fusion's **Marketplace** page.

## Install something

In Fusion, open **Workflows › Marketplace**, find it and select **Install**. Fusion shows what it asks for (the
websites it calls, the programs it runs) and installs it only once you approve. From a terminal:

```sh
fusion market list
fusion market install workflow:count-words
```

## Share something

Build a workflow on the canvas and select **Publish…**. Fusion bundles any plugin it needs, checks the bundle and
opens a pull request here for you. Once it's reviewed and merged, everyone can install it. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## What's in here

| Folder | What it holds |
|---|---|
| `marketplace.yml` | The registry's name and format |
| `plugins/<id>/` | A plugin: `plugin.yml` and its files |
| `workflows/<id>/workflow.yml` | A workflow: its name, version, the plugins it needs, and the flow |
| `workflows/<id>/plugins/<id>/` | The plugins a workflow bundles |

The format is fixed by Fusion's ADR-124. A node can be an API call (`http:`), a program (`cli:`), one tool of an MCP
server (`mcp:`), a WebAssembly module (`wasm:`) or a program written for Fusion (`exec:`).

## License

Each item is under the license its folder says. Anything without one is MIT, like Fusion.
