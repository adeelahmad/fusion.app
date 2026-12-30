# What you use

**Settings › What you use** shows how often you open and use each part of Fusion, what you tried and left, what went
wrong, and what you have never opened.

It's counted on your computer and stays there. Nothing on this page is ever sent. The [anonymous usage
statistics](../usage-stats.md) are something else: they are off unless you say yes, and saying no there doesn't change
this page.

## What it shows

- **In use**: used in the last 30 days.
- **Not lately**: used before, not in the last 30 days.
- **Opened, not used**: you looked at the page and did nothing there.
- **Never worked**: you tried, and it went wrong each time.
- **Runs by itself**: Fusion does this for your files, such as finding faces or reading documents, and you haven't
  opened it.
- **Never opened**: you may not know it's there. Press its name to open it.

What you did before counting began is included where your archive still has a trace of it: your workflow runs, your
questions to Chats, your notes, datasets and so on, in the namespace that's open.

A use is counted when Fusion accepts what you pressed. For something that then takes a while, such as training a model,
only you know how it ended.

## Mark what works for you

**Did these work for you?** lists features you have used that nobody had yet tried for real. The ones you used
yourself are ticked. Ones that only ran by themselves, failed the last time, or take a while to finish, such as a
backup or training, aren't. Change the ticks and press
**These … work**.

## Save the counts

**Save the counts as a file** makes one small file: each feature's name, how often it was opened, used and went wrong,
how many days ago it was last used, and what you marked as working. Read it before you share it: it's plain text.

## What is kept, and what isn't

Kept, in `feature-use.json` in Fusion's own folder: for each feature, three numbers a day (opened, used, went wrong),
when each last happened, and what you marked. After 400 days, older days are added together.

Not kept: what you searched for, opened or wrote, names, files, addresses or settings. What the assistant does, and
what other programs ask Fusion for, isn't counted.

- **Turn it off** with the switch at the bottom of the page. `FUSION_NO_USAGE_STATS=1` or `DO_NOT_TRACK=1` turns it off
  too.
- **Clear** starts again from nothing and forgets what you marked. Your files stay as they are.
