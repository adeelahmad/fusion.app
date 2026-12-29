# Your calendar

Every calendar you use, in one place, with events of your own and the invitations in your email. Open **Home › Calendar**.
What's on is also in your [briefings](briefing.md).

## Add your calendar

Press **Add a calendar**, pick where it is, and paste its address.

| Where it is | Where its address is |
|---|---|
| Google Calendar | On a computer, open calendar.google.com, then **Settings**. Choose your calendar under **Settings for my calendars**. Under **Integrate calendar**, copy **Secret address in iCal format** |
| Apple (iCloud) | In the Calendar app, press the sharing or info button beside the calendar, turn on **Public Calendar**, and copy its link |
| Outlook.com and Microsoft 365 | On the web, open **Settings › Calendar › Shared calendars**. Under **Publish a calendar**, choose the calendar, let it show all details, press **Publish**, and copy the ICS link |
| Anywhere else | Look for an iCal, ICS or webcal address |

**Treat the address like a password.** Whoever has it can read the calendar. Fusion keeps it on your computer, never shows it
again and never puts it in a log. If it gets out, reset it where it came from. At work or school, sharing by address may be
turned off by whoever runs it.

An iCloud link is public to anyone who has it. To keep the calendar private, export it from the Calendar app on a Mac
(**File › Export**) and add the `.ics` file instead. A file doesn't change by itself, so add it again when it's old.

A calendar on your own network (Nextcloud at home, say) is read once you add its host in **Settings › Ask**, under **Hosts on your
network pages may still be read from**.

Fusion looks for changes every hour or so. **Look for changes now** does it at once. Google and Outlook can take some hours
to put a change in the address.

**Fusion only reads your calendars.** To change an event of theirs, open it where it's from.

## Events of your own

Press **New event**: what it is, when, where, how often it repeats. In the notes, type **@** to link a person, a file or
anything else in Fusion. These are kept by Fusion on your computer.

Deleting one that repeats asks whether you mean that day or all of them.

**Save your own events as a file** gives an `.ics` file any calendar app can open.

## Invitations in your email

If Fusion [reads your email](email.md), it finds the invitations in it:

- one from somebody you know goes on the calendar;
- one from anybody else waits at the top for your **Yes** or **No**, so junk mail can't fill your day;
- one that's moved or called off is changed here too.

Fusion doesn't answer the sender. Do that in your email.

## Show, rename, remove

Under **Your calendars**, the switch hides one from the page and the briefings. **Change** gives it a name or a colour of your own.
**Remove** stops reading it; the calendar itself stays where it is.

## What it doesn't do yet

- It doesn't read the calendars on a Mac or iPhone by itself. Add them by address.
- It doesn't write to Google, Apple or Outlook.
- It doesn't remind you just before an event.

## For agents

| Call | Does |
|---|---|
| `GET /api/calendar?from=2027-01-04&to=2027-01-10` | What's on, the calendars, and invitations that wait |
| `POST /api/calendar/events`, `PUT` and `DELETE /api/calendar/events/{id}` | Your own events |
| `POST /api/calendar/calendars` with `{"url": …}` | Adds a calendar |
| `GET /api/calendar/events.ics` | Your own events, as a file |
