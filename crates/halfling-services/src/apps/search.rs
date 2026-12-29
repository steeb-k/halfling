//! Finding applications by what was typed: without regard to case or accents,
//! the start of a name or word before the middle of one, forgiving a slip, and
//! within equally good matches the often and lately used first.

use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use super::usage::Usage;
use super::{App, exec};

/// How well something matched; larger is better. They are further apart than
/// [`Usage`] can raise a match, so that usage never lifts a worse kind of match
/// over a better one.
const EXACT: u32 = 700;
const NAME_START: u32 = 600;
const NAME_WORD: u32 = 500;
const OTHER_WORD: u32 = 400;
const NAME_INSIDE: u32 = 300;
const OTHER_INSIDE: u32 = 200;
const NAME_SLIP: u32 = 100;
const OTHER_SLIP: u32 = 50;
/// The most usage adds.
pub const MOST_USAGE: u32 = 90;

/// Longest query looked at, in characters.
const QUERY: usize = 64;

/// Lowercase and without accents.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfkd().filter(|c| !is_combining_mark(*c)) {
        for c in c.to_lowercase() {
            match c {
                // Letters that do not come apart into a letter and a mark.
                'ø' => out.push('o'),
                'ł' => out.push('l'),
                'đ' | 'ð' => out.push('d'),
                'ß' => out.push_str("ss"),
                'æ' => out.push_str("ae"),
                'œ' => out.push_str("oe"),
                'ı' => out.push('i'),
                // Left over from lowercasing, such as the dot of İ.
                c if is_combining_mark(c) => {}
                c => out.push(c),
            }
        }
    }
    out
}

/// A folded text and where its words start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Field {
    text: String,
    words: Vec<usize>,
}

impl Field {
    fn new(original: &str) -> Self {
        // Also the parts of "LibreOffice". A new part starts with a letter, so
        // folding them one by one comes to the same.
        let mut text = String::with_capacity(original.len());
        let mut camel = Vec::new();
        let mut start = 0;
        let mut lower = false;
        for (at, c) in original.char_indices() {
            if lower && c.is_uppercase() {
                text.push_str(&fold(&original[start..at]));
                start = at;
                camel.push(text.len());
            }
            lower = c.is_lowercase();
        }
        text.push_str(&fold(&original[start..]));
        let mut words = camel;
        let mut inside = false;
        for (at, c) in text.char_indices() {
            if c.is_alphanumeric() && !inside {
                words.push(at);
            }
            inside = c.is_alphanumeric();
        }
        words.sort_unstable();
        words.dedup();
        Self { text, words }
    }

    fn word_starts_with(&self, token: &str) -> bool {
        self.words
            .iter()
            .any(|&at| self.text.get(at..).is_some_and(|w| w.starts_with(token)))
    }

    fn slip(&self, token: &[char], allowed: usize) -> bool {
        self.words.iter().any(|&at| {
            let Some(rest) = self.text.get(at..) else {
                return false;
            };
            let word: Vec<char> = rest
                .chars()
                .take_while(|c| c.is_alphanumeric())
                .take(token.len() + allowed)
                .collect();
            // Against the start of the word, one shorter or longer too.
            (token.len().saturating_sub(allowed)..=word.len())
                .any(|length| distance(token, &word[..length]) <= allowed)
        })
    }
}

/// What of an application is searched, folded once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchText {
    name: Field,
    /// Generic name, keywords and the program.
    others: Vec<Field>,
}

impl SearchText {
    pub(super) fn of(app: &App) -> Self {
        let program = app.exec.as_deref().and_then(program_name);
        Self {
            name: Field::new(&app.name),
            others: app
                .generic_name
                .iter()
                .chain(&app.keywords)
                .chain(&program)
                .map(|text| Field::new(text))
                .collect(),
        }
    }
}

/// The name of the program an `Exec` line runs, looking past `env`.
fn program_name(line: &str) -> Option<String> {
    let base = |argument: &str| argument.rsplit('/').next().map(str::to_owned);
    let mut arguments = exec::split(line).ok()?.into_iter();
    let first = base(&arguments.next()?)?;
    if first != "env" {
        return Some(first);
    }
    arguments
        .find(|argument| !argument.contains('=') && !argument.starts_with('-'))
        .and_then(|argument| base(&argument))
}

/// Edits between two words: a wrong, missing, added or swapped letter is one.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (previous[j] + 1)
                .min(row[j - 1] + 1)
                .min(previous[j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut previous, row);
    }
    previous[b.len()]
}

/// The letters that may be wrong in a word this long.
fn allowed_slips(length: usize) -> usize {
    match length {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// How well one word of the query matches, if at all.
fn word(search: &SearchText, token: &str) -> Option<u32> {
    let name = &search.name;
    if name.text.starts_with(token) {
        return Some(NAME_START);
    }
    if name.word_starts_with(token) {
        return Some(NAME_WORD);
    }
    if search.others.iter().any(|f| f.word_starts_with(token)) {
        return Some(OTHER_WORD);
    }
    if name.text.contains(token) {
        return Some(NAME_INSIDE);
    }
    if search.others.iter().any(|f| f.text.contains(token)) {
        return Some(OTHER_INSIDE);
    }
    let letters: Vec<char> = token.chars().collect();
    let allowed = allowed_slips(letters.len());
    if allowed == 0 {
        return None;
    }
    if name.slip(&letters, allowed) {
        return Some(NAME_SLIP);
    }
    search
        .others
        .iter()
        .any(|f| f.slip(&letters, allowed))
        .then_some(OTHER_SLIP)
}

/// How well a folded query matches: every word of it has to, or the whole.
fn quality(search: &SearchText, query: &str) -> Option<u32> {
    if search.name.text == query {
        return Some(EXACT);
    }
    if search.name.text.starts_with(query) {
        return Some(NAME_START);
    }
    query
        .split_whitespace()
        .map(|token| word(search, token))
        .try_fold(u32::MAX, |worst, quality| Some(worst.min(quality?)))
        .filter(|&quality| quality != u32::MAX)
}

/// The applications to list, as places in `apps` (which is by name).
///
/// Without a query that is all of them: the used ones, most used first, then
/// the rest by name. With one it is at most `most`, best first.
pub fn results(apps: &[App], usage: &Usage, query: &str, most: usize, now: u64) -> Vec<usize> {
    let query: String = fold(query.trim()).chars().take(QUERY).collect();
    let mut found: Vec<(u32, f64, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(at, app)| {
            let weight = usage.weight(&app.id, now);
            if query.is_empty() {
                return Some((0, weight, at));
            }
            let quality = quality(&app.search, &query)?;
            Some((quality + usage.boost(&app.id, now), weight, at))
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            if query.is_empty() {
                b.1.total_cmp(&a.1)
            } else {
                // The closer match: less of the name left over.
                let length = |at: usize| apps[at].search.name.text.len();
                length(a.2).cmp(&length(b.2))
            }
            .then(a.2.cmp(&b.2))
        })
    });
    if !query.is_empty() {
        found.truncate(most);
    }
    found.into_iter().map(|(_, _, at)| at).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, generic: &str, keywords: &[&str], exec: &str) -> App {
        let mut app = App {
            id: format!("{name}.desktop"),
            name: name.into(),
            generic_name: (!generic.is_empty()).then(|| generic.into()),
            keywords: keywords.iter().map(|&k| k.into()).collect(),
            exec: Some(exec.into()),
            ..App::default()
        };
        app.search = SearchText::of(&app);
        app
    }

    fn apps() -> Vec<App> {
        let mut apps = vec![
            app("Files", "File Manager", &["folder"], "nautilus %U"),
            app("File Roller", "Archive Manager", &[], "file-roller"),
            app("kitty", "Terminal emulator", &["shell"], "kitty"),
            app("Profiler", "", &[], "sysprof"),
            app("Éditeur de texte", "", &[], "env A=1 /usr/bin/gedit"),
            app("LibreOffice Writer", "Word Processor", &[], "soffice"),
        ];
        apps.sort_by_key(|app| fold(&app.name));
        apps
    }

    fn find(query: &str, usage: &Usage) -> Vec<String> {
        let apps = apps();
        results(&apps, usage, query, 50, 1000)
            .into_iter()
            .map(|at| apps[at].name.clone())
            .collect()
    }

    fn first(query: &str) -> String {
        find(query, &Usage::default())
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    #[test]
    fn starts_of_names_and_words_come_first() {
        let found = find("fil", &Usage::default());
        // "Profiler" has it only inside.
        assert_eq!(found, ["Files", "File Roller", "Profiler"]);
        assert_eq!(first("kit"), "kitty");
        assert_eq!(first("roll"), "File Roller");
        assert_eq!(first("office"), "LibreOffice Writer");
        assert_eq!(first("libre wri"), "LibreOffice Writer");
        assert!(find("zzz", &Usage::default()).is_empty());
    }

    #[test]
    fn generic_names_keywords_and_programs_are_searched() {
        assert_eq!(first("archive"), "File Roller");
        assert_eq!(first("shell"), "kitty");
        assert_eq!(first("nautilus"), "Files");
        assert_eq!(first("gedit"), "Éditeur de texte");
    }

    #[test]
    fn case_and_accents_do_not_count() {
        assert_eq!(first("editeur"), "Éditeur de texte");
        assert_eq!(first("ÉDIT"), "Éditeur de texte");
        assert_eq!(first("KiTtY"), "kitty");
        assert_eq!(fold("Ærø Straße ﬁ İ"), "aero strasse fi i");
    }

    #[test]
    fn a_slip_is_forgiven() {
        for query in ["kotty", "kity", "kittty", "ktity", "nautilis", "fules"] {
            assert!(!first(query).is_empty(), "{query}");
        }
        assert_eq!(first("kotty"), "kitty");
        assert_eq!(first("fules"), "Files");
        // Too short to guess at.
        assert_eq!(first("kot"), "");
        assert_eq!(distance(&['a', 'b'], &['b', 'a']), 1);
    }

    #[test]
    fn usage_orders_equal_matches_only() {
        let mut usage = Usage::default();
        for _ in 0..50 {
            usage.record("File Roller.desktop", 1000);
            usage.record("Profiler.desktop", 1000);
        }
        assert_eq!(find("fil", &usage), ["File Roller", "Files", "Profiler"]);
    }

    #[test]
    fn without_a_query_the_used_lead_and_the_rest_are_by_name() {
        let mut usage = Usage::default();
        usage.record("kitty.desktop", 1000);
        usage.record("Profiler.desktop", 1000);
        usage.record("Profiler.desktop", 1000);
        let apps = apps();
        // The limit is for searches.
        let names: Vec<_> = results(&apps, &usage, "  ", 2, 1000)
            .into_iter()
            .map(|at| apps[at].name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Profiler",
                "kitty",
                "Éditeur de texte",
                "File Roller",
                "Files",
                "LibreOffice Writer"
            ]
        );
        assert_eq!(results(&apps, &usage, "i", 2, 1000).len(), 2);
    }
}
