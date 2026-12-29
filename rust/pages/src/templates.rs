//! The templates Fusion comes with: plain Markdown. A person's own are notes marked as templates.

pub struct Template {
    pub id: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub about: &'static str,
    pub text: &'static str,
}

pub const ALL: [Template; 8] = [
    Template {
        id: "meeting",
        title: "Meeting",
        icon: "🗣️",
        about: "Who was there, what was decided, what to do next",
        text: "## Who was there\n\n- \n\n## What we talked about\n\n- \n\n## Decided\n\n- \n\n## To do\n\n- [ ] \n",
    },
    Template {
        id: "project",
        title: "Project",
        icon: "🎯",
        about: "What it's for, the steps and the files",
        text: "## What it's for\n\n\n\n## Done when\n\n- \n\n## Steps\n\n- [ ] \n- [ ] \n\n## Files and people\n\nType @ to link anything.\n\n## Notes\n",
    },
    Template {
        id: "week",
        title: "Weekly plan",
        icon: "🗓️",
        about: "Three things that matter, and each day",
        text: "## Three things that matter\n\n1. \n2. \n3. \n\n## Monday\n\n- [ ] \n\n## Tuesday\n\n- [ ] \n\n## Wednesday\n\n- [ ] \n\n## Thursday\n\n- [ ] \n\n## Friday\n\n- [ ] \n\n## Weekend\n\n- [ ] \n",
    },
    Template {
        id: "journal",
        title: "Journal",
        icon: "📔",
        about: "What happened, and what was good",
        text: "## What happened\n\n\n\n## Something good\n\n\n\n## Tomorrow\n\n- [ ] \n",
    },
    Template {
        id: "trip",
        title: "Trip",
        icon: "🧳",
        about: "Bookings, plans for each day and a packing list",
        text: "## Bookings\n\n| What | When | Number |\n| --- | --- | --- |\n| Train |  |  |\n| Hotel |  |  |\n\n## Day by day\n\n- Day 1: \n- Day 2: \n\n## To pack\n\n- [ ] Passport\n- [ ] Chargers\n- [ ] Medicine\n",
    },
    Template {
        id: "recipe",
        title: "Recipe",
        icon: "🍲",
        about: "What goes in, and what to do with it",
        text: "Serves: \n\n## What goes in\n\n- \n\n## What to do\n\n1. \n\n## Next time\n",
    },
    Template {
        id: "reading",
        title: "Reading notes",
        icon: "📖",
        about: "A book or an article in your own words",
        text: "By: \n\n## In one sentence\n\n\n\n## What I want to remember\n\n- \n\n## Quotes\n\n> \n",
    },
    Template {
        id: "decision",
        title: "Decision",
        icon: "⚖️",
        about: "The choices, for and against, and what you picked",
        text: "## The question\n\n\n\n## The choices\n\n| Choice | For | Against |\n| --- | --- | --- |\n|  |  |  |\n|  |  |  |\n\n## What I picked, and why\n",
    },
];

pub fn of(id: &str) -> Option<&'static Template> {
    ALL.iter().find(|t| t.id == id)
}
