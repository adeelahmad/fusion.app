# Mattermost

Join a Mattermost server you already use to Fusion. Its channels come into your library, and you can ask Fusion
questions there, from any device with Mattermost on it. Your own server or a company's both work.

Everything is in **Settings › Connected apps › Mattermost**.

## Connect

1. Click **Connect Mattermost** and type the address you open Mattermost at.
2. To read channels, sign in as you do there. Fusion keeps the session, not your password. If you sign in with Google or
   your company's sign-in, paste an access token instead: in Mattermost, **Profile › Security › Personal access tokens**.
3. To talk to Fusion there, paste a bot's token: in Mattermost, **Integrations › Bot Accounts › Add Bot Account**.

You can do either half alone. If **Personal access tokens** or **Bot Accounts** isn't there, the server's administrator
turns it on in the System Console, under **Integrations**.

## Read channels

**Choose channels** lists every channel you're in: public, private, group and direct messages. Tick the ones to read and
say how far back: only what comes from now on, the last 30 days, or everything.

- **Each day of a channel is one conversation** in **Documents**, with who wrote what, and Fusion does with it what it does with
  any document: search, chats, names, links, facts.
- **People.** Somebody who wrote is linked to the person you have, by their email address or by exactly the same name.
  Nobody new is made. Their page shows the conversations they wrote in.
- **Files** sent there come in as files of their own: a voice message is written down, a picture is looked at. Each up to
  500 MB. You can leave files out.
- **Edits and deletions** are followed for the messages Fusion looks at again: a deleted message leaves the text.
- **When.** New messages come in once a channel has been quiet for ten minutes, and at least every hour. **Look now**
  looks at once. After days off, it catches up with everything it missed.

Taking a channel off, or disconnecting, keeps what it brought. The files are in the `mattermost` folder of Fusion's home,
locked when [Fusion's databases are](encryption.md).

## Talk to Fusion

Send your bot a direct message and it answers from your whole library, with its sources. It remembers what you said
before in that conversation.

| Write | What it does |
|---|---|
| a question | Answers it, as Chats does |
| `!search words` | Finds those words |
| `!status` | What Fusion is doing now |
| `!new` | Starts a new conversation |
| `help` | Lists these |

You can also ask for it in Fusion's own chat: "read the garden channel from Mattermost", "check Mattermost now", "turn
Mattermost off".

**Who it answers.** Only you: the account you signed in with, or, if you only connected a bot, whoever sends it the code
shown in Settings. You can add other people by username. **They can ask about everything in your library**, and there's no
way to show them only a part. Anyone else gets one short reply an hour and nothing more.

**In channels.** Off at first. Turn on **Answer in channels when you write @bot** and add the bot to a channel; it answers
in a thread, and everyone in that channel sees the answer.

## Good to know

- Fusion calls the server. No port is opened, and your computer needs no public address. Fusion has to be running to answer.
- What you ask the bot and what it answers is kept on that server, where its administrators can read it.
- Other people in a channel aren't told that you keep a copy. Check your company's rules first.
- An address that starts with `http://` isn't encrypted. Fusion warns you; use it only on a network you trust.
- Alerts and approvals still go to [Telegram](guide.md) and your devices, not to Mattermost.
