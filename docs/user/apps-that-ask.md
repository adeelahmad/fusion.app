# Apps that ask your library

Many chat apps, note apps and scripts can talk to an AI model at an OpenAI-compatible address. Give one Fusion's address and it asks your library: the answer comes from your recordings, notes, documents and email, with its sources under it.

## Connect an app

1. Open **Settings › Apps that ask**.
2. Type which app it's for and press **Make a key**.
3. In the app, add an OpenAI-compatible provider with the address, the key and one of these models:
    - `fusion`: a quick answer;
    - `fusion-deep`: planned, researched and checked. It takes minutes.

The key is shown once. **Remove** takes it away, and the app can't ask any more.

## What it can do

It can ask, and nothing else. It can't change anything, open a folder or use an action of Fusion's, whatever it sends. Whoever has the key can ask about everything in your library, so give one only to apps you trust: what they're answered leaves Fusion.

What an app asks is kept in **Chats**, like your own questions. The model that answers is the one Chats uses; if that's a paid one, what apps ask counts toward your budgets.

The app has to be on this computer, or on a device in your [mesh](mesh.md).

## From a script

```sh
curl http://localhost:8765/library/v1/chat/completions \
  -H "Authorization: Bearer $FUSION_KEY" -H "Content-Type: application/json" \
  -d '{"model": "fusion", "messages": [{"role": "user", "content": "When is the boat being repaired?"}]}'
```

Use the address your own page shows. With `"stream": true` the answer comes as events once it's ready.

An AI app that knows MCP can do more with your library: see [AI apps over MCP](mcp.md).
