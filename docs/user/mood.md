# Emotion and sentiment

Fusion reads the tone of a conversation in two separate ways. Both are estimates from models or word lists, not
verified facts about how anyone felt.

![A recording's Mood and sounds tab](../screenshots/brochure/mood.jpg)

## Sentiment analysis (from the words)

How positive or negative each line reads, from its words alone: VADER for English and translated lines, and a word
list for Roman Urdu. Scores run from -1 to +1.

- **A recording:** open **More › Mood and sounds**. *Tone through the conversation* charts every line (or shows a
  table), with each speaker's average. Pick a line to play it.
- **A person:** the **Sentiment** tab below their page's three panes shows their tone by month and their warmest and hardest lines.
- **Documents, email and web pages:** the `text.sentiment` node (in the *Text: key phrases, links, tone, names*
  workflow) scores how a document reads. It never looks at a face or listens to a voice.

## Emotion analysis (from the voice)

SenseVoice listens to each spoken line and gives its estimate of the emotion in the voice (happy, sad, angry,
neutral...) and the sounds around it (laughter, applause, music, crying). Treat it as a model's guess, not a
verified emotional state.

- The tags show as chips on the transcript's lines, and as counts under *Emotions and sounds*; pick one to play
  those lines.
- They come as lines are transcribed, or afterwards: **Listen for emotions and sounds** on the Mood and sounds tab,
  or from a recording's **Reprocess** (tick *Listen for emotions and sounds*). SenseVoice
  downloads once (240 MB).
- Lines that sound happy, sad, angry, afraid, disgusted or surprised also come up on
  [To review](to-review.md#gender-and-feelings), where you say whether that's right.

In the demo, the voices are synthetic, so SenseVoice hears background music but no emotion; on real recordings it
tags most lines.
