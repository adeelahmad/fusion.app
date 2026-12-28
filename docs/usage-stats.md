# Anonymous usage statistics

Fusion can send a few anonymous numbers once a day, so the project knows how many installs there are, which versions
and systems they run, and which parts of the app get used. **It is off unless you say yes.** On first run the web app
asks once, under the header: *Send anonymous statistics* or *No thanks*. Ignoring the question leaves it off. A
computer that only runs Fusion from the command line is never asked, so it stays off.

![The first-run question under the header: Send anonymous statistics or No thanks](screenshots/brochure/consent.jpg)

## Change your answer

- **Settings › Privacy:** the *Send anonymous usage statistics* switch. The card also shows exactly what the next send
  would be.

  ![Settings › Privacy, off, with the next send shown in full](screenshots/brochure/privacy.jpg)

- **Command line:**

  ```sh
  fusion usage-stats status    # on or off, and why
  fusion usage-stats preview   # the exact JSON the next send would be
  fusion usage-stats on
  fusion usage-stats off
  ```

- **Force it off** on a computer, whatever was chosen: set `FUSION_NO_USAGE_STATS=1`, or the common
  `DO_NOT_TRACK=1`, in the environment Fusion starts in.

Turning it off throws the install id and any waiting counts away. Turning it on again makes a new id, so the two
periods can't be joined.

## What is sent

At most once a day (and once more when Fusion is updated), one request to Google Analytics 4
(`https://www.google-analytics.com/mp/collect`, its Measurement Protocol):

| Field | Example | What it is |
|---|---|---|
| `client_id` | `3f1c…` (32 hex digits) | A random install id, made when you say yes. Not derived from your computer, account or name. |
| `app_version` | `2.19.1` | Fusion's version |
| `os` | `macos`, `linux`, `windows` | The operating system's family, nothing more |
| `arch` | `aarch64`, `x86_64` | The processor kind |
| `fusion_install` event | | Sent with the first send after you say yes |
| `fusion_update` event, `from_version` | `2.19.0` | Sent when the version changed since the last send |
| `fusion_active` event | | Fusion ran that day |
| `fusion_feature` events, `feature` and `uses` | `flows`, `3` | How many changes were made through each part of the app since the last send (at most 20 parts a day) |
| `session_id`, `engagement_time_msec` | `20436`, `1` | The day's number and a fixed 1: Google Analytics needs both to count an active user |
| `non_personalized_ads` | `true` | Tells Google not to use it for ads |

`feature` is one of a fixed list of names built into Fusion (`approvals`, `ask`, `datasets`, `faces`, `flows`, `mail`,
`search`, `tune`, `voices`… the full list is in Settings › Privacy and in `FEATURES` in
[rust/app/src/usage.rs](../rust/app/src/usage.rs)), or `other`. It is the first word after `/api/` of a change you
made in the app, or the name on the same list that Fusion keeps for that feature. It is never a page you looked at or
a search, and nothing you typed or named can end up in it.

Fusion also counts what you use for you alone, on your computer: [What you use](user/what-you-use.md). None of that is
sent, whatever you answer here.

## What is never sent

File names, paths, folder names, transcripts, text, people, names, faces, voices, pictures, the graph, datasets,
settings, API keys, IP addresses you configured, host names, the namespace names, or anything else from your library.
Fusion sends no crash reports and does no update check.

Like any web request, Google sees the address the request came from. Google Analytics 4 does not log or store IP
addresses; it uses them only to work out a rough country and city and then discards them.

## When it can't send

Offline, blocked by a firewall, or Google is down: nothing is shown and nothing is retried more than once an hour.
The counts wait on disk until a send goes through.

## Where it is kept

`usage-stats.json` in Fusion's install folder (the one that holds the namespaces, `~/.config/fusion` by default): your
answer, the install id while it's on, the last version reported, the last send, and the waiting counts. It applies to
every namespace.

## For people building Fusion

A build can send only when it was built with `FUSION_GA_MEASUREMENT_ID` (a GA4 web data stream's measurement id,
`G-…`) and `FUSION_GA_API_SECRET` (a Measurement Protocol API secret for that stream, **Admin › Data streams › the
stream › Measurement Protocol API secrets**). The release workflow reads them from the repository's Actions secrets
of the same names. A build without them never asks and can't send. Setting the same variables at run time overrides
the built-in ones, for testing against GA's debug view. The decision is [ADR-107](../rust/DECISIONS.md).

A new page, a route that changes something, or a feature in `docs/features/features.json` needs its name in
`rust/app/uses.json` ([ADR-165](../rust/DECISIONS.md)): `python3 -I rust/tools/feature_use.py --check` says what is
missing, and CI fails without it. Someone's saved counts mark the features they confirmed as tested with
`python3 -I rust/tools/feature_use.py --apply FILE`, then `make features`.
