# Documents and family

Fusion can keep the papers of everyone you look after, such as passports, school reports, leases and vaccination records, under the
person they belong to. It reads each one, says what it is, whose, and when it runs out. You say yes.

![People › Family: a family tree, and a question to answer with Yes or No](../screenshots/brochure/family.jpg)

It's free. Rules on your computer do the reading. There's no account, no AI service and nothing to pay.

## Add documents

Do any of these. They all end the same way.

- **Drop a file, or a whole folder,** on **People › Documents**, or on the **Documents** tab of someone's page.
- **Scan a paper** in Capture in the [iPhone and iPad app](iphone.md), and file it there with a tap. Without the app,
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

## One document, several people

Add everyone it belongs to. A lease with two tenants shows on both their pages, and it's still one file. Documents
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
signature, and Other. Only the ones you use show. Pick **New section…** to make your own, such as one for a country.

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

## In workflows

The last step of the built-in document, email and picture workflows is **Suggest whose document it is**
(`people.papers`). It can go in your own workflows too.

## For agents

`GET /api/papers` lists documents (`person`, `section`, `state=waiting`, `due=1`, `q`), `PUT /api/papers/{id}` files or
changes one, `POST /api/papers/{id}/state` files, leaves out or puts back a suggestion, and `POST /api/papers/state`
does several. `GET /api/family` gives the relationships, `POST /api/family/ties` with `{"person": "John", "other":
"Foo", "word": "mother"}` adds one. `POST /api/papers/{id}/show`, which gives hidden values, is refused to agents.
The MCP server's `list_documents` and `list_family` are read-only and never carry a hidden value.
