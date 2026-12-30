# Free up space, turn features off

**Settings › Storage** shows what each part of Fusion takes on this computer, as a phone shows its apps. From there you can
remove what a feature downloaded, delete what Fusion can make again, and turn a feature off or on.

## See what takes the room

The bar at the top is your disk: the features that take the most, the rest of Fusion, and everything else on the computer.

Below it is every feature with its size and when you last used it. Sort by size, name or last use, or search. A small
arrow means a feature downloads its models when you use it, and has none now.

**Recommendations** are the quickest ways to make room: models of a feature that's off or that you haven't used for 30 days,
files fetched from your stores, and copies from before old updates.

## Remove a feature's downloads

1. Open the feature.
2. Press **Remove downloads**, and confirm.

These are models, nothing of yours. Fusion downloads them again the next time you use the feature, which needs the
internet. What the feature already made stays: text it read, names it gave, sounds it made.

## Turn a feature off

Open the feature and use its switch. Fusion says what stops, and offers to remove the downloads too. Turn it on again
the same way.

A feature that's off does nothing by itself and downloads nothing. What it found or made before stays, and everything of
yours stays. For example:

| Off | What happens |
|---|---|
| **Email** | No mail is fetched. The mail you have stays, and new mail waits in your mailbox |
| **Recordings** | New recordings wait in their folders until you turn it on |
| **Text in pictures and scans** | New pictures and scans aren't read. Text already read stays, and is still found |
| **Search by meaning** | New files aren't added to that search. Searching for words still works |

Some parts have no switch, because the rest of Fusion needs them, such as your library and Fusion itself.

## Delete what Fusion made

Some features keep things Fusion can make or fetch again: small copies of photos, the index for searching by meaning, files
fetched from your stores, working copies. Their page has a red button to delete them. Read what it says first: an index can take
hours to make again.

## Your own things

Storage never deletes your recordings, email, photos or files. A feature that holds them has a button that opens its own page,
where you choose what to delete.

## Limits, other drives and cloud stores

At the end of the page:

- **Place and size limit**: [move Fusion to another drive, or limit how much it takes](home-folder.md).
- **Drives and cloud stores**: Google Drive, S3 and others, and moving older files there. See
  [the guide](guide.md#storage-remotes-a-secure-store-caches).

## By asking, and from other AI apps

Ask the [assistant](assistant.md): "what takes up space?", "turn off music", "remove the downloads of a feature I don't use". It
follows the permission mode you chose. Unless you allow everything, it asks before it removes anything.

An AI app connected over [MCP](mcp.md) can read the same list. With Fusion's own token it can also turn features off and on. It
can't remove anything: it can only ask. You get a notification, and the request waits at the top of Storage until you press
**Remove** or **No**. Requests are forgotten when Fusion restarts.
