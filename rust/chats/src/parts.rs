//! Puts an app's pieces of an answer (words, steps, pictures, over many messages) together as one message, the way
//! Ask keeps its own.

use serde_json::Value;

use crate::{Attached, Message, Role};

#[derive(Debug, Default)]
pub struct Parts {
    pub all: Vec<Message>,
}

impl Parts {
    pub fn user(&mut self, text: &str, at: f64, files: Vec<Attached>) {
        let mut m = Message::new(Role::User, text.trim(), at);
        m.files = files;
        self.all.push(m);
    }

    /// The answer being written: a new one after a question.
    pub fn answer(&mut self, at: f64) -> &mut Message {
        if self.all.last().is_none_or(|m| m.role == Role::User) {
            self.all.push(Message::new(Role::Assistant, "", at));
        }
        let i = self.all.len() - 1;
        let m = &mut self.all[i];
        if at > 0.0 {
            m.at = at;
        }
        m
    }

    pub fn says(&mut self, text: &str, at: f64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let m = self.answer(at);
        if !m.text.is_empty() {
            m.text.push_str("\n\n");
        }
        m.text.push_str(text);
    }

    pub fn step(&mut self, step: Value, at: f64) {
        self.answer(at).steps.push(step);
    }

    pub fn source(&mut self, url: &str, title: &str) {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return;
        }
        let m = self.answer(0.0);
        if m.sources.iter().all(|s| s["url"] != url) {
            let title = if title.trim().is_empty() { url } else { title };
            m.sources
                .push(serde_json::json!({"kind": "web", "url": url, "title": title}));
        }
    }
}
