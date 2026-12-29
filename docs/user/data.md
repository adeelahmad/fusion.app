# Your data as tables

**Library › Data** shows what you have as tables: your library, spreadsheets and databases you open, and what comes in
from GitHub. Sort them, filter them, count them, ask them questions in SQL, and save the answer as a file.

It only reads. Nothing on this page can change your library or a file you open.

## Your library

| Table | A row for each |
|---|---|
| `recordings` | recording: when, how long, its language and summary |
| `lines` | thing said: who, when and the words |
| `notes`, `files`, `emails` | note, file and email |
| `recording_notes`, `pages` | note you wrote at a moment of a recording, and page you wrote in Fusion |
| `people`, `topics` | person and topic |
| `links`, `claims` | connection between two things, and what was said about them |
| `tags`, `collections`, `projects`, `todos` | the same as elsewhere in Fusion |
| `speakers`, `mentions`, `collection_files`, `file_people`, `email_people` | what joins the others: who is heard in a recording, where a topic comes up, what's in a collection, who a file is about, who an email is from and to |

Press a table to open it. Then:

- **Search** finds words anywhere in a row.
- **Filter** keeps the rows where a column is something, has a word, or is more or less than a number or a date.
- **Count by** shows how many rows there are for each value of a column. Press a value to keep only those.
- Press a column's name to sort by it, and again to turn it round.
- Press a row to see all of it. A value that points to another table is a link to the row it means.

What you see is in the page's address, so Back takes the last change off, and a bookmark brings the same view back.

## Spreadsheets and databases

Press **Open a file**, or paste the path of one on the computer Fusion runs on. CSV, TSV, JSON, JSON Lines, Excel, OpenDocument
and SQLite files open. A file opened by its path stays where it is, and a change to it shows the next time you look.
A file sent from another device is kept by Fusion until you take it off the list.

Up to 500,000 rows of a sheet are read. A SQLite file can be any size.

## Ask in SQL

Press **Ask in SQL** on any table. One `SELECT` at a time, in SQLite's SQL, with the tables listed beside it.

Who talked the most:

```sql
SELECT p.name, count(*) AS lines
FROM lines l JOIN people p ON p.id = l.person_id
GROUP BY p.id ORDER BY lines DESC
```

Put a name with a colon where something is to be filled in, such as `WHERE harbour = :harbour`, and Fusion asks for it
each time. Press **Save** to keep a query on the Data page.

You don't have to write SQL. Ask the assistant "how many hours did I record each month?" and it writes the query, and
AI apps connected to Fusion can do the same.

A query that takes over 20 seconds is stopped. The **SQL** tab on the System page is a different thing: it reads
Fusion's own tables as they are stored, which change between versions.

## Ask the graph

SQL is good at counting. For how things are connected, press **Ask the graph** and ask in Cypher, the language graph
databases use. Pick one of the questions under **Start from** and change it, or write your own:

```cypher
MATCH p = shortestPath((a:Person {name: $first})-[*..6]-(b:Person {name: $second}))
RETURN p
```

`$first` and `$second` are asked for when you run it. When the answer has links in it, it's drawn as a map above the rows.
Press a name to open that person, topic or file.

| Things | |
|---|---|
| `Person` | someone Fusion knows. A topic that is one of them is the same thing here |
| `Topic` | a topic, also under its own type: `Location`, `Organization`, `Event` and so on |
| `Recording`, `File` | a file is also under its kind, such as `Picture` or `WebPage` |
| `Collection`, `Project`, `Todo`, `Tag`, `Claim` | the same as elsewhere in Fusion |

| Links | |
|---|---|
| `(Person)-[:SPOKE_IN]->(Recording)` | with `minutes` and `lines` |
| `(Topic)-[:MENTIONED_IN]->(Recording or File)` | with `times` |
| `(Topic)-[…]->(Topic)` | what was said about the two, such as `WORKS_FOR` or `LIVES_IN` |
| `(Person)-[:SENT]->(Email)`, `(Person)-[:RECEIVED]->(Email)` | who an email is from and to |
| `(File)-[:ABOUT]->(Person)`, `-[:TAGGED]->(Tag)`, `-[:IN]->(Collection)` | what a file is about and where it's kept |
| `PART_OF`, `FOR`, `SAID_IN` | a file in a file, a to-do in a project, a claim in a recording |

The page lists what your own library has under the query.

These work out something about every thing on the graph:

| | |
|---|---|
| `CALL pagerank() YIELD node, score` | how much points to it |
| `CALL betweenness() YIELD node, score` | how often it sits between others |
| `CALL communities() YIELD node, community` | the group it belongs to |
| `CALL components() YIELD node, component` | the island it's on |
| `CALL degree() YIELD node, links` | how many links it has |

A query can only read. `CREATE`, `MERGE`, `SET` and `DELETE` are refused.

Or ask the assistant "how are Wren and Finch connected?", and it writes the query.

## Save it as a file

**Save as a file** takes what's on the screen, with its filters and order:

- **CSV** for a spreadsheet, **JSON**, or **SQLite**.
- **A page anyone can open**: one HTML file with the rows in it. Whoever you give it to can search and sort them in any
  browser, with nothing to install and nothing sent anywhere. Say where the data is from and what others may do with it,
  and the page says so too.

## GitHub

Under **GitHub**, type one of these and press **Bring in**:

- `owner/name` for one repository;
- a person's or an organisation's name for all of theirs;
- `stars of name` for what they've starred.

The README, issues, pull requests, comments, commits and releases come in. After that Fusion looks again by itself, once
a day unless you say otherwise, and takes only what's new.

They're tables on this page, and the words people wrote are also Markdown files in `added/GitHub` in Fusion's folder.
Search, Ask and the graph read those like any other note.

Public repositories need no account. GitHub allows 60 requests an hour without a token, which is enough for a small
repository; Fusion waits and carries on when it reaches the limit. For private ones, or many, add a token under
**Marketplace**. It's the same one, and one that can only read is enough.

**Stop** leaves what came in where it is.
