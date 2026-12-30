# Notifications

The bell at the top right keeps what happened that you'd want to know. Settings › Notifications sets each kind
off, in the app, as pop-ups, or both; quiet hours; and how close together like ones are grouped.

## On your phone and watch

An important email, or something that waits for your yes or no, can reach your iPhone, iPad, Android phone, Apple
Watch or another computer in seconds, with Fusion closed there. It's free: no app store and no developer account.

![Settings › Notifications: a code to scan, and the steps on the phone](../screenshots/phone-notices.jpg)

You need an address your phone can open Fusion at. In **Settings › Sign-in and remote access**, turn on **Open Fusion to
the internet, with a sign-in** ([how](remote-access.md)). Then:

1. On your computer, open **Settings › Notifications**. Scan the code under **On your phone and watch** with your phone's
   camera, and sign in.
2. On an iPhone or iPad (iOS or iPadOS 16.4 or later): tap **Share**, then **Add to Home Screen**. Open Fusion from the Home
   Screen and sign in once more. Apple allows notices only there.
3. When Fusion asks, tap **Turn on**, then **Allow**.

**Send a test** beside the device shows that it works. An **Apple Watch** needs nothing: it shows the notice while your
iPhone is locked and you're wearing the Watch, unless you turned that off for Fusion in the Watch app.

### How fast, and what can hold it up

| | |
|---|---|
| Your mail server tells Fusion of new mail (Gmail and most others do) | Seconds |
| It doesn't | Up to the account's own check, every 5 minutes unless you changed it |
| Your computer is asleep, off or offline | When it's back: what came meanwhile is told as one notice |
| Your phone is off or has no signal | When it's back, for up to 12 hours |
| A Focus or Do Not Disturb | Your phone decides, as for any app |
| [Quiet hours](#quiet-hours) | Nothing is sent. It's in the bell |

Fusion tries again for 12 hours when Apple's or Google's service is busy. A quick tunnel's address changes each time
it starts: notices still come, but a tap on one opens nothing until you set the phone up again. Your own domain stays.

### What's told

**What they're told of** in the same place: an important email, an approval, a briefing you asked for and what an [agent](agents.md) has to say from the start, and any other kind you
tick. A kind you turn off for Fusion itself isn't told anywhere.

What a notice says is locked on your computer for that one device. Apple, Google, Mozilla or Microsoft carry it and
can't read it. **Remove** stops telling a device at once, even one you've lost.

The iPhone app has notices of its own that need no address, but iOS decides when they come, and it can take hours:
[Outside the app](iphone.md#outside-the-app).

## Important email

Fusion marks an email important when it's sent to you and one of these is true:

| | |
|---|---|
| **From someone you know** | A person in Fusion, or an address you've written to |
| **An answer to you** | In a conversation you wrote in |
| **Something is asked of you** | By someone you know, or by a stranger who names a day within a month |
| **A warning** | A payment that failed, a new sign-in, a trip that changed, something about to stop. Only from a sender who wrote before and whose address your mail server vouched for, so a stranger pretending to be your bank isn't one |

Newsletters, automatic mail, mail to many people and copies are left alone. Asks and warnings are understood in
English only so far. It's decided on your computer by these rules; no AI reads your email for it.

It works with no setup. To have your own say, in **Settings › Notifications › Important email**:

- turn any of the four off;
- **Always** and **Never**: an address (`clara@example.net`), a domain (`example.net`) or a name;
- **Words to look out for**, such as `boiler`;
- **The last ones** shows each with why. **Not important** puts one right, or everything from its sender.

In **Email**, **Important** shows only these, and **Mark as important** in an email's menu does what it says. What you
mark yourself stays, whatever the rules say later. **Never** wins over **Always**, and both win over the rules.

Only mail that arrives in the inbox tells you; mail a filter puts in another folder is marked, not told. So is mail
older than two days when Fusion first sees it, so a new account doesn't flood your phone.

You can also ask: "tell me when my bank emails", "that email isn't important", "stop notifications on my phone".

## Quiet hours

Under **Quiet hours** in Settings › Notifications: between these times nothing pops up and nothing is sent to your phone.
Everything still waits in the bell.

## A transcription run ends

Off unless you turn it on. When a run of watched files ends, the notification says what it did, for example:

> **A transcription run ended**
> 3 transcribed, 1 failed, 12 already done in 10 min

The counts, in this order, each only when it isn't zero:

| Count | Meaning |
|---|---|
| transcribed | Transcribed in this run. |
| reused from a copy | The same recording was transcribed before; its transcript was reused. |
| failed | Couldn't be transcribed: each also has its own "fails to transcribe" notification. |
| no speech | Looked at and found silent. |
| voices only | Voices indexed but not transcribed (your voice rules). |
| already done | Done in an earlier run: nothing to do. |
| left for later | English, left for later as your settings say. |
| not got to | The run stopped (or was paused) before it reached them. |

A run that did nothing (every file already done, or stopped before any) sends no notification.

Why such runs happened, and what changed (2026-12-08):

- A file an earlier run found silent (it has a `.transcription.skipped` file beside it) but the catalogue didn't
  know was handed to a run again after every restart. The run now catalogues it as no speech, so it's done for good.
- A file catalogued with its voices only, that the watcher thought should now be transcribed but the run still
  skipped, went to a run on every look (once a minute). The watcher now remembers what a run skipped and doesn't send
  it again until the file changes, who speaks or the voice rules change, or you press Retry.
