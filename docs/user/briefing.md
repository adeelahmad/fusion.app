# Morning and evening briefings

In the morning, what matters today. In the evening, how the day went and what's next. Fusion puts it together from what
it knows already, in a minute or two of talk.

## Hear it now

**Home** has a card for the time of day: press **Listen**, or **Read**. The same is at **Home › Briefing**, where you can
change between **Morning** and **Evening**. There's nothing to set up.

| In the morning | In the evening |
|---|---|
| What's on today, and when the first thing starts | How the day went: recordings, calls and what you ticked off |
| Birthdays | Who wrote today, and what they ask |
| What's late, due today or next | What's new from the sites you follow |
| Who you know that wrote, and what they ask of you | What's still to do |
| Documents that run out soon | What's on tomorrow, and in the week ahead |
| What's new from the sites you follow | Birthdays coming up |

A part with nothing in it isn't said. Tick a to-do off right there. Click an event, an email or a document to open it.

For what's on, [add your calendar](calendar.md) once. For birthdays, write them down in **People › Birthdays**. For email,
[add your account](email.md); only people you've linked in **People** are named.

## Have it every day, as a podcast

Under **Every day, by itself**, turn on **Have the morning one ready by**, set the time, and pick the days. The same for the
evening. At that time you're told on your computer and in the bell, and the episode is:

- on **Home › Briefing**;
- in **Make**, with everything else you've made;
- in your podcast app on your phone, Watch or speaker, once you follow [your own podcast](make.md).

A phone and Watch you've [set up for notices](notifications.md) are told too.

Your computer has to be on. If it was asleep, the briefing is made when it wakes, up to six hours later. After that it's
left out for the day.

To have one now, press **Make an episode of it**.

## Make it yours

Open **What goes in, and who reads it**.

| Choice | What it does |
|---|---|
| What goes in | Turn off any part: calendar, to-dos, email, birthdays, documents, news, how the day went |
| How long | Short names two or three of each; long names more |
| Who reads it | One voice, two taking turns, or a conversation your AI writes |
| Voices, speed | Pick them, or leave it to Fusion |
| Keep episodes for | Two weeks, unless you say otherwise. Older ones are deleted; other things you've made never are |

Or ask the [assistant](assistant.md): "Make me a podcast every weekday at 6:30", "Leave email out of my briefing", "What do
I need to do today?"

## What it can and can't get wrong

The words are put together by rules, on your computer. Every time, name and number is the one in your calendar, your
to-dos or your email. No AI is asked, nothing is sent anywhere, and it's free.

Only **A conversation your AI writes** asks an AI: the one in Settings › AI. If that one isn't on your computer, the
briefing is sent to it. An AI can get a detail wrong, so the page always has the exact words.

Notes and descriptions in your calendar aren't read out. A calendar you can only see as busy says "Busy".

The briefing is in English for now.

## For agents and workflows

| Call | Does |
|---|---|
| `GET /api/briefing?when=morning` | The briefing: its parts, its text, and the episode if there is one |
| `GET /api/briefing/choices`, `PATCH …` | What's chosen |
| `POST /api/briefing/episode` with `{"when": "evening"}` | Makes the episode |

The workflow is **Make a briefing** (`make-briefing`), with one step of its own, `make.briefing`: it gives the text and the script to
whatever comes next, so a workflow of yours can send it somewhere instead.
