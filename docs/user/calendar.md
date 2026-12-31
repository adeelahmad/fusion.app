# Your calendar

Every calendar you use, in one place: the ones on your phone, events of your own, invitations in your email, birthdays and
to-dos. What you change here changes on your phone, and the other way round. Open **Calendar**. What's on is also in your
[briefings](briefing.md).

## Bring your phone's calendar

Press **Add your calendar** (later **Add a calendar**), pick where it is, and sign in once.

| Where it is | What it needs |
|---|---|
| iCloud | An app-specific password: at account.apple.com open **Sign-In and Security › App-Specific Passwords**, press **+**, and copy it |
| Fastmail | An app password for calendars and contacts, from **Settings › Privacy and Security** |
| Google | Google lets only registered apps in, so you make one once, free. The page has the steps. Do it on the computer Fusion runs on |
| Nextcloud, Radicale, a NAS, your email provider | Your name and password, and its address if your email address alone doesn't find it |

If Fusion already reads that account's email with an app password, press **Use …** at the top and there's nothing to type.

All its calendars and events come in, and stay in step: Fusion looks every few minutes, and sends what you change at once. **Look for changes
now** looks right away. The password stays on your computer.

**Without a connection** everything still works. A change is kept, the event says it's waiting, and it goes when the calendar
can be reached. If someone changed the same event elsewhere meanwhile, both changes are kept where they don't touch the same
thing. If the other calendar refuses a change, the event says why.

## Only to read one

Under **An address**, paste a calendar's iCal, ICS or webcal address: a school's, a club's, public holidays, or Outlook's.
Microsoft offers no other way in: on the web, open **Settings › Calendar › Shared calendars**, publish the calendar, and copy the
ICS link. Fusion looks at it every hour and never changes it.

**Treat the address like a password.** Whoever has it can read the calendar. Fusion never shows it again and never puts it in a
log. One on your own network is read once you add its host in **Settings › Search and chats**, under **Hosts on your network pages may still be
read from**.

Under **A file**, an `.ics` file's events go into a calendar of yours, or into one of their own.

## Add an event

Press **New event**, or **c**, and type it as you'd say it:

- `Lunch with Grace Friday 1pm at Hill Street`
- `Swimming every Tuesday 17:00`
- `Dentist 12 March 9:30`

What Fusion understood shows underneath as you type. Or press and drag on the hours, and only type its name. **More choices**
has the rest: how it repeats, reminders, notes, a link to a meeting, the time zone.

**Move it** by dragging, and make it longer by its lower edge. Every change can be put back with **Undo**. One that repeats asks
whether you mean this one, this and the ones after, or all of them.

In the notes, type **@** to link a person, a file or anything else in Fusion; and anywhere else, **@** links an event. Each
shows what mentions it. In other calendars, the notes have just the name.

## Add a date from a recording, an email or a document

Fusion reads the dates in your files by itself. A day still to come has **Add to calendar** beside it:

- under an email;
- beside a document;
- in **What's in it**, on the page of a recording, a video or a picture.

One press puts it on your calendar. Its name, time and place come from the sentence the date was in, and its notes keep that
sentence and a link to the file; a recording's link plays from that moment. The date then says **On your calendar**, which opens the
event to change anything. Fusion never adds a date by itself.

## See it your way

Day, week, month, year and schedule. On a phone, a week shows three days at a time.

| Key | Does |
|---|---|
| **c** | New event |
| **t** | Today |
| **j** and **k** | Next, and before |
| **d w m y a** | Day, week, month, year, schedule |
| **/** | Search your events |
| **?** | These keys |

Down the side, each calendar's box shows or hides it. **⋯** beside it has its name, colour and reminders, **Show only this one**, **Put
new events here** and **Save as a file**. Events are in Fusion's own search too.

## Reminders

Fusion tells you before an event: here, and on your phone or watch if you [turned that on](notifications.md). A new event with a
time gets one ten minutes before; change it under **More choices**. Your phone's own calendar reminds you too, so an account's
calendars start with Fusion's reminders off. Turn them on with the box under **Remind me** in an event, or under **⋯ › Name, colour and
reminders**.

## Ask people to come

1. Press **New event**, then **More choices**. For an event that's there already, open it and press **Change**.
2. Under **Guests**, type a name. Fusion offers your contacts and the people you write to. Or type an email address.
3. Press **Create** or **Save**. Fusion says who gets an email, and sends it when you press **Send**.

Your guests get an ordinary invitation, which they can answer in Gmail, Outlook, Apple Mail or any other mail app. What they say
is on the event: coming, not coming or maybe. You hear of each answer in the bell.

When you change the time, the place, the name or the notes, or delete the event, Fusion asks again and then tells them. After a new
time they're asked to answer again. A reminder is only yours, so it goes to nobody.

**Undo** within a few seconds also stops the email. Later than that, the guests hear that it's back as it was.

Who sends the email depends on the calendar:

| The event is in | The email comes from |
|---|---|
| iCloud, Google or Fastmail | That service, as when you do it on your phone |
| Any other calendar | Your [email account](email.md) in Fusion. Add one first |

## Invitations

An invitation has **Yes**, **Maybe** and **No**. In one of your accounts' calendars, that calendar's own service tells whoever asked.
One that came by email is answered by email.

If Fusion [reads your email](email.md), it finds the invitations there too:

- one from somebody you know goes on the calendar;
- one from anybody else waits at the top for your **Yes** or **No**, so junk mail can't fill your day;
- one that's moved or called off is changed here too.

## Stop, or remove

**⋯ › Stop using this account** takes its calendars out of Fusion. Nothing changes at the service.

## What it doesn't do yet

- It can't change calendars at Outlook.com or Microsoft 365.
- It doesn't work out travel time, or find a time that suits everyone.

## For agents

| Call | Does |
|---|---|
| `GET /api/calendar?from=2027-01-04&to=2027-01-10` | What's on, the calendars, the accounts, and invitations that wait |
| `GET /api/calendar/search?q=dentist` | Finds events |
| `POST /api/calendar/events` with `{"words": "Lunch Friday 1pm"}` | Adds one, from words or from its parts. `"look": true` only says what it would be |
| `GET`, `PUT` and `DELETE /api/calendar/events/{id}` | Reads, changes, deletes one. `scope` is `one`, `following` or `all` for one that repeats |
| `"guests": ["Ann Lee <ann@example.com>"], "tell": true` in either | Asks people to it. Without `tell`, nothing is changed and nobody is told |
| `GET /api/calendar/found/{ref}` | The days to come that a file (`m2`, `x3`) says, and the event each would be. `POST /api/calendar/events` with `{"found": 12}`, its `find`, adds it once |
| `POST /api/calendar/calendars` with `{"url": …}` | Adds a calendar to read |
| `GET /api/calendar/events.ics` | Your own events, as a file |
| `GET` and `POST /api/dav/accounts` | The accounts Fusion keeps in step with |

Anything that emails guests asks you first, in every mode but **Allow everything**. An AI app connected from outside always asks.
