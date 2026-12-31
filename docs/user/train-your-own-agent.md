# Train your own agent

Show Fusion a task once, and it does it again for you: in your own apps, step by step. A small AI model on your
computer learns from what you show it. Nothing leaves your computer.

Recording and doing tasks works on a Mac.

## Record a task

1. Open **Teach › Train your own agent**.
2. Say what you're going to do, such as "Email the weekly report to Emma", and press **Record**. The first time, your Mac
   asks you to turn Fusion on under System Settings › Privacy & Security › Accessibility.
3. Do the task in your apps, as you always do.
4. Press **Stop**, on the page or in the menu bar. The menu bar says **Recording** the whole time.
5. Read the steps. Each one is a thing you pressed or typed, by its name: "Press Send in Mail", never a spot on the screen. Where an
   app doesn't name a button, Fusion takes the words beside it, or what a small vision model sees on it. Remove
   what you don't want, and change what's wrong.
6. Give it a name, and press **Save**.

If something changes each time, such as who the email goes to, press **Edit** on the step that types it and give it a name, such
as `to`. Fusion asks for it before it does the task.

### What isn't recorded

- Nothing before Record or after Stop. A recording you forget ends after half an hour.
- Passwords. The step only says that a password goes there.
- What you do in Fusion's own windows.
- Nothing is kept until you press Save. **Throw it away** deletes all of it.

## Have it done again

Press **Do it** next to the task, or ask for it in Chats: "Do my weekly report". You see each step as it's done, and **Stop** stops it.

Fusion asks you first before anything is sent, bought or deleted. It asks on the page, in a notification and on your phone. If nobody answers in
half an hour, it stops.

Press **Esc** on the keyboard to stop at once, whatever app you're in.

- **A password:** you type it yourself, then press **I've typed it**. Or press **Use a saved login** on that step first and pick one from
  [your password manager](passwords.md): Fusion types it where it belongs, after you say yes. The step keeps where the login is, never the password.
- **A switch:** it's left the way you left it. If "turn on" is done when it's on already, it stays on.
- **A press that did nothing:** if the last button or a field shows no change, Fusion says **Not sure it's done**, and where to look.
- **A button that isn't where it was:** Fusion shows what's there instead and what it thinks you mean. Pick the right one, and it uses
  that from then on.

## Put it on the canvas

**Save and open on the canvas** makes a workflow with a block for each step, so you can add your own blocks between them, or start it at a
time or when a file arrives. Two blocks do this work, and you can add them to any workflow:

- **Do a task on this computer** does a whole task.
- **Press or type on this computer** does one step.

Only one thing uses the computer at a time. A workflow waits its turn.

## Let it try by itself

Type what you want, and press **Let it try by itself**. Your agent looks at the screen, picks a step, and looks again. When it's
done, you see what it did: change what was wrong and save it as a task, or throw it away. It's a small model, so it does short tasks
better than long ones.

## Ask for it, from anywhere

Everything on this page but two things can also be asked for: in Chats, from the assistant at the foot of each page, and from an AI
app connected over [MCP](mcp.md), once you let it act in Fusion. "Do my weekly report", "Put it on the canvas", "Teach my agent now". The two that stay
yours: only you press **Record**, and only you answer when a task asks before it sends, buys or deletes. An
AI app does only tasks you've saved; letting it try new ones by itself has [a switch of its own](apps.md#from-an-app-connected-over-mcp).

## Teach it

Your agent learns from the tasks you show it, from the ones that went through, and from what you put right. It also practises on an
invented computer, so it knows something before your first task.

- It learns at night by itself, like Fusion's other models, or press **Teach it now**, even before your first
  task. It takes a few hours. The page says how far it is and about how long is left, and when you pause Fusion it stops and
  carries on from there later.
- **Before and after** says how many next steps it gets right, on tasks it never saw. In our own test, a small model
  that had only practised went from 25% to 58% (9 to 21 of 36 steps), in about four and a half hours on a computer without a graphics
  chip. That was measured before Fusion's way of asking changed (30 December 2026), so an agent taught before then has to be taught again.
  So check what it does: a task you recorded is surer.
- A better one waits for your OK: **Use it**. **Go back to the one before** undoes that.

To learn, it keeps the words that were on your screen at each step. You can turn that off when you save a task, read all of it
under **See what it learns from**, and delete it with **Forget what it saw**. Deleting a task deletes what it would learn from it.
A model that already learned from it stays as it is.
