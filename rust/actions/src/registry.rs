//! The named actions: one line each. A feature that adds routes gets tools here with a line per action; every
//! route is in reach anyway through `fusion_api` (routes.json), so a line is for what an agent does often.
//!
//! `act(name, area, method, path, params, risk, summary)`; `.undo(action, "to=from ...")` when another action puts
//! it back; `.say("what people say | another way")` for finding it; `.named("id=collections")` when its id may be given as a
//! name; `.with(r#"{..}"#)` for arguments it has unless given. More of them, one line each: more.rs. Params: `name` (a string), `name:integer`, `name:boolean`, `name:array`, `name:object`, `!` = required.

use crate::Risk::{Change, Destructive, Local, Paid, Read};
use crate::{Action, act};

pub static ACTIONS: &[Action] = &[
    // ---------------------------------------------------------------- Find
    act(
        "search",
        "Find",
        "GET",
        "/api/search",
        "q! per_page:integer",
        Read,
        "Search everything by words: recordings' transcripts, titles, notes and fields. Filters like speaker:John year:2024 work in q.",
    )
    .say("find recordings about | search my recordings for"),
    act(
        "search_all",
        "Find",
        "GET",
        "/api/search/all",
        "q! tab:all|recordings|videos|pictures|documents|email|people page:integer per:integer sort when:hour|day|week|month|year from to type filetype person folder site lang collection tag",
        Read,
        "One ranked list over every kind of file, by words and meaning, with Google's operators in q (\"a phrase\", -word, OR, filetype:pdf, before:2024, person:John). tab: all, recordings, videos, pictures, documents, email or people. when: hour, day, week, month or year.",
    )
    .parts("q=what to look for, in a few words;when=how recent")
    .say("search my files for | find documents about"),
    act(
        "answer_search",
        "Find",
        "GET",
        "/api/search/answer",
        "q! ask:integer",
        Read,
        "A short answer to a question, written from the files a search finds, with the files it cites. ask 1: answer even when q isn't put as a question.",
    ),
    act(
        "find_anything",
        "Find",
        "GET",
        "/api/find",
        "q!",
        Read,
        "Find anything by name: recordings, people, collections, topics, datasets, pages of the app.",
    )
    .say("go to | where is"),
    act(
        "search_resources",
        "Find",
        "GET",
        "/api/resources/search",
        "q! kind lang limit:integer",
        Read,
        "Search every file Fusion took in (documents, pictures, videos, email, web pages) by words, kind and language.",
    ),
    act(
        "search_results",
        "Find",
        "GET",
        "/api/resources/results",
        "q node label limit:integer",
        Read,
        "What Fusion's nodes found in files (labels, faces, text, facts), filtered like node:image.ocr label:car.",
    ),
    act(
        "graph_search",
        "Find",
        "GET",
        "/api/graph/search",
        "q!",
        Read,
        "Find people, places, organisations and things in the knowledge graph by name.",
    ),
    act(
        "graph_ask",
        "Find",
        "POST",
        "/api/graph/ask",
        "question! mode",
        Read,
        "Ask the knowledge graph a question in plain words; answers from the graph's relations.",
    ),
    act(
        "dashboard",
        "Find",
        "GET",
        "/api/dashboard",
        "",
        Read,
        "The library at a glance: how many recordings, hours, people, files of each kind, what's waiting.",
    )
    .say("how big is my library | overview | how many recordings do I have"),
    // ---------------------------------------------------------------- Library
    act(
        "list_resources",
        "Library",
        "GET",
        "/api/resources",
        "kind lang limit:integer offset:integer",
        Read,
        "List files by kind (document, picture, video, email, web, audio) and language.",
    )
    .say("show my documents | list my pictures | list my videos"),
    act(
        "resource_info",
        "Library",
        "GET",
        "/api/resources/{id}",
        "",
        Read,
        "Open one file: its kind, facts, derivatives and what was found in it.",
    )
    .say("open this file"),
    act(
        "resource_kinds",
        "Library",
        "GET",
        "/api/resources/kinds",
        "",
        Read,
        "How many files of each kind there are.",
    ),
    act(
        "recording_info",
        "Library",
        "GET",
        "/api/files/{id}",
        "",
        Read,
        "Open one recording: its facts, speakers and transcript lines.",
    )
    .say("open this recording | show the transcript"),
    act(
        "recording_meta",
        "Library",
        "PATCH",
        "/api/files/{id}/meta",
        "title description notes fields:object",
        Change,
        "Change a recording's title, description, notes or fields.",
    )
    .say("rename this recording | change the title | write a description"),
    act(
        "languages",
        "Library",
        "GET",
        "/api/languages",
        "",
        Read,
        "The languages of the files and recordings (BCP-47) and how many of each.",
    )
    .say("which languages are my recordings in"),
    act(
        "duplicates_scan",
        "Library",
        "POST",
        "/api/dedup/scan",
        "scope query collections:array same:boolean",
        Change,
        "Look for duplicate recordings and files (a background job).",
    )
    .say("find duplicate recordings"),
    act(
        "partial_recordings",
        "Library",
        "GET",
        "/api/files/partial",
        "limit:integer",
        Read,
        "Recordings transcribed only in part (voice rules left some speakers' parts out), with how many lines were left out.",
    )
    .say("which recordings are not finished"),
    act(
        "transcribe_rest",
        "Library",
        "POST",
        "/api/files/{id}/transcribe-rest",
        "",
        Change,
        "Transcribe the rest of one recording: only what its lines don't cover yet, merged in; old lines and corrections stay (a background job).",
    )
    .say("finish transcribing this recording"),
    act(
        "transcribe_rest_many",
        "Library",
        "POST",
        "/api/files/transcribe-rest",
        "ids:array all:boolean",
        Change,
        "Transcribe the rest of these recordings (ids), or of every partly transcribed one (all: true), as one background job.",
    )
    .say("transcribe the rest of everything"),
    // ---------------------------------------------------------------- Tags and metadata
    act(
        "tags",
        "Tags",
        "GET",
        "/api/tags",
        "",
        Read,
        "Every tag, with how many files have it.",
    )
    .say("show my tags | list the tags | the labels I use"),
    act(
        "tagged",
        "Tags",
        "GET",
        "/api/tags/resources",
        "tag!",
        Read,
        "The files that have a tag.",
    )
    .say("files tagged"),
    act(
        "tag_add",
        "Tags",
        "POST",
        "/api/resources/{target}/tags",
        "add:array!",
        Change,
        "Tag a file (target: x12 for a file, m12 for a recording). add: the tags.",
    )
    .parts("target=the file, like x12, or m12 for a recording;add=the tags")
    .say("tag this as | add a tag | put a label on a file")
    .undo("tag_remove", "remove=add"),
    act(
        "tag_remove",
        "Tags",
        "POST",
        "/api/resources/{target}/tags",
        "remove:array!",
        Change,
        "Take tags off a file.",
    )
    .say("untag | remove the tag")
    .undo("tag_add", "add=remove"),
    act(
        "tag_files",
        "Tags",
        "POST",
        "/api/tags/files",
        "files:array! add:array!",
        Change,
        "Tag many files at once. files: their refs (x12, or m5 for a recording), such as search_everything finds; add: the tags.",
    )
    .undo("untag_files", "remove=add"),
    act(
        "untag_files",
        "Tags",
        "POST",
        "/api/tags/files",
        "files:array! remove:array!",
        Change,
        "Take tags off many files at once.",
    )
    .undo("tag_files", "add=remove"),
    act(
        "metadata",
        "Tags",
        "GET",
        "/api/resources/{target}/metadata",
        "",
        Read,
        "A file's metadata: fields, dates, places, people.",
    ),
    // ---------------------------------------------------------------- Collections
    act(
        "collections",
        "Collections",
        "GET",
        "/api/collections",
        "",
        Read,
        "Every collection with its size.",
    )
    .say("show my collections | list collections"),
    act(
        "collection",
        "Collections",
        "GET",
        "/api/collections/{id}",
        "",
        Read,
        "One collection and what's in it.",
    )
    .say("what is in the collection | open the collection")
    .named("id=collections"),
    act(
        "collection_create",
        "Collections",
        "POST",
        "/api/collections",
        "name! description from_search text",
        Change,
        "Make a collection: empty, from a search (from_search: the words), or from rules (text).",
    )
    .say("make a collection | create a new collection called | group these recordings")
    .undo("collection_delete", ""),
    act(
        "collection_add",
        "Collections",
        "POST",
        "/api/collections/{cid}/items",
        "ids:array!",
        Change,
        "Put recordings into a collection.",
    )
    .say("put this in the collection | add to my collection")
    .named("cid=collections")
    .with(r#"{"action": "add"}"#)
    .undo("collection_remove", ""),
    act(
        "collection_remove",
        "Collections",
        "POST",
        "/api/collections/{cid}/items",
        "ids:array!",
        Change,
        "Take recordings out of a collection.",
    )
    .say("take this out of the collection")
    .named("cid=collections")
    .with(r#"{"action": "remove"}"#)
    .undo("collection_add", ""),
    act(
        "collection_rename",
        "Collections",
        "PATCH",
        "/api/collections/{id}",
        "name description starred:boolean",
        Change,
        "Rename a collection, change its description or star it.",
    )
    .parts("id=the collection as it is called now;name=its new name")
    .say("rename the collection | star the collection")
    .named("id=collections"),
    act(
        "collection_delete",
        "Collections",
        "DELETE",
        "/api/collections/{id}",
        "",
        Destructive,
        "Delete a collection (the recordings stay).",
    )
    .say("delete the collection")
    .named("id=collections"),
    // ---------------------------------------------------------------- People
    act(
        "people",
        "People",
        "GET",
        "/api/speakers",
        "",
        Read,
        "The people whose voices are named, with how much each speaks.",
    )
    .say("who do I talk to most | list the people | everyone I know | who are the people in here"),
    act(
        "person",
        "People",
        "GET",
        "/api/people/{name}",
        "",
        Read,
        "One person: voices, faces, recordings, mentions, email.",
    )
    .say("tell me about this person | who is"),
    act(
        "person_files",
        "People",
        "GET",
        "/api/people/{name}/resources",
        "",
        Read,
        "The files a person is in or is about.",
    )
    .say("files about this person"),
    act(
        "people_graph",
        "People",
        "GET",
        "/api/graph/people",
        "name",
        Read,
        "People ranked by how connected they are, and their clusters.",
    )
    .say("who is most connected"),
    act(
        "catch_up",
        "People",
        "GET",
        "/api/catch-up",
        "",
        Read,
        "Everyone the owner talks with, those with something to keep, ask about or say first: what they said they'd do, what's coming up in someone's life, and who they haven't talked to for longer than usual.",
    )
    .say("who should I call | what did I promise | who have I not talked to in a while | whom have I not spoken to in a while"),
    act(
        "catch_up_person",
        "People",
        "GET",
        "/api/catch-up/person/{name}",
        "older:integer",
        Read,
        "What to know before seeing or calling someone: what the owner said they'd do for them, what they said they'd do, what to ask about, and the last times they talked, each with the words and the moment. older 1: what was said long ago too.",
    )
    .say("what should I ask Foo about | before I meet"),
    act(
        "catch_up_add",
        "People",
        "POST",
        "/api/catch-up/items",
        "person! kind:promise|note side:mine|theirs text! due",
        Change,
        "Write down a promise or note about someone. kind: promise or note; side: mine (the owner will do it) or theirs; due: YYYY-MM-DD.",
    )
    .parts("person=who it is about;text=what was promised, in a few words;due=the day, as YYYY-MM-DD")
    .say("remind me that I promised | I told John I would | he said he would bring it, write that down | I owe someone money | note down what I owe him | keep track of what she promised to send me"),
    act(
        "catch_up_mark",
        "People",
        "PATCH",
        "/api/catch-up/items/{id}",
        "state text due",
        Change,
        "Mark a promise done, not a promise (no) or open again, or change its words or day.",
    )
    .say("I did that promise | mark the promise done"),
    act(
        "worth_knowing",
        "People",
        "GET",
        "/api/noticed",
        "all:integer",
        Read,
        "What the files say together that no one of them says: a trip on a day promised to someone, a passport that runs out too soon, food a guest can't have, a bill above the price agreed. Each has the steps it rests on, with their words and where they are; sure false means it's a guess, so say so. waiting: files not read yet.",
    ),
    act(
        "documents_of",
        "People",
        "GET",
        "/api/papers",
        "person section state q due:integer",
        Read,
        "Documents filed under people (passports, school reports, leases...), each with its section, fields, expiry and what took its place. Hidden numbers are never given. state: filed (default), waiting (suggested, not accepted yet), no or any; due 1: expiring or expired.",
    )
    .say("show Mum's documents | where is my passport"),
    act(
        "document_details",
        "People",
        "GET",
        "/api/papers/{id}",
        "",
        Read,
        "One file as a document: what it is, whose and its fields; for a file not filed yet, what it seems to be. id: x12.",
    )
    .say("what is this document"),
    act(
        "file_document",
        "People",
        "PUT",
        "/api/papers/{id}",
        "people:array section type title note fields:array old:boolean",
        Change,
        "File a document under one or more people, or change how it's filed. section: identity, health, education, home, money, work, travel, vehicle, legal, photos, other or the owner's own word; fields: [{key, label, value}] (a hidden one given without a value stays as it is).",
    )
    .say("file this under John | this is John's passport"),
    act(
        "accept_documents",
        "People",
        "POST",
        "/api/papers/state",
        "ids:array! state!",
        Change,
        "Accept suggested documents (state filed), leave them out (no), or put them back to wait (waiting). ids: [x12, x13].",
    )
    .say("accept the suggested documents"),
    act(
        "find_documents",
        "People",
        "POST",
        "/api/papers/look",
        "",
        Change,
        "Look through every file not filed yet for documents, by rules on this computer; what's found waits on Review.",
    )
    .say("look for documents to file"),
    act(
        "family",
        "People",
        "GET",
        "/api/family",
        "person",
        Read,
        "How people are related, as the owner said it: ties (src is src_word to dst), and maybe (what might follow, to ask the owner, never a fact).",
    )
    .say("how are we related | show my family"),
    act(
        "relate_people",
        "People",
        "POST",
        "/api/family/ties",
        "person! other! word!",
        Change,
        "Say how two people are related: other is person's word (person John, other Ann, word mother: Ann is John's mother). Only what the owner said, never a guess.",
    )
    .say("Ann is John's mother | Foo is my sister"),
    act(
        "unrelate_people",
        "People",
        "DELETE",
        "/api/family/ties/{id}",
        "",
        Change,
        "Take a relationship away (its id from family).",
    )
    .say("they aren't related"),
    act(
        "name_speakers",
        "People",
        "POST",
        "/api/speakers/name",
        "ids:array! name!",
        Change,
        "Name voices (speaker ids) as a person.",
    )
    .parts("ids=the voices, by number;name=the person")
    .say("that voice is John | name this speaker")
    .undo("unname_speakers", ""),
    act(
        "unname_speakers",
        "People",
        "POST",
        "/api/speakers/unname",
        "ids:array!",
        Change,
        "Take the name off voices.",
    ),
    act(
        "people_merge",
        "People",
        "POST",
        "/api/people/merge",
        "into! names:array!",
        Change,
        "Merge people who are the same person into one (Unmerge puts them back from the person's page).",
    )
    .parts("into=the name to keep;names=the other names")
    .say("these two are the same person | merge people | join duplicate people"),
    act(
        "faces",
        "People",
        "GET",
        "/api/faces",
        "",
        Read,
        "Faces found, grouped, with their names.",
    )
    .say("show the faces"),
    act(
        "faces_name",
        "People",
        "POST",
        "/api/faces/name",
        "group name! prints:array",
        Change,
        "Name a group of faces (or some prints) as a person.",
    )
    .say("this face is Foo | name this face")
    .undo("faces_unname", ""),
    act(
        "faces_unname",
        "People",
        "POST",
        "/api/faces/unname",
        "prints:array!",
        Change,
        "Take the name off faces.",
    ),
    // ---------------------------------------------------------------- Organise
    act(
        "homes",
        "Organise",
        "GET",
        "/api/homes",
        "",
        Read,
        "The homes (projects, areas, resources, archive) and what's filed in each.",
    )
    .say("my projects and areas | list my projects"),
    act(
        "home_create",
        "Organise",
        "POST",
        "/api/homes",
        "name! kind! parent_id:integer",
        Change,
        "Make a home (kind: project, area, resource).",
    )
    .say("make a project | new area")
    .undo("home_delete", ""),
    act(
        "todos",
        "Organise",
        "GET",
        "/api/todos",
        "home:integer done",
        Read,
        "The to-dos on the to-do list itself, all or in one home (done=1: the ones ticked off too).",
    )
    .say("show the to-dos of a project")
    .named("home=homes"),
    act(
        "todo_add",
        "Organise",
        "POST",
        "/api/todos",
        "text! home home_id:integer due",
        Change,
        "Add a to-do (home: a project's or area's name; due: YYYY-MM-DD).",
    )
    .undo("todo_delete", "")
    .parts("text=what there is to do, in a few words;home=the project or area it belongs to, if one was named;due=the day, as YYYY-MM-DD, if one was named")
    .say("add buy milk to my to-do list | add a to-do | remind me to call the bank | add this to my list"),
    act(
        "todo_change",
        "Organise",
        "PATCH",
        "/api/todos/{id}",
        "done:boolean text home home_id:integer due deleted:boolean",
        Change,
        "Tick a to-do off, rename it, or change its home or day.",
    )
    .say("change the day of a to-do | rename a to-do")
    .named("id=todos"),
    act(
        "todo_delete",
        "Organise",
        "DELETE",
        "/api/todos/{id}",
        "",
        Change,
        "Delete a to-do (todo_change with deleted=false brings it back).",
    )
    .say("delete a to-do | take it off my to-do list")
    .named("id=todos"),
    act(
        "home_file",
        "Organise",
        "PUT",
        "/api/homes/file",
        "home_id:integer! targets:array!",
        Change,
        "File things (x12 for a file, m34 for a recording, c5 for a collection) in a home.",
    )
    .say("file this under | move this to the project")
    .named("home_id=homes"),
    act(
        "home_delete",
        "Organise",
        "DELETE",
        "/api/homes/{id}",
        "",
        Destructive,
        "Delete a home (what's filed in it goes back to Needs a home).",
    )
    .named("id=homes"),
    act(
        "kinds",
        "Organise",
        "GET",
        "/api/kinds",
        "",
        Read,
        "The kinds (classes) things are sorted into and their relations.",
    )
    .say("what kinds of things are there"),
    act(
        "namespaces",
        "Organise",
        "GET",
        "/api/namespaces",
        "",
        Read,
        "The namespaces (Work, Home...) and which is in use.",
    )
    .say("which spaces do I have"),
    // ---------------------------------------------------------------- Graph
    act(
        "graph_status",
        "Graph",
        "GET",
        "/api/graph/status",
        "",
        Read,
        "How big the knowledge graph is and what's waiting to be read.",
    )
    .say("how big is the graph"),
    act(
        "graph_build",
        "Graph",
        "POST",
        "/api/graph/build",
        "ids:array collection all:boolean force:boolean",
        Change,
        "Read recordings into the knowledge graph (ids, a collection, or all).",
    )
    .say("build the knowledge graph | update the graph"),
    act(
        "graph_merge",
        "Graph",
        "POST",
        "/api/graph/merge",
        "keep:integer! ids:array!",
        Change,
        "Merge graph entities that are the same thing into one.",
    ),
    act(
        "graph_snapshot",
        "Graph",
        "POST",
        "/api/graph/snapshots",
        "name!",
        Change,
        "Keep a snapshot of the graph (to go back to before big changes).",
    )
    .say("save a snapshot of the graph"),
    // ---------------------------------------------------------------- Your dictionary (ADR-138)
    act(
        "dictionary",
        "Dictionary",
        "GET",
        "/api/dictionary",
        "q kind limit:integer",
        Read,
        "The owner's own words and snippets, typed for them by Fusion's keyboards. kind: word or snippet.",
    )
    .say("my dictionary | my snippets"),
    act(
        "dictionary_ideas",
        "Dictionary",
        "GET",
        "/api/dictionary/ideas",
        "limit:integer",
        Read,
        "Words and lines the archive suggests for the dictionary: names, corrected words, lines used again and again.",
    )
    .say("suggest words for my dictionary"),
    act(
        "dictionary_add",
        "Dictionary",
        "POST",
        "/api/dictionary",
        "text! kind:word|snippet shortcut note lang",
        Change,
        "Add a word (kind word) or a snippet (kind snippet: a text its shortcut types).",
    )
    .parts("text=the word, or the whole text a snippet types;shortcut=what you type to get the snippet")
    .say("add a word to my dictionary | make a snippet | add a shortcut that types"),
    act(
        "dictionary_edit",
        "Dictionary",
        "PATCH",
        "/api/dictionary/{id}",
        "id! text kind shortcut note lang",
        Change,
        "Change an entry of the dictionary.",
    ),
    act(
        "dictionary_delete",
        "Dictionary",
        "DELETE",
        "/api/dictionary/{id}",
        "id!",
        Destructive,
        "Delete an entry of the dictionary, on every device.",
    )
    .say("remove the word from my dictionary | delete a snippet"),
    // ---------------------------------------------------------------- Datasets
    act(
        "datasets",
        "Datasets",
        "GET",
        "/api/datasets",
        "",
        Read,
        "Every dataset with its versions and sizes.",
    )
    .say("show my datasets | list datasets"),
    act(
        "dataset",
        "Datasets",
        "GET",
        "/api/datasets/{id}",
        "",
        Read,
        "One dataset: its sources, versions and how it's masked.",
    )
    .named("id=datasets"),
    act(
        "dataset_create",
        "Datasets",
        "POST",
        "/api/datasets",
        "slug! title",
        Change,
        "Make an empty dataset.",
    )
    .say("make a dataset | new dataset")
    .undo("dataset_delete", "id=slug"),
    act(
        "dataset_delete",
        "Datasets",
        "DELETE",
        "/api/datasets/{id}",
        "",
        Destructive,
        "Delete a dataset and its versions.",
    )
    .say("delete the dataset")
    .named("id=datasets"),
    act(
        "dataset_rows",
        "Datasets",
        "GET",
        "/api/datasets/{slug}/versions/{version}/rows",
        "limit:integer offset:integer",
        Read,
        "Rows of a dataset's version.",
    ),
    act(
        "dataset_stats",
        "Datasets",
        "GET",
        "/api/datasets/{slug}/versions/{version}/stats",
        "",
        Read,
        "A version's numbers: rows, splits, lengths, masked spans by type.",
    ),
    act(
        "dataset_review",
        "Datasets",
        "GET",
        "/api/datasets/{id}/review",
        "",
        Read,
        "Rows waiting for review (PII and quality).",
    )
    .named("id=datasets"),
    act(
        "dataset_version",
        "Datasets",
        "POST",
        "/api/datasets/{slug}/versions",
        "",
        Change,
        "Start a new version of a dataset.",
    )
    .named("slug=datasets"),
    act(
        "dataset_freeze",
        "Datasets",
        "POST",
        "/api/datasets/{slug}/versions/{version}/freeze",
        "drop_waiting:boolean",
        Change,
        "Freeze a version so it can be trained on and exported.",
    )
    .say("freeze the dataset")
    .named("slug=datasets"),
    act(
        "dataset_export",
        "Datasets",
        "POST",
        "/api/datasets/{slug}/versions/{version}/export",
        "format!",
        Change,
        "Export a frozen version (jsonl, parquet, openai, hf) to a file on this computer.",
    )
    .say("export the dataset | download the dataset")
    .named("slug=datasets"),
    act(
        "topics",
        "Datasets",
        "GET",
        "/api/topic-data/topics",
        "limit:integer",
        Read,
        "Topics the graph knows, to make datasets about.",
    ),
    act(
        "topic_data_run",
        "Datasets",
        "POST",
        "/api/topic-data/runs",
        "topics:array!",
        Change,
        "Gather the passages about topics, to review and then make examples from.",
    ),
    act(
        "topic_data_generate",
        "Datasets",
        "POST",
        "/api/topic-data/runs/{id}/generate",
        "models:array prompt samples:integer grounded:boolean",
        Change,
        "Make examples (question and answer pairs) from a run's reviewed passages with the picked models.",
    ),
    act(
        "rank_dataset",
        "Datasets",
        "POST",
        "/api/facts/ranks/dataset",
        "",
        Change,
        "Make a reranking dataset from Which passage answers? picks.",
    ),
    act(
        "qa_dataset",
        "Datasets",
        "POST",
        "/api/facts/dataset",
        "",
        Change,
        "Make a question-and-answer dataset from the facts and questions found.",
    ),
    // ---------------------------------------------------------------- Train and models
    act(
        "models",
        "Models",
        "GET",
        "/api/ai/models",
        "",
        Read,
        "The AI models Fusion can use (local and remote) and which are in use.",
    )
    .say("which AI models do I have | list the models"),
    act(
        "ai_status",
        "Models",
        "GET",
        "/api/ai/status",
        "",
        Read,
        "Whether the AI endpoints answer, and which model each job uses.",
    )
    .say("is the AI working | which AI is in use"),
    act(
        "tune",
        "Models",
        "GET",
        "/api/tune",
        "",
        Read,
        "Search fine-tuning: labelled pairs, adapters, which is in use.",
    ),
    act(
        "tune_pairs",
        "Models",
        "POST",
        "/api/tune/pairs",
        "n:integer",
        Change,
        "Make pairs to label for search fine-tuning.",
    ),
    act(
        "tune_train",
        "Models",
        "POST",
        "/api/tune/train",
        "",
        Change,
        "Train a search adapter on this computer from the labelled pairs (a background job).",
    ),
    act(
        "tune_adapters",
        "Models",
        "GET",
        "/api/tune/adapters",
        "",
        Read,
        "The search adapters made, with their scores.",
    ),
    act(
        "tune_use",
        "Models",
        "POST",
        "/api/tune/adapters/{name}/use",
        "",
        Change,
        "Use a search adapter (name none: the model as it is).",
    ),
    act(
        "speech_tune",
        "Models",
        "GET",
        "/api/tune/speech",
        "",
        Read,
        "Speech (Whisper) fine-tuning: picked passages, runs, models.",
    ),
    act(
        "speech_train",
        "Models",
        "POST",
        "/api/tune/speech/train",
        "where quote:boolean",
        Paid,
        "Fine-tune Whisper on the picked passages (where: here, or a rented GPU). quote:true gives the price first.",
    ),
    act(
        "chat_tune",
        "Models",
        "GET",
        "/api/tune/chat",
        "",
        Read,
        "Chat model fine-tuning: runs and models.",
    ),
    act(
        "chat_train",
        "Models",
        "POST",
        "/api/tune/chat/train",
        "dataset version base_model provider quote:boolean",
        Paid,
        "Fine-tune a chat model on a dataset (local or a provider). quote:true gives the price first.",
    ),
    act(
        "evals",
        "Models",
        "GET",
        "/api/evals",
        "",
        Read,
        "Eval sets and the reports comparing models.",
    )
    .say("compare the models"),
    act(
        "eval_set",
        "Models",
        "POST",
        "/api/evals/sets",
        "dataset! version split size:integer",
        Change,
        "Make an eval set from a dataset's held-out rows.",
    )
    .named("dataset=datasets"),
    act(
        "eval_compare",
        "Models",
        "POST",
        "/api/evals/compare",
        "set! model judge tuned_model tuned_base_url tuned_provider max_rows:integer",
        Change,
        "Compare a base model and a tuned one on an eval set.",
    ),
    act(
        "learning",
        "Models",
        "GET",
        "/api/learning",
        "",
        Read,
        "What Fusion learnt from your corrections (faces, voices, pictures): versions, scores, which is in use.",
    )
    .say("what has fusion learned from my corrections"),
    act(
        "learning_run",
        "Models",
        "POST",
        "/api/learning/{kind}/run",
        "",
        Change,
        "Train the next version of a learning loop (face, voice, picture) and judge it.",
    ),
    act(
        "playground",
        "Models",
        "POST",
        "/api/playground/ask",
        "prompt! model system temperature:number max_tokens:integer",
        Read,
        "Try a prompt on a model.",
    ),
    // ---------------------------------------------------------------- Workflows
    act(
        "flows",
        "Workflows",
        "GET",
        "/api/flows",
        "",
        Read,
        "Every workflow, whether it's on, and its triggers.",
    )
    .say("show my workflows | which workflows are on"),
    act(
        "flow",
        "Workflows",
        "GET",
        "/api/flows/{flow}",
        "",
        Read,
        "One workflow: its nodes and links.",
    )
    .named("flow=flows"),
    act(
        "flow_steps",
        "Workflows",
        "GET",
        "/api/flows/steps",
        "",
        Read,
        "Every node a workflow can use, with its inputs, outputs and settings.",
    ),
    act(
        "flow_run",
        "Workflows",
        "POST",
        "/api/flows/{id}/runs",
        "scope:object backfill:boolean dry_run:boolean limit:integer",
        Change,
        "Run a workflow (scope like {\"by\": \"all\"} or {\"by\": \"collection\", \"id\": 3}).",
    )
    .say("run the workflow | start the workflow")
    .named("id=flows"),
    act(
        "flow_enable",
        "Workflows",
        "PATCH",
        "/api/flows/{id}",
        "enabled:boolean!",
        Change,
        "Turn a workflow on or off.",
    )
    .say("turn on the workflow | turn off the workflow | disable the workflow | switch off | make a workflow stop running")
    .named("id=flows"),
    act(
        "flow_save",
        "Workflows",
        "PUT",
        "/api/flows/{id}",
        "flow:object",
        Change,
        "Save a workflow (the whole flow JSON, as flow returns it).",
    )
    .named("id=flows"),
    act(
        "flow_runs",
        "Workflows",
        "GET",
        "/api/flows/runs",
        "",
        Read,
        "Workflow runs, newest first, with their state.",
    )
    .say("which workflows failed | what ran today"),
    act(
        "flow_run_info",
        "Workflows",
        "GET",
        "/api/flows/runs/{run}",
        "",
        Read,
        "One run: its steps, items, failures.",
    ),
    act(
        "flow_cancel",
        "Workflows",
        "POST",
        "/api/flows/runs/{run}/cancel",
        "",
        Change,
        "Stop a run.",
    )
    .say("stop the workflow run"),
    act(
        "jobs",
        "Workflows",
        "GET",
        "/api/jobs",
        "",
        Read,
        "Background jobs and their progress.",
    )
    .say("what is running in the background | background jobs | what are you doing | what is fusion working on"),
    act(
        "job",
        "Workflows",
        "GET",
        "/api/jobs/{id}",
        "",
        Read,
        "One background job's progress and result.",
    ),
    act(
        "job_cancel",
        "Workflows",
        "POST",
        "/api/jobs/{id}/cancel",
        "",
        Change,
        "Stop a background job.",
    )
    .say("stop the job | cancel the job"),
    act(
        "approvals",
        "Workflows",
        "GET",
        "/api/approvals",
        "state limit:integer",
        Read,
        "What's waiting for your OK (you answer these yourself).",
    )
    .say("what is waiting for my approval | anything to approve"),
    // ---------------------------------------------------------------- Machines
    act(
        "monitor",
        "Machines",
        "GET",
        "/api/monitor",
        "",
        Read,
        "This computer's processor, graphics and memory use now.",
    )
    .say("how busy is my computer | cpu and gpu use"),
    act(
        "nodes",
        "Machines",
        "GET",
        "/api/nodes",
        "",
        Read,
        "The other machines (nodes) work can run on.",
    )
    .say("which machines are connected | my other computers"),
    act(
        "mesh",
        "Machines",
        "GET",
        "/api/mesh",
        "",
        Read,
        "The private network between your devices: devices and addresses.",
    )
    .say("my private network | my devices"),
    act(
        "sandboxes",
        "Machines",
        "GET",
        "/api/sandboxes",
        "",
        Read,
        "The sandboxes (small virtual machines) that run tools, with their state and disk.",
    )
    .say("show the sandboxes"),
    act(
        "sandbox_stop",
        "Machines",
        "POST",
        "/api/sandboxes/{name}/stop",
        "",
        Change,
        "Stop a sandbox.",
    )
    .undo("sandbox_start", ""),
    act(
        "sandbox_start",
        "Machines",
        "POST",
        "/api/sandboxes/{name}/start",
        "",
        Change,
        "Start a sandbox.",
    ),
    act(
        "pools",
        "Machines",
        "GET",
        "/api/sandboxes/pools",
        "",
        Read,
        "Rented machine pools and what they cost.",
    ),
    act(
        "functions",
        "Machines",
        "GET",
        "/api/functions",
        "",
        Read,
        "Local Lambda functions.",
    ),
    act(
        "function_invoke",
        "Machines",
        "POST",
        "/api/functions/{name}/invoke",
        "",
        Change,
        "Run a local function with a JSON event (the body).",
    ),
    // ---------------------------------------------------------------- Extend
    act(
        "marketplace",
        "Extend",
        "GET",
        "/api/marketplace",
        "",
        Read,
        "Workflows and plugins in the marketplace.",
    )
    .say("what can I install | browse the marketplace"),
    act(
        "marketplace_install",
        "Extend",
        "POST",
        "/api/marketplace/install",
        "id! kind! registry",
        Change,
        "Install a workflow from the marketplace (a plugin's programs still need your OK).",
    )
    .say("install a workflow from the marketplace"),
    act(
        "plugins",
        "Extend",
        "GET",
        "/api/plugins",
        "",
        Read,
        "Installed plugins and what they add.",
    )
    .say("which plugins do I have"),
    // ---------------------------------------------------------------- Costs and settings
    act(
        "spend",
        "Costs",
        "GET",
        "/api/spend",
        "",
        Read,
        "What AI and machines cost so far, against the budgets.",
    )
    .say("how much have I spent | what does it cost me | AI costs"),
    act(
        "spend_estimate",
        "Costs",
        "POST",
        "/api/spend/estimate",
        "",
        Read,
        "What a job would cost (the body as the job's).",
    ),
    act(
        "settings",
        "Settings",
        "GET",
        "/api/settings",
        "",
        Read,
        "Fusion's settings (secrets are never shown).",
    )
    .say("show the settings"),
    act(
        "notifications",
        "Settings",
        "GET",
        "/api/notifications",
        "limit:integer",
        Read,
        "Recent notifications.",
    )
    .say("show my notifications | anything new"),
    // ---------------------------------------------------------------- Privacy
    act(
        "pii_find",
        "Privacy",
        "POST",
        "/api/pii/find",
        "text!",
        Read,
        "Where a text has personal details (names, emails, phones, card, bank and tax numbers, addresses, secrets): places, types and counts, never the details.",
    )
    .say("does this have personal details"),
    act(
        "pii_mask",
        "Privacy",
        "POST",
        "/api/pii/mask",
        "text! how",
        Read,
        "A text with its personal details and secrets masked: pseudonyms for names, emails and phones, [TYPE] for the rest; how=redact masks everything as [TYPE].",
    )
    .say("hide the personal details in"),
    act(
        "secrets_find",
        "Privacy",
        "POST",
        "/api/pii/credentials",
        "text!",
        Read,
        "Where a text has API keys, tokens, private keys or passwords: places and kinds, never the secret.",
    ),
    // ---------------------------------------------------------------- This computer
    act(
        "storage_browse",
        "Files",
        "GET",
        "/api/storage/browse",
        "path",
        Local,
        "List a folder on this computer or a connected store.",
    )
    .say("what is in this folder on my computer"),
    act(
        "watch",
        "Files",
        "GET",
        "/api/watch",
        "",
        Local,
        "The folders Fusion watches for new files.",
    )
    .say("which folders are watched | my watched folders | which folders do you check for new files"),
    act(
        "photos_from_apple",
        "Files",
        "GET",
        "/api/photos",
        "from:apple|google",
        Local,
        "The import of a photo library out of iCloud Photos or Google Photos (from: google): whether it's at work, how far, and of the last one how many are here, what's missing and whether every file was checked.",
    )
    .say("how is the photo import going | is my iCloud import done | is my Google Photos import done"),
    act(
        "photos_from_apple_look",
        "Files",
        "POST",
        "/api/photos/look",
        "paths:array to from:apple|google",
        Local,
        "What's in Apple's or Google's (from: google) download of a photo library, before anything is copied: counts, size, missing zips. paths: its zip files or their folder; empty: looked for in Downloads.",
    )
    .say("look at the photos I downloaded from Apple | look at my Google Takeout"),
    act(
        "photos_from_apple_start",
        "Files",
        "POST",
        "/api/photos/start",
        "paths:array to app:boolean hidden:boolean deleted:boolean library:boolean from:apple|google",
        Change,
        "Copy a photo library out of iCloud Photos or Google Photos (from: google, its Takeout) into plain folders, or carry on with one. paths: the files they gave (look first); app true: from the Photos app on this Mac instead; to: the folder (Pictures/Photos from Apple, or from Google); hidden, deleted: those too; library false: don't read them into the library. Nothing at Apple or Google is changed.",
    )
    .say("get my photos out of iCloud | import my Apple photos | move my photos out of Google Photos | import my Google Takeout"),
    act(
        "photos_from_apple_stop",
        "Files",
        "POST",
        "/api/photos/stop",
        "from:apple|google",
        Change,
        "Stop bringing photos over. Starting again carries on from there.",
    )
    .say("stop the photo import"),
    act(
        "photos_from_apple_check",
        "Files",
        "POST",
        "/api/photos/check",
        "from:apple|google",
        Local,
        "Read every photo brought from Apple (or from: google) again and compare it with its checksum.",
    )
    .say("check the photos I brought from Apple | check the photos I brought from Google"),
    act(
        "sent_to_fusion",
        "Files",
        "GET",
        "/api/sent",
        "",
        Read,
        "The last things sent to Fusion from other apps, and where each one is: waiting, being read, in the library, or why it wasn't taken in.",
    )
    .say("what did I send to Fusion"),
    act(
        "send_to_fusion",
        "Files",
        "POST",
        "/api/sent",
        "url text title note people:array tags:array collection",
        Change,
        "Put a web page (url) or some words (text) in Fusion, with a note, people, tags and a collection if given. New names are made.",
    )
    .say("keep this web page | save this link in Fusion"),
    act(
        "sent_with",
        "Files",
        "POST",
        "/api/sent/{id}",
        "note people:array tags:array collection",
        Change,
        "Put a note, people, tags and a collection on something that was sent, and send it if it was waiting for them.",
    )
    .say("put a note on what I sent"),
    act(
        "sent_take_off",
        "Files",
        "DELETE",
        "/api/sent/{id}",
        "",
        Destructive,
        "Take something out of the list of what was sent. One that's still waiting isn't taken in then; the original stays where it is.",
    ),
    act(
        "known_file",
        "Files",
        "GET",
        "/api/known",
        "path!",
        Read,
        "Whether Fusion has a file of this computer, by its full path: its page, who it's about and its tags.",
    ),
];
