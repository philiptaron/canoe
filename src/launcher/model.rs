//! What the launcher shows and how keys change it: the query being typed,
//! the applications that match it, and which of them is selected.

use super::apps::App;
use super::matcher;
use super::session::SessionAction;

/// What a key does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// Type text at the cursor.
    Text(String),
    /// Delete the character before the cursor.
    Backspace,
    /// Delete the character after the cursor.
    Delete,
    /// Delete the word before the cursor (Ctrl+W).
    DeleteWord,
    /// Delete everything before the cursor (Ctrl+U).
    DeleteToStart,
    Left,
    Right,
    Home,
    End,
    /// Select the match above (Up, Shift+Tab).
    Previous,
    /// Select the match below (Down, Tab).
    Next,
    PageUp,
    PageDown,
    /// Run the selected application (Return).
    Run,
    /// Close without running anything (Escape).
    Cancel,
}

/// What the launcher has to do after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing changed.
    Unchanged,
    /// Draw again.
    Redraw,
    /// Run the entry at this index (see [`Model::choice`]).
    Run(usize),
    /// Close.
    Cancel,
}

/// What an entry of the list runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    App(App),
    Session(SessionAction),
}

pub struct Model {
    /// What the list can show: the applications, then the session actions.
    entries: Vec<App>,
    /// The session actions, the entries from `first_action` on.
    actions: Vec<SessionAction>,
    first_action: usize,
    query: String,
    /// Byte offset of the cursor in `query`, at a character boundary.
    cursor: usize,
    /// Indices into `entries` of those matching `query`: the applications,
    /// best first, then the session actions, best first.
    matches: Vec<usize>,
    /// Index into `matches` of the selected one.
    selected: usize,
    /// Index into `matches` of the one in the top row.
    top: usize,
    /// How many rows show matches.
    rows: usize,
}

impl Model {
    pub fn new(apps: Vec<App>, actions: Vec<SessionAction>, rows: usize) -> Self {
        let first_action = apps.len();
        let mut entries = apps;
        entries.extend(actions.iter().map(|action| action.entry()));
        let mut model = Model {
            entries,
            actions,
            first_action,
            query: String::new(),
            cursor: 0,
            matches: Vec::new(),
            selected: 0,
            top: 0,
            rows: rows.max(1),
        };
        model.refilter();
        model
    }

    /// What the entry at `index` runs.
    pub fn choice(&self, index: usize) -> Option<Choice> {
        match index.checked_sub(self.first_action) {
            Some(action) => self.actions.get(action).copied().map(Choice::Session),
            None => self.entries.get(index).cloned().map(Choice::App),
        }
    }

    /// Whether the entry at `index` is a session action.
    pub fn is_action(&self, index: usize) -> bool {
        index >= self.first_action
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Byte offset of the cursor in [`query`](Self::query).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The matches in the rows, from the top: their index among the
    /// entries, the entry, and whether it is selected.
    pub fn visible(&self) -> impl Iterator<Item = (usize, &App, bool)> {
        self.matches
            .iter()
            .enumerate()
            .skip(self.top)
            .take(self.rows)
            .map(|(rank, &index)| (index, &self.entries[index], rank == self.selected))
    }

    /// How many applications match.
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Text(text) => {
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                if text.is_empty() {
                    return Outcome::Unchanged;
                }
                self.query.insert_str(self.cursor, &text);
                self.cursor += text.len();
                self.refilter()
            }
            Key::Backspace => match self.cluster_before(self.cursor) {
                Some(start) => {
                    self.query.replace_range(start..self.cursor, "");
                    self.cursor = start;
                    self.refilter()
                }
                None => Outcome::Unchanged,
            },
            Key::Delete => match self.cluster_after(self.cursor) {
                Some(end) => {
                    self.query.replace_range(self.cursor..end, "");
                    self.refilter()
                }
                None => Outcome::Unchanged,
            },
            Key::DeleteWord => {
                let before = &self.query[..self.cursor];
                let trimmed = before.trim_end();
                let start = trimmed.rfind(char::is_whitespace).map_or(0, |at| {
                    at + trimmed[at..].chars().next().map_or(1, char::len_utf8)
                });
                if start == self.cursor {
                    return Outcome::Unchanged;
                }
                self.query.replace_range(start..self.cursor, "");
                self.cursor = start;
                self.refilter()
            }
            Key::DeleteToStart => {
                if self.cursor == 0 {
                    return Outcome::Unchanged;
                }
                self.query.replace_range(..self.cursor, "");
                self.cursor = 0;
                self.refilter()
            }
            Key::Left => self.move_cursor(self.cluster_before(self.cursor)),
            Key::Right => self.move_cursor(self.cluster_after(self.cursor)),
            Key::Home => self.move_cursor(Some(0)),
            Key::End => self.move_cursor(Some(self.query.len())),
            Key::Previous => self.select(self.selected.checked_sub(1)),
            Key::Next => self.select(Some(self.selected + 1)),
            Key::PageUp => self.select(Some(self.selected.saturating_sub(self.rows))),
            Key::PageDown => self.select(Some(
                (self.selected + self.rows).min(self.matches.len().saturating_sub(1)),
            )),
            Key::Run => match self.matches.get(self.selected) {
                Some(&index) => Outcome::Run(index),
                None => Outcome::Unchanged,
            },
            Key::Cancel => Outcome::Cancel,
        }
    }

    /// Select the match in `row` (from the top), as the pointer does.
    pub fn select_row(&mut self, row: usize) -> Outcome {
        let rank = self.top + row;
        if rank >= self.matches.len() || rank >= self.top + self.rows {
            return Outcome::Unchanged;
        }
        self.select(Some(rank))
    }

    /// Scroll the rows by `rows`, down if positive, keeping the selection
    /// in view.
    pub fn scroll(&mut self, rows: isize) -> Outcome {
        let last_top = self.matches.len().saturating_sub(self.rows);
        let top = self.top.saturating_add_signed(rows).min(last_top);
        if top == self.top {
            return Outcome::Unchanged;
        }
        self.top = top;
        self.selected = self.selected.clamp(top, top + self.rows - 1);
        Outcome::Redraw
    }

    fn refilter(&mut self) -> Outcome {
        let (apps, actions) = self.entries.split_at(self.first_action);
        self.matches = matcher::rank(apps, &self.query);
        self.matches.extend(
            matcher::rank(actions, &self.query)
                .into_iter()
                .map(|index| self.first_action + index),
        );
        self.selected = 0;
        self.top = 0;
        Outcome::Redraw
    }

    fn move_cursor(&mut self, to: Option<usize>) -> Outcome {
        match to {
            Some(to) if to != self.cursor => {
                self.cursor = to;
                Outcome::Redraw
            }
            _ => Outcome::Unchanged,
        }
    }

    /// Select the match `rank`, if there is one, scrolling it into view.
    fn select(&mut self, rank: Option<usize>) -> Outcome {
        match rank {
            Some(rank) if rank < self.matches.len() && rank != self.selected => {
                self.selected = rank;
                if rank < self.top {
                    self.top = rank;
                } else if rank >= self.top + self.rows {
                    self.top = rank + 1 - self.rows;
                }
                Outcome::Redraw
            }
            _ => Outcome::Unchanged,
        }
    }

    /// Where the character (grapheme cluster) ending at `at` starts.
    fn cluster_before(&self, at: usize) -> Option<usize> {
        crate::canoe::text_clusters(&self.query[..at])
            .last()
            .map(|cluster| cluster.start)
    }

    /// Where the character (grapheme cluster) starting at `at` ends.
    fn cluster_after(&self, at: usize) -> Option<usize> {
        crate::canoe::text_clusters(&self.query[at..])
            .first()
            .map(|cluster| at + cluster.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> App {
        App {
            id: name.to_lowercase(),
            name: name.to_string(),
            generic_name: None,
            keywords: Vec::new(),
            icon: None,
            exec: vec![name.to_lowercase()],
            terminal: false,
            working_dir: None,
        }
    }

    fn model(rows: usize) -> Model {
        // Sorted by name, as `apps::load` gives them.
        let names = ["Alpha", "Beta", "Delta", "Epsilon", "Gamma", "Zeta"];
        Model::new(
            names.iter().map(|name| app(name)).collect(),
            Vec::new(),
            rows,
        )
    }

    fn typed(model: &mut Model, text: &str) {
        model.key(Key::Text(text.to_string()));
    }

    fn shown(model: &Model) -> Vec<String> {
        model
            .visible()
            .map(|(_, app, selected)| {
                if selected {
                    format!("[{}]", app.name)
                } else {
                    app.name.clone()
                }
            })
            .collect()
    }

    #[test]
    fn typing_filters_and_selects_the_best_match() {
        let mut model = model(10);
        assert_eq!(model.match_count(), 6);
        typed(&mut model, "et");
        // In Beta and Zeta; only its letters in order in Delta.
        assert_eq!(shown(&model), vec!["[Beta]", "Zeta", "Delta"]);
        assert_eq!(model.key(Key::Run), Outcome::Run(1));
    }

    #[test]
    fn nothing_runs_without_a_match() {
        let mut model = model(10);
        typed(&mut model, "xyz");
        assert_eq!(model.match_count(), 0);
        assert_eq!(model.key(Key::Run), Outcome::Unchanged);
    }

    #[test]
    fn editing_happens_at_the_cursor() {
        let mut model = model(10);
        typed(&mut model, "gama");
        model.key(Key::Left);
        model.key(Key::Left);
        typed(&mut model, "m");
        assert_eq!(model.query(), "gamma");
        assert_eq!(model.cursor(), 3);
        model.key(Key::Delete);
        assert_eq!(model.query(), "gama");
        model.key(Key::Backspace);
        assert_eq!(model.query(), "gaa");
        model.key(Key::End);
        assert_eq!(model.cursor(), 3);
        model.key(Key::Home);
        assert_eq!(model.key(Key::Left), Outcome::Unchanged);
        assert_eq!(model.key(Key::Backspace), Outcome::Unchanged);
    }

    #[test]
    fn backspace_deletes_a_whole_character() {
        let mut model = model(10);
        // An e and a combining acute accent, then a flag of two code points.
        typed(&mut model, "e\u{301}🇩🇪");
        model.key(Key::Backspace);
        assert_eq!(model.query(), "e\u{301}");
        model.key(Key::Backspace);
        assert_eq!(model.query(), "");
    }

    #[test]
    fn ctrl_w_and_ctrl_u_delete_before_the_cursor() {
        let mut model = model(10);
        typed(&mut model, "web  browser ");
        model.key(Key::DeleteWord);
        assert_eq!(model.query(), "web  ");
        model.key(Key::DeleteWord);
        assert_eq!(model.query(), "");
        typed(&mut model, "one two");
        model.key(Key::Left);
        model.key(Key::DeleteToStart);
        assert_eq!(model.query(), "o");
        assert_eq!(model.cursor(), 0);
    }

    #[test]
    fn control_characters_are_not_typed() {
        let mut model = model(10);
        assert_eq!(
            model.key(Key::Text("\u{8}\r".to_string())),
            Outcome::Unchanged
        );
        assert_eq!(model.query(), "");
    }

    #[test]
    fn moving_the_selection_scrolls_it_into_view() {
        let mut model = model(3);
        assert_eq!(shown(&model), vec!["[Alpha]", "Beta", "Delta"]);
        assert_eq!(model.key(Key::Previous), Outcome::Unchanged);
        model.key(Key::Next);
        model.key(Key::Next);
        model.key(Key::Next);
        assert_eq!(shown(&model), vec!["Beta", "Delta", "[Epsilon]"]);
        model.key(Key::PageDown);
        assert_eq!(shown(&model), vec!["Epsilon", "Gamma", "[Zeta]"]);
        assert_eq!(model.key(Key::Next), Outcome::Unchanged);
        model.key(Key::PageUp);
        assert_eq!(shown(&model), vec!["[Delta]", "Epsilon", "Gamma"]);
    }

    #[test]
    fn typing_starts_over_at_the_top() {
        let mut model = model(3);
        model.key(Key::PageDown);
        typed(&mut model, "a");
        assert_eq!(shown(&model), vec!["[Alpha]", "Beta", "Delta"]);
    }

    fn with_actions() -> Model {
        let apps = ["Firefox", "Restic Browser", "Zoom"].map(app).into();
        let actions = vec![
            SessionAction::LogOut,
            SessionAction::PowerOff,
            SessionAction::Reboot,
        ];
        Model::new(apps, actions, 10)
    }

    #[test]
    fn session_actions_come_after_the_applications() {
        let mut model = with_actions();
        assert_eq!(
            shown(&model),
            vec![
                "[Firefox]",
                "Restic Browser",
                "Zoom",
                "Log Out",
                "Power Off",
                "Reboot"
            ]
        );
        // Reboot starts with "re" and Firefox only has it inside, but the
        // applications come first.
        typed(&mut model, "re");
        assert_eq!(shown(&model), vec!["[Restic Browser]", "Firefox", "Reboot"]);
    }

    #[test]
    fn entries_say_what_they_run() {
        let model = with_actions();
        assert!(matches!(model.choice(0), Some(Choice::App(app)) if app.name == "Firefox"));
        assert_eq!(
            model.choice(4),
            Some(Choice::Session(SessionAction::PowerOff))
        );
        assert_eq!(model.choice(6), None);
        assert!(!model.is_action(2));
        assert!(model.is_action(3));
    }

    #[test]
    fn the_pointer_selects_rows_and_scrolls() {
        let mut model = model(3);
        assert_eq!(model.select_row(2), Outcome::Redraw);
        assert_eq!(shown(&model), vec!["Alpha", "Beta", "[Delta]"]);
        assert_eq!(model.select_row(3), Outcome::Unchanged);
        model.scroll(2);
        assert_eq!(shown(&model), vec!["[Delta]", "Epsilon", "Gamma"]);
        model.scroll(10);
        assert_eq!(shown(&model), vec!["[Epsilon]", "Gamma", "Zeta"]);
        assert_eq!(model.scroll(1), Outcome::Unchanged);
        model.scroll(-10);
        assert_eq!(shown(&model), vec!["Alpha", "Beta", "[Delta]"]);
    }
}
