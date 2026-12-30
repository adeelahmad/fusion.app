# The day page

**Calendar › Days** puts one day together: everything Fusion has from it, by the time it happened. It stores nothing of
its own; it reads what's already there.

- **Recordings** made that day (when the file was made, or last changed), with how long each is and the home it's
  filed in.
- **Files** from that day: documents, emails and pictures, by their own date (when a photo was taken or an email
  sent), else when they were last changed.
- **People heard** in that day's recordings, the most mentioned first.
- **Filed in a home**: what you filed that day, and where.
- **Notes** you wrote that day, and on which recording.

**Back** and **Next** jump to the nearest day before or after with a recording or a file, so empty days are skipped.
Pick any day in the date box (Enter opens it); **Today** comes back. The address is `/day/2026-12-13`, so a day can be
bookmarked.

Days follow your computer's time zone.

## For agents

`GET /api/day?date=2026-12-13` gives the same day (the computer's time zone; today when left out), or
`GET /api/day?from=<seconds>&to=<seconds>` for any span. The answer has `recordings`, `files`, `people`, `filed`,
`notes`, `counts`, and `prev` and `next` (the nearest times with something in them).

The MCP server's `get_day` tool (read-only) gives it to a model, with recordings citable as `[#id]`.
