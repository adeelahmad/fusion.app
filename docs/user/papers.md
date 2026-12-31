# Documents and family

Fusion can keep the papers of everyone you look after, such as passports, school reports, leases and vaccination records, under the
person they belong to. It reads each one, says what it is, whose, and when it runs out. You say yes.

![People › Family: a family tree, and a question to answer with Yes or No](../screenshots/brochure/family.jpg)

It's free. Rules on your computer do the reading. There's no account, no AI service and nothing to pay.

## Add documents

Do any of these. They all end the same way.

- **Drop a file, or a whole folder,** on **People › Documents**, or on the **Documents** tab of someone's page. Or press
  the box there and choose them.
- **Add it from your phone.** Documents in the [iPhone and iPad app](iphone.md) has **Scan**, **Files**, **Photos** and
  **Camera**, and you file it there with a tap. From someone's own documents, it's added as theirs. Without the app,
  take a picture with your phone and add it the same way. Fusion reads the words off it first, with a
  model it downloads once.
- **Forward it by email** to an account Fusion reads. Fusion suggests the attachment, not the email.
- **Look through my files** on the Documents page goes over everything already in your library.

Each one comes up under **To file** with what Fusion makes of it: "Passport. John Foo · Identity · Expires in 100 days".
Then:

- **File it** files it as it stands. **File all** does every one that's waiting.
- **Change** corrects anything first: whose it is, the section, the name, a field.
- **No** leaves it out, and Fusion won't ask about it again.

Every answer has **Undo**. Nothing is ever filed until you say so. What waits is also in [To review](to-review.md).

A file dropped on someone's page is taken as theirs, even when Fusion can't tell what it is.

A name Fusion doesn't know yet is shown as **new in People**, and filing the document adds that person. Birth and marriage certificates and leases
are also recognised in Spanish, French, German, Italian and Portuguese; other papers in those languages you name yourself with **Change**.

## See the document itself

**People › Documents** shows every document by its first page. Choose one and the whole document opens beside the list, with whose it is,
its dates and its fields under it. On a phone it opens over the page. To see plain rows instead, choose **List**; Fusion remembers which.

- A PDF shows its pages, a photo or a scan the picture, a Word file its pages with their fonts and tables, and a spreadsheet its rows, a
  button for each sheet. Slides, text files, Markdown, web pages and books show their words.
- Under **To file**, press a document's small picture to read it before you say yes.
- The files in your library show the same way, and so does each document's own page, where **Text** switches to the words Fusion read, with
  names marked and Find.
- It's read straight from the file, so it shows before any workflow has run. If the file's disk isn't connected, Fusion says so and shows the
  words it read before.

Showing a document shows what's printed on it, a passport's number too. The number stays hidden in its fields until you press **Show**.

## One document, several people

Add everyone it belongs to, or nobody: a manual or a pet's vet record is no one person's. A lease with two tenants shows on both their pages, and it's still one file. Documents
never spread by themselves: what's your mother's doesn't show on your page because she's your mother.

## Keep them up to date

- **A newer one takes the old one's place.** When the new passport comes in, Fusion says which one it takes the place
  of. File it, and the old one moves to **Old and replaced**. This works for papers that are renewed: passports,
  visas, licences, ID and health cards, leases, home and car insurance, car registration. Reports and certificates all stay current.
- **What's running out comes up by itself**, in To review and on the person's page: 180 days ahead for passports and
  visas, 60 days for the rest. Press **Got it** and it stays quiet until it expires.
- If Fusion has it wrong, **Change › Is it the current one?** settles it.

## Sections and fields

The sections are Identity, Health, Education, Home, Money and banking, Work, Visas and travel, Car, Legal, Photos and
signature, and Other. They're yours to change. Pick **New section…** while filing a document, or open **Sections and kinds** from
Documents, on your computer or your phone, to:

- add a section, rename any, move it up or down, or take it away. You say where its documents go; none is deleted.
- add a kind of document. Give it the words that are on every one, such as "vet record", and Fusion suggests files that
  say them. List what to read off it, such as a date or a number, and which of those to keep hidden.
- rename a kind, move it to another section, or take it away so it isn't suggested any more.
- put back anything Fusion came with. *Other* can be renamed but not taken away.

Each type of document has its usual fields. Add your own with **Add a field**, or remove any. For details about the
person rather than a paper, use the **Fields** tab on their page.

## Hidden numbers

Passport, card, account and tax numbers show as `••••••` until you press **Show**, and hide again after a minute. The
lock beside a field hides or shows any other. A hidden value:

- isn't in lists or in the search on the Documents page;
- is taken out of anything sent to an AI model that isn't on this computer or your own network, to a connected app
  (MCP), to Telegram and to web searches;
- is taken out of datasets, and a dataset that holds one can't be exported;
- is taken out of the words your iPhone or iPad shows from a file, an answer or a search. The file itself opens whole;
- isn't in what your other devices get through sync, or in the log.

A picture of a document can't have its number taken out, so Fusion won't send that picture to an AI model elsewhere.

Fusion hides what it knows is there. If it didn't read a number, it can't look for it, so check the fields of the
documents that matter. The file itself is as you gave it: anyone who can open it can read it.

Don't keep passwords here. A password manager is made for that.

## Family

**People › Family** shows who is what to whom, a generation a row. Pick someone and add who's close to them: "John's
mother is Foo". Say it once and it reads both ways. A name Fusion doesn't know yet is added to People.

Use your own words: mother, wife, aunt, friend, doctor, or maa, bhai and khala. A word Fusion doesn't know is kept
as you wrote it.

When something seems to follow, such as two children of the same mother being siblings, Fusion asks. It never assumes, and it never works out who's
related from faces or voices. Friends and colleagues are listed under the picture.

## Birthdays

**People › Birthdays** lists everyone's, the nearest first, with how old they'll be. Press **Add a birthday**, say who and which
day, and leave out the year if you don't know it. Anniversaries and other days, such as a first day at school, go there too.

- **Fusion reminds you** a week before and on the day, on your computer and your phone. Pick another time for each one, or none.
- **Home says whose is next** in the week before.
- **Keep a note** of what they'd like. Type @ in it to link a person, a file or anything else.
- **Their own page** shows it too, and it can be added there.

When a passport or a birth certificate you filed says a birthday, Fusion asks "Is this right?". Yes writes it down; No means it
won't ask again. Nothing is ever worked out from a face or a voice.

## In workflows

The last step of the built-in document, email and picture workflows is **Suggest whose document it is**
(`people.papers`). It can go in your own workflows too.

## For agents

`GET /api/papers` lists documents (`person`, `section`, `state=waiting`, `due=1`, `q`), `PUT /api/papers/{id}` files or
changes one, `POST /api/papers/{id}/state` files, leaves out or puts back a suggestion, and `POST /api/papers/state`
does several. `GET /api/papers/setup` gives the sections and kinds, changed with `PUT` and `DELETE` on `/api/papers/sections` and
`/api/papers/types`. `GET /api/dates` lists birthdays (`person`, `days=30`), and `POST /api/dates` with `{"person": "John", "date":
"3 April 1990"}` adds one. `GET /api/family` gives the relationships, `POST /api/family/ties` with `{"person": "John", "other":
"Foo", "word": "mother"}` adds one. `POST /api/papers/{id}/show`, which gives hidden values, is refused to agents.
The MCP server's `list_documents` and `list_family` are read-only and never carry a hidden value.
