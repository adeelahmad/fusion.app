# Make something from your files

**Home › Make** writes, reads aloud, makes videos, translates and draws, from your own files and on your own computer. What you make
is kept with your other files, and says which files and which model it came from.

![A thank-you letter written by Fusion's own model](../screenshots/brochure/makeout.jpg)

| Pick | What you get |
|---|---|
| **Write** | A summary, a letter or email, a post, or whatever you describe |
| **Podcast episode** | A script from your files, a conversation for two or a bulletin for one, read aloud |
| **Read aloud** | Your own text as sound, in one voice or two |
| **Voice studio** | A script line by line, each with its own voice, pace and pause |
| **Video** | Your pictures and moments of your videos, with words read aloud over them |
| **Translate** | A text or a file, in another language |
| **Proofread or shorten** | A text you paste, put right or made shorter, word by word as it is written |
| **Picture** | A picture from words, drawn by ComfyUI |

Say what it's about, pick files by typing a word that's in them, or take everything new from the last day, week or month.
Press **Make it**. You can leave the page while it works.

- **Writing and translating** use the model in Settings › AI, which is Fusion's own unless you chose another. Fusion tells it
  to keep to your files, but a model can still get things wrong, so read what it wrote before you use it.
- **Proofread or shorten** needs no AI set up for English: a small model does it on this computer. It marks what it
  changed, and it can miss a mistake. A text in another language goes to the model in Settings › AI. The text isn't kept.
- **A long file** may not fit in one go. The card beside it says when only part of a file was read.
- **Voices** are made on this computer. The first time, Fusion downloads them once.
- **For two voices**, start each line with a name and a colon, such as `Sam:` and `Alex:`.
- **Pictures** need [ComfyUI](https://www.comfy.org), a free program you start yourself. Fusion looks for it on this
  computer at its usual address. To use your own ComfyUI workflow, open the **Make a picture** workflow, and paste the
  workflow as ComfyUI exports it (API format), with `{prompt}` where the words go.

## The voice studio

Each line has its own voice, pace and pause after it. Press **Listen** beside a line, change it, and listen again; **Listen
to all of it** plays them in order. To start from a script you have, paste it all into one line and press **Split into
lines**: names at the start of lines, such as `Sam:`, get a voice each. What you're working on stays in your browser
until you press **Start again**. A recording made here opens again with **Change it in the studio**.

The 68 voices are ready-made, and none is a person you know. Punjabi (in Gurmukhi and Shahmukhi) and Urdu (in Urdu letters or
Roman Urdu) are among them. The only voice Fusion copies is your own, once you've said yes aloud:
[Read in my voice](voice.md#my-voice).

## A video

Find pictures and videos by their names, or by what's in them if Fusion has looked at them. A video gets a start and an
end, in seconds. Put them in order with **Earlier** and **Later**, and write words to have them read aloud: the pictures then
share the time the words take. With words and nothing picked, Fusion looks for a picture of yours that fits each part of
the text. It only shows what you have, so nothing in it is invented.

## Your episodes in a podcast app

Turn on **Your episodes as a podcast** at the foot of the page and copy the address into your podcast app. New episodes
turn up there by themselves.

The address holds a long random key, and whoever has it can hear your episodes, so keep it to yourself. **Make a new
address** stops the old one from working. Your phone has to reach this computer: on the same network, or through your
mesh. Through the tunnel it doesn't work, because the app would have to sign in.

## Email it to yourself

**Email it to me** sends what's open to your own address, from the first email account you added in **Capture › Email
accounts**. Fusion only ever sends to that account's own address. In a workflow, the **Email to yourself** node does the
same, for example a bulletin every morning.
