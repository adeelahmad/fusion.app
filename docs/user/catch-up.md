# Catch up

**People › Catch up** is for the minute before you see or call someone. It shows what you said you'd do for them, what
they said they'd do for you, what to ask about, and who you haven't talked to in a while.

![Catch up with Ruth: what you said you'd do, what to ask about, and what they said they'd do](../screenshots/brochure/catchup.jpg)

It's free. Fusion finds all of it with rules, on your computer. There's no account, no AI service and nothing to pay,
and an ordinary computer is enough. Nothing is sent to anyone, and Fusion never writes a message for you.

## Start

1. Record a conversation, or add recordings, and [name who's speaking](people.md).
2. Open **People › Catch up**. The first time, pick which name is yours.

Fusion reads your conversations as the page opens, and each new recording once it's transcribed.

## What it shows

- **You said you would**: "I'll send you the photos tomorrow", or "Sure" to "Could you send me the address?". A day you
  named is shown, and turns red once it has passed.
- **Ask about**: something in their life worth asking about, in their own words: an exam, an operation, a trip, a new
  job, someone ill. Before the day it's coming up; after it, how did it go?
- **It's been a while**: more than twice as long as usual since you talked, and at least two weeks. It needs four days
  of talking or email to know what's usual.
- **They said they would**: what someone promised you.

Each one has the words as they were said. Press play to hear the moment, or open the recording there.

Fusion reads English, or a recording's English translation, and promises in Urdu, Hindi and Punjabi, in their own
script or in Latin letters.

## Put it right

- Tick the circle when it's done or you've asked. **Undo** brings it back, and so does **Done** at the end of the card.
- **Not a promise**, or **Nothing to ask**, takes it off for good.
- When someone says later that they did it, Fusion shows those words beside the promise. It never ticks anything itself.
- **Add something yourself** keeps what was never recorded: a promise, or a note such as "Allergic to nuts".
- **How often to be in touch** sets your own pace for someone, or **Never bring them up**.
- Names come from the recording. When you correct who's speaking, or merge two people, everything follows.

After 90 days a promise with no newer day leaves the front, and news after 45. **Show older ones** has them.

What you said you'd do is suggested for your [to-do list](todos.md) too, on Home and in **Library › To-dos**.

A person's own page shows the first few under **Catch up**.

## Read closer with AI

Rules miss things said in unusual ways. **Read closer with AI** reads your six latest conversations with someone with
the model in Settings › AI and adds what it finds. It only runs when you press it. The page says whether that model is
Fusion's own (free, on this computer, and slower) or one that may cost money. A find is kept only when its words really
are in the recording. Fusion's own small model can still misread them, so check the quote.

## What it doesn't do

It doesn't guess moods, feelings or what someone is like, and it doesn't score people. Conversations between other
people stay out: a promise counts only when you're one of the two.

## In workflows

The built-in **Catch up** workflow (`catch-up`) runs after each transcription. Turn it off in Automate, and the page
still reads what's new when you open it. Its step, **Catch up** (`people.catch_up`), can go in your own workflows.

## For agents

`GET /api/catch-up` lists everyone, and `GET /api/catch-up/person/{name}` gives one person's card (`older=1` for all of
it). `POST /api/catch-up/items` writes one down, `PATCH` and `DELETE /api/catch-up/items/{id}` change it,
`PUT /api/catch-up/person/{name}` with `{"every": 14}` sets the days (0: never, null: as usual), and
`POST /api/catch-up/read` reads what's new. The MCP server's `catch_up` tool (read-only) gives a model the same, with
recordings citable as `[#id @ hh:mm:ss]`.
