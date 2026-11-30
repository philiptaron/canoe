//! Which applications match what the user typed, best first.
//!
//! Every word typed has to match one of an application's fields: its name,
//! desktop file ID, program, generic name or keywords. How well it matches
//! counts most (the whole field, the start of it, the start of a word in it,
//! its initials, anywhere in it, or its letters in order), then which field
//! it matched, the name before the others. Ties keep the applications'
//! order, which is by name. Nothing is remembered between runs: the same
//! words always give the same order.

use super::apps::App;

/// How a word matches a field, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// Its letters appear in the field in order: "ffx" in "firefox".
    Letters,
    /// It appears in the field: "fox" in "Firefox".
    Within,
    /// It is the initials of the field's words: "vsc" for "Visual Studio
    /// Code".
    Initials,
    /// A word of the field starts with it: "bro" in "Web Browser".
    WordStart,
    /// The field starts with it: "fire" in "Firefox".
    Start,
    /// It is the field: "firefox" for "Firefox".
    Whole,
}

/// The fields of an application, least telling first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Keyword,
    GenericName,
    Program,
    Id,
    Name,
}

/// The indices of the applications in `apps` that match `query`, best
/// first. An empty query matches them all, in their order.
pub fn rank(apps: &[App], query: &str) -> Vec<usize> {
    let words: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|word| word.chars().flat_map(char::to_lowercase).collect())
        .collect();
    let mut scored: Vec<(u32, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| Some((score(app, &words)?, index)))
        .collect();
    // Stable, so ties keep the applications' order.
    scored.sort_by_key(|&(score, _)| std::cmp::Reverse(score));
    scored.into_iter().map(|(_, index)| index).collect()
}

/// How well `app` matches all of `words`, or `None` if one doesn't match.
fn score(app: &App, words: &[Vec<char>]) -> Option<u32> {
    let program = app
        .exec
        .first()
        .map(|program| crate::scope::app_id_of(program));
    let mut fields: Vec<(Field, &str)> = vec![(Field::Name, &app.name), (Field::Id, &app.id)];
    fields.extend(program.map(|program| (Field::Program, program)));
    fields.extend(
        app.generic_name
            .as_deref()
            .map(|name| (Field::GenericName, name)),
    );
    fields.extend(
        app.keywords
            .iter()
            .map(|word| (Field::Keyword, word.as_str())),
    );
    let fields: Vec<(Field, Text)> = fields
        .into_iter()
        .map(|(field, text)| (field, Text::new(text)))
        .collect();

    words.iter().try_fold(0, |total, word| {
        let best = fields
            .iter()
            .filter_map(|(field, text)| {
                let found = text.matches(word, matches!(field, Field::Name | Field::Id))?;
                // How it matches outweighs which field it matched.
                Some(found as u32 * 8 + *field as u32)
            })
            .max()?;
        Some(total + best)
    })
}

/// A field's text, lowercased, with where its words start.
struct Text {
    chars: Vec<char>,
    /// Indices into `chars` where words start: after anything that isn't a
    /// letter or digit, and at capitals following lowercase letters
    /// ("LibreOffice").
    word_starts: Vec<usize>,
}

impl Text {
    fn new(text: &str) -> Self {
        let original: Vec<char> = text.chars().collect();
        let mut word_starts = Vec::new();
        for (i, &c) in original.iter().enumerate() {
            if !c.is_alphanumeric() {
                continue;
            }
            let previous = i.checked_sub(1).map(|j| original[j]);
            let starts = match previous {
                None => true,
                Some(p) if !p.is_alphanumeric() => true,
                Some(p) => p.is_lowercase() && c.is_uppercase(),
            };
            if starts {
                word_starts.push(i);
            }
        }
        // One lowercase char for each, so the indices stay right.
        let chars = original
            .iter()
            .map(|c| c.to_lowercase().next().unwrap_or(*c))
            .collect();
        Text { chars, word_starts }
    }

    /// How `word` matches, if it does; by its letters in order only if
    /// `letters` allows it.
    fn matches(&self, word: &[char], letters: bool) -> Option<Match> {
        let chars = &self.chars;
        if word.is_empty() || word.len() > chars.len() {
            return None;
        }
        if chars == word {
            return Some(Match::Whole);
        }
        if chars.starts_with(word) {
            return Some(Match::Start);
        }
        if self
            .word_starts
            .iter()
            .any(|&at| chars[at..].starts_with(word))
        {
            return Some(Match::WordStart);
        }
        if word.len() > 1 && self.are_initials(word) {
            return Some(Match::Initials);
        }
        if chars.windows(word.len()).any(|window| window == word) {
            return Some(Match::Within);
        }
        if letters && in_order(word, chars) {
            return Some(Match::Letters);
        }
        None
    }

    /// Whether `word` is the first letters of successive words, starting
    /// with the first.
    fn are_initials(&self, word: &[char]) -> bool {
        word.len() <= self.word_starts.len()
            && word
                .iter()
                .zip(&self.word_starts)
                .all(|(c, &at)| self.chars[at] == *c)
    }
}

/// Whether the letters of `word` appear in `chars` in order.
fn in_order(word: &[char], chars: &[char]) -> bool {
    let mut rest = chars.iter();
    word.iter().all(|c| rest.any(|d| d == c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str) -> App {
        App {
            id: id.to_string(),
            name: name.to_string(),
            generic_name: None,
            keywords: Vec::new(),
            icon: None,
            exec: vec![id.rsplit('.').next().unwrap().to_lowercase()],
            terminal: false,
            working_dir: None,
        }
    }

    fn apps() -> Vec<App> {
        let mut firefox = app("Firefox", "org.mozilla.firefox");
        firefox.generic_name = Some("Web Browser".to_string());
        firefox.keywords = vec!["Internet".to_string(), "WWW".to_string()];
        let mut chromium = app("Chromium", "chromium-browser");
        chromium.generic_name = Some("Web Browser".to_string());
        // Sorted by name, as `apps::load` gives them.
        vec![
            chromium,
            app("Files", "org.gnome.Nautilus"),
            firefox,
            app("LibreOffice Writer", "libreoffice-writer"),
            app("Visual Studio Code", "code"),
            app("Webcamoid", "io.github.webcamoid.Webcamoid"),
        ]
    }

    fn ranked(query: &str) -> Vec<String> {
        let apps = apps();
        rank(&apps, query)
            .into_iter()
            .map(|i| apps[i].name.clone())
            .collect()
    }

    #[test]
    fn an_empty_query_keeps_every_app_in_order() {
        assert_eq!(
            ranked("  "),
            vec![
                "Chromium",
                "Files",
                "Firefox",
                "LibreOffice Writer",
                "Visual Studio Code",
                "Webcamoid"
            ]
        );
    }

    #[test]
    fn the_start_of_a_name_beats_the_middle() {
        assert_eq!(ranked("fi"), vec!["Files", "Firefox", "LibreOffice Writer"]);
        assert_eq!(ranked("fox"), vec!["Firefox"]);
    }

    #[test]
    fn the_whole_name_beats_its_start() {
        let mut apps = apps();
        apps.insert(0, app("Katerina", "katerina"));
        apps.insert(0, app("Kate", "org.kde.kate"));
        let names: Vec<&str> = rank(&apps, "kate")
            .into_iter()
            .map(|i| apps[i].name.as_str())
            .collect();
        assert_eq!(names, vec!["Kate", "Katerina"]);
    }

    #[test]
    fn words_within_names_and_capitals_start_words() {
        assert_eq!(ranked("writer"), vec!["LibreOffice Writer"]);
        assert_eq!(ranked("office"), vec!["LibreOffice Writer"]);
    }

    #[test]
    fn initials_match() {
        assert_eq!(ranked("vsc"), vec!["Visual Studio Code"]);
    }

    #[test]
    fn letters_in_order_match_names_but_not_keywords() {
        assert_eq!(ranked("ffx"), vec!["Firefox"]);
        assert_eq!(ranked("intnt"), Vec::<String>::new());
    }

    #[test]
    fn ids_programs_generic_names_and_keywords_match_after_names() {
        // "web" starts Webcamoid's name, and only a word of the browsers'
        // generic names.
        assert_eq!(ranked("web"), vec!["Webcamoid", "Chromium", "Firefox"]);
        assert_eq!(ranked("nautilus"), vec!["Files"]);
        assert_eq!(ranked("internet"), vec!["Firefox"]);
    }

    #[test]
    fn every_word_has_to_match() {
        assert_eq!(ranked("web browser"), vec!["Chromium", "Firefox"]);
        assert_eq!(ranked("web fire"), vec!["Firefox"]);
        assert_eq!(ranked("web zzz"), Vec::<String>::new());
    }

    #[test]
    fn case_does_not_matter() {
        assert_eq!(ranked("FIREFOX"), vec!["Firefox"]);
        assert_eq!(ranked("WEB Browser"), vec!["Chromium", "Firefox"]);
    }
}
