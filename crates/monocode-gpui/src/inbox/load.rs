//! Loading an item's text and discussion: one request, markdown parsed off
//! the UI thread, and the last few replies kept so going back is instant.
use super::*;
use document::{InboxDocument, Parsed};
use std::collections::{HashMap, HashSet, VecDeque};

/// How many items' last replies are kept. Raw text only, a few KB each.
const KEEP: usize = 10;

/// The last replies of recently opened items, newest last.
#[derive(Default)]
pub(super) struct Recent(VecDeque<(String, Details, Thread)>);

impl Recent {
    fn get(&self, key: &str) -> Option<(Details, Thread)> {
        self.0
            .iter()
            .find(|(k, ..)| k == key)
            .map(|(_, details, thread)| (details.clone(), thread.clone()))
    }
    fn put(&mut self, key: String, details: Details, thread: Thread) {
        self.0.retain(|(k, ..)| *k != key);
        if self.0.len() == KEEP {
            self.0.pop_front();
        }
        self.0.push_back((key, details, thread));
    }
    /// Drops a stale copy, e.g. after an edit changed the item.
    pub(super) fn forget(&mut self, key: &str) {
        self.0.retain(|(k, ..)| k != key);
    }
}

/// What is already parsed, so only new or changed text is parsed again.
struct Known {
    body: Option<String>,
    comments: HashSet<(String, String)>,
}

/// Newly parsed documents: the body, and comments by id and text.
struct Fresh {
    body: Option<Parsed>,
    comments: HashMap<(String, String), Parsed>,
}

fn parse(details: &Details, thread: &Thread, known: &Known, cwd: &std::path::Path) -> Fresh {
    let body = (known.body.as_deref() != Some(details.body.as_str()))
        .then(|| InboxDocument::parse(&details.body, cwd));
    let comments = thread
        .comments
        .iter()
        .flat_map(|comment| std::iter::once(comment).chain(&comment.replies))
        .map(|comment| (comment.id.clone(), comment.body.clone()))
        .filter(|key| !known.comments.contains(key))
        .map(|key| {
            let parsed = InboxDocument::parse(&key.1, cwd);
            (key, parsed)
        })
        .collect();
    Fresh { body, comments }
}

impl Inbox {
    fn known(&self) -> Known {
        Known {
            body: self
                .document
                .as_ref()
                .and(self.details.as_ref())
                .map(|details| details.body.clone()),
            comments: self
                .comments
                .iter()
                .map(|(comment, _)| (comment.id.clone(), comment.body.clone()))
                .collect(),
        }
    }

    pub(super) fn load_detail(&mut self, clear: bool, cx: &mut Context<Self>) {
        let Some(item) = self.item() else {
            return;
        };
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.detail_loading = true;
        self.detail_error = None;
        self.thread_error = None;
        if clear {
            self.document = None;
            self.comments.clear();
        }
        let key = item.key();
        let cached = clear.then(|| self.recent.get(&key)).flatten();
        let service = self.service.clone();
        let cwd = self.document_cwd();
        let fetch = cx
            .background_executor()
            .spawn(async move { service.detail_and_thread(&item) });
        cx.spawn(async move |this, cx| {
            // A recent copy shows at once while the fresh one loads.
            if let Some((details, thread)) = cached {
                let Ok(known) = this.update(cx, |this, _| this.known()) else {
                    return;
                };
                let cwd = cwd.clone();
                let (details, thread, fresh) = cx
                    .background_executor()
                    .spawn(async move {
                        let fresh = parse(&details, &thread, &known, &cwd);
                        (details, thread, fresh)
                    })
                    .await;
                let shown = this.update(cx, |this, cx| {
                    if this.detail_generation == generation {
                        this.apply_detail(Ok(details), Ok(thread), fresh, cx);
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
            let (details, thread) = fetch.await;
            let Ok(known) = this.update(cx, |this, _| this.known()) else {
                return;
            };
            let (details, thread, fresh) = cx
                .background_executor()
                .spawn(async move {
                    let fresh = match (&details, &thread) {
                        (Ok(details), Ok(thread)) => parse(details, thread, &known, &cwd),
                        (Ok(details), Err(_)) => parse(details, &Thread::default(), &known, &cwd),
                        (Err(_), Ok(thread)) => parse(&Details::default(), thread, &known, &cwd),
                        (Err(_), Err(_)) => Fresh {
                            body: None,
                            comments: HashMap::new(),
                        },
                    };
                    (details, thread, fresh)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                this.detail_loading = false;
                if let (Ok(details), Ok(thread)) = (&details, &thread) {
                    this.recent.put(key, details.clone(), thread.clone());
                }
                this.apply_detail(details, thread, fresh, cx);
            });
        })
        .detach();
    }

    fn apply_detail(
        &mut self,
        details: Result<Details, String>,
        thread: Result<Thread, String>,
        mut fresh: Fresh,
        cx: &mut Context<Self>,
    ) {
        match details {
            Ok(details) => {
                if let Some(parsed) = fresh.body.take() {
                    self.document = Some(cx.new(|_| InboxDocument::from_parsed(parsed)));
                }
                self.details = Some(details);
            }
            Err(error) => self.detail_error = Some(error),
        }
        match thread {
            Ok(thread) => {
                let mut old: HashMap<(String, String), Entity<InboxDocument>> = self
                    .comments
                    .drain(..)
                    .map(|(comment, document)| ((comment.id, comment.body), document))
                    .collect();
                let mut rows = vec![];
                for comment in thread
                    .comments
                    .iter()
                    .flat_map(|comment| std::iter::once(comment).chain(&comment.replies))
                {
                    let key = (comment.id.clone(), comment.body.clone());
                    let document = match old.remove(&key) {
                        Some(document) => document,
                        None => {
                            let parsed = fresh.comments.remove(&key).unwrap_or_else(|| {
                                InboxDocument::parse(&comment.body, &self.document_cwd())
                            });
                            cx.new(|_| InboxDocument::from_parsed(parsed))
                        }
                    };
                    rows.push((comment.clone(), document));
                }
                self.comments = rows;
                self.thread = Some(thread);
                self.rebuild_activity();
            }
            Err(error) => self.thread_error = Some(error),
        }
        self.summary_scroll.remeasure();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(bodies: &[(&str, &str)]) -> Thread {
        Thread {
            comments: bodies
                .iter()
                .map(|(id, body)| model::Comment {
                    id: (*id).into(),
                    body: (*body).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn only_new_or_changed_text_is_parsed_again() {
        let details = Details {
            body: "Same body".into(),
            ..Default::default()
        };
        let known = Known {
            body: Some("Same body".into()),
            comments: [("a".to_string(), "kept".to_string())].into(),
        };
        let fresh = parse(
            &details,
            &thread(&[("a", "kept"), ("b", "new"), ("a2", "kept")]),
            &known,
            std::path::Path::new("/p"),
        );
        assert!(fresh.body.is_none());
        let mut keys: Vec<_> = fresh.comments.keys().map(|(id, _)| id.as_str()).collect();
        keys.sort();
        assert_eq!(keys, ["a2", "b"]);
    }

    #[test]
    fn recent_keeps_the_last_ten_items() {
        let mut recent = Recent::default();
        for n in 0..12 {
            recent.put(format!("k{n}"), Details::default(), Thread::default());
        }
        assert!(recent.get("k0").is_none() && recent.get("k1").is_none());
        assert!(recent.get("k2").is_some() && recent.get("k11").is_some());
        recent.put("k2".into(), Details::default(), Thread::default());
        recent.put("k12".into(), Details::default(), Thread::default());
        assert!(
            recent.get("k2").is_some(),
            "reopening moves an item to the back"
        );
    }
}
