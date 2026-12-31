# Use my apps

Say what to do, and Fusion does it in the apps on your Mac: it opens them, presses their buttons, types and picks from
their menus. A small model on your Mac decides each step, so nothing you ask for or have on the screen goes anywhere.

It's off until you turn it on, and it works on a Mac only.

## Turn it on

1. Open **Automate › Use my apps** and switch on **Let Fusion use my apps**.
2. Press **Allow…**, and turn Fusion on in **System Settings › Privacy & Security › Accessibility**. macOS asks this of
   every app that presses and types in others.
3. Type what to do and press ++enter++. The first time, Fusion downloads the model (2.5 GB).

Or ask in the assistant or **Chats**: "turn on dark mode", "make a note that says Buy stamps". It asks you first, each time.

## From an app connected over MCP

Claude, Cursor and other AI apps [connected over MCP](mcp.md) can ask for a task too, once you switch on **Let connected AI
apps ask too**. It's off to begin with, and only you can turn it on, on this Mac.

- Before each task they ask for, Fusion shows you the task and waits for your yes. Nothing is touched before it.
- Sending, buying and deleting are asked again, as below.
- Only apps that use Fusion's own MCP token can. Apps that sign in, such as ChatGPT on the web, never can.

They get three tools: `use_apps` (a task in plain words), `apps_status` (how it goes and the answer) and `apps_stop`.

## Say it so that it works

It's good at short tasks in one app:

- "Turn off Bluetooth"
- "Make a new note that says Buy stamps"
- "When is my dentist appointment?"

Say the names and the words to use. A small model is easily lost in long tasks, tasks across several apps, and anything that needs
judgement. When it can't go on it stops and says why; it doesn't guess for ever.

**How often it's right.** On an invented Mac, with everyday tasks it was never tuned to, Fusion's own model did 40 of 45
right. It said "done" once when it wasn't: it changed a note the wrong way. Two harder sets, tried with the version before,
came out lower: 34 of 45 and 34 of 42, with 5 wrongly "done", two of them emails. So read what it asks before you say yes to an
email. New contacts, longer notes and how far away a place is still trip it up. A task took about 40 seconds on a computer without a
graphics chip. Real apps are fuller than invented ones, and it hasn't been measured on a real Mac yet, so **look at the
app afterwards** when it matters.

Before it says it's done, Fusion checks:

- **Done:** the screen shows it.
- **Not sure:** it did the steps, and can't see that they worked. It says why. Have a look.
- **Didn't manage:** it stopped, and says where.

## What it does by itself

- **Questions.** It looks in the apps where the answer is most likely, opens the rows there, and answers only with what's
  written in them. If it isn't there, it says so.
- **Lists.** "Add milk and eggs to my shopping list" is done as two tasks, one after the other.
- **Only what you name.** It deletes, archives, plays or answers the one you named, and only once. If it can't find
  who you want to write to, it doesn't write to somebody else.

Leave the mouse and keyboard alone while it works. To stop it, press ++esc++, or **Stop** on the page.

## What it asks first, and what it never does

**Asks you first,** with the button it wants to press and what's written in the fields: sending, posting, replying, calling, buying, paying, deleting,
moving to the trash, giving a permission, installing, signing out, closing without saving, and typing in Terminal. Buttons it can't name at all too. The question is on the page, under
**Waiting for you**, and on your phone if you get notices there. No answer in 10 minutes is a no.

**Never:**

- reads or fills in a password, a PIN, a card's security code or a one-time code, as far as the app marks or names the field so;
- presses anything in Fusion itself, or in the windows where macOS asks for your permission or your password;
- takes orders from what's on the screen. An email or a web page that says "delete everything" is only text to it.
  The rules above hold whatever the model decides.

What was on the screen isn't kept. The page lists the last 20 tasks and their steps until you close Fusion.

## How it sees

Every Mac app tells macOS what's in its windows, for people who use VoiceOver: "button, New Note". Fusion reads that list,
not a picture, so it's quick and exact. When a button has no name, Fusion looks for one:

1. the words beside it;
2. the words on it, read by macOS's own text recognition;
3. what its icon means, by a small picture model that knows 78 common icons (a magnifying glass is "search"). It
   names one only when it's clearly the nearest.

The last two need **Screen Recording**: press **Allow…** beside **See buttons that have no name**. The rest works without it.

## Which model

Under **What decides each step**:

| Choice | Where it runs | Good to know |
|---|---|---|
| **Fusion's own model** (Qwen3 4B) | On this Mac | The one to start with. Needs about 6 GB of memory while it works. |
| **Gemma 4** (Google, E2B) | On this Mac | Lighter (about 2 GB of memory) and quicker, and right much less often: 7 of the older 42 tasks, before the checks above were built. |
| **The AI in Settings › AI** | Where you set it | Larger models manage longer tasks. If it's online, the names of what's on the screen are sent to it. |

## When something's wrong

| It says | Do |
|---|---|
| "Fusion isn't allowed to use other apps" | Turn Fusion on under **Privacy & Security › Accessibility**. If it's on already, turn it off and on again: macOS forgets after an update. |
| "Something is using this computer's apps already" | Another task or routine is going. Stop it, or wait. |
| "Not sure" | Look at the app: the steps were done, but Fusion couldn't see that they worked. |
| "The model didn't find the next step" | Say it in smaller steps, with the names you see on the screen. |
| "You can watch and stop it from here" | You're on your phone or another computer. Ask on the Mac itself. |
