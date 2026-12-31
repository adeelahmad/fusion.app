//! Agents (ADR-205): a day-to-day job the person describes in their own words, done by Fusion as things come in or at a
//! time of day.
//!
//! An agent is an ordinary workflow and nothing else: its file is where every workflow's is, the canvas opens it, and
//! its runs are among the others. What makes it an agent is its steps, always the same ones:
//!
//! 1. `agent.look` gathers what it may look at, by rules ([`gather`]). With nothing new, the run ends here, and no model
//!    is asked.
//! 2. `llm.prompt` reads that and the job, and answers in a fixed shape ([`settings::Agent::schema`]). It's one call
//!    with no tools. Fusion's own models are asked about one letter at a time instead ([`one`]), as a small one puts
//!    one letter's facts in another's to-do; what comes out has the same shape.
//! 3. `agent.plan` checks the answer by rules ([`answer`]): what the agent may not do, what names nothing it was shown
//!    and what makes no sense is dropped.
//! 4. `flow.approve`, when the person wants to be asked first.
//! 5. `agent.do` does it, in the app: to-dos, events, notes, tags and drafts. Nothing is ever sent or deleted, and all
//!    of it can be taken back.
//!
//! What was seen, said and done is kept beside it in the home ([`kept`]).

pub mod answer;
pub mod gather;
pub mod kept;
pub mod one;
pub mod settings;
pub mod words;
