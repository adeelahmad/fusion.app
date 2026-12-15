# Marketplace: workflows and plugins others share

The **Marketplace** (**Workflows › Marketplace**) lists workflows and plugins from **registries**: Git repositories
that hold them in folders. Fusion starts with one, **official** (`github:adeelahmad/fusion-marketplace`). You can add
your own team's, or any you trust.

- A **workflow** is a flow from the canvas, with a name, a version and a description. If it uses nodes that aren't
  built into Fusion, the plugins for them come with it.
- A **plugin** adds nodes. A node can call an API, run a program on your computer, use one tool of an MCP server, or
  run a WebAssembly module in Fusion's sandbox.

## Install something

1. Open **Workflows › Marketplace**. Search, or pick **Workflows** or **Plugins**.
2. Select **Install**.
3. Fusion shows what it asks for: the websites it calls, the programs it runs on your computer, the hooks it adds.
   Select **Install** again to approve all of it, or **Cancel**.

A workflow is saved to **Workflows** **turned off**. Open it, check it, and turn it on when you're ready. New nodes
appear on the canvas after Fusion's next start, as with any plugin. If you already have a flow with the same id,
Fusion asks before replacing it.

From a terminal:

```sh
fusion market list                         # everything in every registry
fusion market list --refresh               # fetch the registries again first
fusion market install count-words          # asks first; add --yes to approve
fusion market install dictionary --kind plugin
```

## Share your workflow

1. Open the workflow on the canvas and save it.
2. Select **Publish…**. Fill in its name, a short description and a version (like `1.0.0`; raise it for each update).
3. Select **Check the bundle** to see what goes in: the flow, the plugins it bundles, and anything Fusion warns about.
4. Select **Open pull request**. Fusion opens a pull request on the registry's GitHub repository and links to it.

Once the registry's maintainers merge it, everyone sees it on their Marketplace. Fusion never sends your secrets
(keys, tokens): those stay on your computer, and each person fills in their own. If one of the flow's settings
holds a secret, Fusion refuses to publish until you remove it.

Plugins built into Fusion aren't bundled: the workflow only says it needs them. Any other plugin your flow uses is
bundled beside it, so it installs in one step.

### Sign in to GitHub

Publishing needs a GitHub token that can open pull requests. Fusion uses, in this order:

1. The token you paste in **Marketplace › Publishing**. It's kept with Fusion's other secrets.
2. GitHub's CLI, when it's signed in (`gh auth login`).
3. The `GITHUB_TOKEN` environment variable.

You don't need Git installed. If you can't push to the registry, Fusion makes a fork in your account and opens the
pull request from there.

From a terminal:

```sh
fusion market publish my-flow --name "My flow" --version 1.0.0 --description "What it does"
fusion market publish my-flow --dry-run      # writes the bundle to a folder instead
fusion market publish --plugin my-plugin --version 0.2.0
```

## Registries

**Marketplace › Registries** lists them. To add one, give it a name and where it is:

| Where | Looks like |
|---|---|
| A GitHub repository | `github:owner/repo`, or `github:owner/repo#branch` |
| A `.tar.gz` of one | `https://example.com/registry.tar.gz` |
| A folder on this computer | `/Users/me/my-registry` |

```sh
fusion market registries
fusion market registry add team github:my-team/fusion-workflows
fusion market registry remove team      # what you installed from it stays
```

Fusion fetches a registry when you open the page and keeps it, pinned to the commit it read; **Refresh** fetches
again.

## Make your own registry

A registry is a repository with this layout:

```text
marketplace.yml                    format: 1, name, description
plugins/<id>/plugin.yml            a plugin
workflows/<id>/workflow.yml        a workflow
workflows/<id>/plugins/<id>/       the plugins that workflow bundles
```

Run `fusion market check <folder>` to find anything an install would refuse. The official registry's README and
CONTRIBUTING say what it merges.

## Nodes that wrap an API, a program or an MCP tool

A plugin's node doesn't need code. See [Wrap an API, a program or an MCP tool](../extend/wrap-anything.md).
