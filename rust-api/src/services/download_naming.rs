//! The template language that names server downloads: an episode's folders and file name are
//! written with variables, such as `{podcast}/{date} - {title}`.
//!
//! ```text
//! template  = (text | "/" | variable | section)*
//! variable  = "{" name (":" option)* ("|" fallback)? "}"
//! section   = "[" (text | "/" | variable | section)* "]"
//! fallback  = (text | variable)*
//! option    = date format | digits | word | word "(" argument ("," argument)* ")"
//! ```
//!
//! A backslash writes one of `{ } [ ] ( ) | , :` or itself as text. A section is left out when a
//! variable in it has no value. The file's ending is added to the last part.
//!
//! [`Template::render`] is the only place a path is made, so a preview can't differ from a
//! download. Values never add folders: whatever a feed puts in a title, a rendered path has the
//! folders the template wrote and stays below the downloads folder.

use std::fmt::Write as _;

use chrono::{Datelike, NaiveDateTime, Timelike};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// What downloads were called before they could be named, and still are unless an admin changes it.
pub const DEFAULT_TEMPLATE: &str = "{podcast:plain}/{date}_{title:plain}_{user_id}_{id}";

/// The file ending every download gets.
pub const EXTENSION: &str = "mp3";

pub const MAX_TEMPLATE_CHARS: usize = 500;
const MAX_FOLDERS: usize = 10;
const MAX_NESTING: usize = 5;

/// File systems allow 255 bytes per name. A file name leaves room for the endings of the files
/// beside it (`.json`) and for what tells two episodes of one name apart (see [`numbered`]).
const NAME_BYTES: usize = 255;
const FOLDER_BYTES: usize = 240;
const FILE_BYTES: usize = 230;

/// Folders with a meaning of their own at the top of the downloads folder.
const TOP_FOLDERS: [&str; 1] = ["youtube"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Var {
    Podcast,
    PodcastAuthor,
    PodcastId,
    Title,
    Id,
    Guid,
    Type,
    Season,
    Episode,
    Track,
    Duration,
    Date,
    Year,
    Month,
    Day,
    DownloadDate,
    Username,
    UserId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Date,
    Duration,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Date => "date",
            Kind::Duration => "duration",
        }
    }
}

/// Every variable, in the order the settings page shows them.
pub const VARIABLES: [(&str, Var, Kind); 18] = [
    ("podcast", Var::Podcast, Kind::Text),
    ("podcast_author", Var::PodcastAuthor, Kind::Text),
    ("title", Var::Title, Kind::Text),
    ("date", Var::Date, Kind::Date),
    ("year", Var::Year, Kind::Number),
    ("month", Var::Month, Kind::Number),
    ("day", Var::Day, Kind::Number),
    ("season", Var::Season, Kind::Number),
    ("episode", Var::Episode, Kind::Number),
    ("track", Var::Track, Kind::Number),
    ("type", Var::Type, Kind::Text),
    ("duration", Var::Duration, Kind::Duration),
    ("download_date", Var::DownloadDate, Kind::Date),
    ("id", Var::Id, Kind::Number),
    ("guid", Var::Guid, Kind::Text),
    ("podcast_id", Var::PodcastId, Kind::Number),
    ("username", Var::Username, Kind::Text),
    ("user_id", Var::UserId, Kind::Number),
];

/// Ready-made templates, by the name the settings page translates.
pub const PRESETS: [(&str, &str); 8] = [
    ("default", DEFAULT_TEMPLATE),
    ("simple", "{podcast}/{date} - {title}"),
    ("media_server", "{podcast}/[Season {season:02}/]{podcast} - [S{season:02}E{episode:02} - ]{title}"),
    ("audiobookshelf", "{podcast}/{title}"),
    ("by_year", "{podcast}/{year}/{date} - {title}"),
    ("season_folders", "{podcast}/[Season {season}/][{episode:02} - ]{title}"),
    ("track_numbers", "{podcast}/{track:04} - {title}"),
    ("one_folder", "{podcast} - {date} - {title}"),
];

/// What is wrong with a template, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    /// Which problem it is, for the apps to translate.
    pub code: &'static str,
    /// The part of the template at fault, or what is missing there.
    pub text: String,
    /// The character the problem starts at, counted from 0.
    pub position: usize,
    /// How many characters it covers; 0 when something is missing.
    pub length: usize,
}

impl TemplateError {
    fn new(code: &'static str, text: impl Into<String>, position: usize, length: usize) -> Self {
        Self { code, text: text.into(), position, length }
    }

    /// The problem in plain English.
    pub fn message(&self) -> String {
        let text = &self.text;
        match self.code {
            "empty" => "Write a template first.".into(),
            "too_long" => format!("The template is too long. It can have {MAX_TEMPLATE_CHARS} characters."),
            "unclosed_variable" => "This { is never closed. Add a } after the variable.".into(),
            "unclosed_section" => "This [ is never closed. Add a ] where the optional part ends.".into(),
            "stray_brace" => "This } has no { before it.".into(),
            "stray_bracket" => "This ] has no [ before it.".into(),
            "unknown_variable" => format!("There is no variable called \"{text}\"."),
            "missing_name" => "Write a variable's name between { and }.".into(),
            "extension" => "The file ending is added for you.".into(),
            "unknown_option" => format!("\"{text}\" can't be used here."),
            "date_format" => format!("\"{text}\" isn't part of a date. Use YYYY, YY, MMMM, MMM, MM, M, DD, D, dddd, ddd, HH, mm or ss."),
            "bad_argument" => format!("\"{text}\" is missing something between its brackets, or has too much."),
            "bad_character" => format!("File names can't contain {text}"),
            "bad_escape" => "A \\ can only stand before { } [ ] ( ) | , or :".into(),
            "leading_dot" => "A folder or file name can't start with a dot.".into(),
            "empty_folder" => "There is a folder without a name here.".into(),
            "no_file_name" => "The template ends with a folder. Add a file name after the last /".into(),
            "fixed_file_name" => "The file name needs a variable, or every episode would have the same name.".into(),
            "section_without_variable" => "This optional part has no variable, so it would always show.".into(),
            "too_deep" => "There are too many parts inside each other.".into(),
            "too_many_folders" => format!("There can be {MAX_FOLDERS} folders at most."),
            _ => format!("There is a problem with \"{text}\"."),
        }
    }
}

type ParseResult<T> = Result<T, TemplateError>;

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Folder,
    Value(Value),
    Section(Vec<Part>),
}

#[derive(Debug, Clone, PartialEq)]
struct Value {
    var: Var,
    options: Vec<Opt>,
    fallback: Option<Vec<Part>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Opt {
    Date(Vec<DatePart>),
    Pad(usize),
    Minutes,
    Seconds,
    Lower,
    Upper,
    Slug,
    Plain,
    Truncate(usize),
    Replace(String, String),
}

#[derive(Debug, Clone, PartialEq)]
enum DatePart {
    Text(char),
    Token(&'static str),
}

/// Date tokens, longest first so `MMMM` isn't read as two `MM`.
const DATE_TOKENS: [(&str, &str); 13] = [
    ("YYYY", "%Y"),
    ("MMMM", "%B"),
    ("dddd", "%A"),
    ("MMM", "%b"),
    ("ddd", "%a"),
    ("YY", "%y"),
    ("MM", "%m"),
    ("DD", "%d"),
    ("HH", "%H"),
    ("mm", "%M"),
    ("ss", "%S"),
    ("M", "%-m"),
    ("D", "%-d"),
];

/// Everything a template can use of one user's download of an episode.
#[derive(Debug, Clone)]
pub struct EpisodeValues {
    pub episode_id: i32,
    /// The feed's ID, the same for everyone following it.
    pub podcast_id: i32,
    pub user_id: i32,
    pub username: String,
    pub podcast: String,
    pub podcast_author: Option<String>,
    pub title: String,
    pub guid: Option<String>,
    /// `full`, `bonus` or `trailer`, when the feed says.
    pub episode_type: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub track: Option<i32>,
    /// Seconds.
    pub duration: Option<i32>,
    pub published: Option<NaiveDateTime>,
    pub downloaded: NaiveDateTime,
}

/// Where a download goes, relative to the downloads folder. Every name in it is safe to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodePath {
    pub folders: Vec<String>,
    /// The file name without its ending.
    pub name: String,
    /// How many of `folders` lead to the podcast's own folder, if it has one: the last folder
    /// named after the podcast.
    pub podcast_folder: Option<usize>,
}

impl EpisodePath {
    pub fn file_name(&self) -> String {
        format!("{}.{EXTENSION}", self.name)
    }

    /// For showing it: `folder/folder/name.mp3`.
    pub fn display(&self) -> String {
        let mut path = self.folders.join("/");
        if !path.is_empty() {
            path.push('/');
        }
        path + &self.file_name()
    }

    /// The path under `root`.
    pub fn under(&self, root: &std::path::Path) -> std::path::PathBuf {
        let mut path = root.to_path_buf();
        path.extend(&self.folders);
        path.push(self.file_name());
        path
    }

    /// The same path with a name that tells the episode apart from another one of that name.
    /// Attempt 0 is the path itself, 1 adds the episode's ID, and later ones count on.
    pub fn numbered(&self, episode_id: i32, attempt: u32) -> Self {
        let name = match attempt {
            0 => self.name.clone(),
            1 => format!("{} ({episode_id})", self.name),
            n => format!("{} ({episode_id}-{n})", self.name),
        };
        Self { name, ..self.clone() }
    }
}

/// A checked template.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    source: String,
    parts: Vec<Part>,
}

impl Template {
    pub fn parse(source: &str) -> ParseResult<Self> {
        let source = source.trim();
        let mut parser = Parser { chars: source.chars().collect(), at: 0 };
        if parser.chars.is_empty() {
            return Err(TemplateError::new("empty", "", 0, 0));
        }
        if parser.chars.len() > MAX_TEMPLATE_CHARS {
            return Err(TemplateError::new("too_long", "", MAX_TEMPLATE_CHARS, parser.chars.len() - MAX_TEMPLATE_CHARS));
        }
        let parts = parser.parts(Within::Top, 0)?;
        parser.check_names(&parts)?;
        Ok(Self { source: source.to_string(), parts })
    }

    /// The template to use for stored text: the default when there is none, or when a stored one
    /// can't be read.
    pub fn stored(source: Option<&str>) -> Self {
        let source = source.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_TEMPLATE);
        Self::parse(source).unwrap_or_else(|e| {
            tracing::error!("The stored download template can't be used ({}), using the default", e.message());
            Self::parse(DEFAULT_TEMPLATE).expect("the default template is valid")
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn is_default(&self) -> bool {
        self.source == DEFAULT_TEMPLATE
    }

    pub fn uses(&self, var: Var) -> bool {
        any_value(&self.parts, &|v| v.var == var)
    }

    /// Whether the file name has something that differs between episodes. Without it, most names
    /// need an episode ID added to tell them apart.
    pub fn tells_episodes_apart(&self) -> bool {
        any_value(file_part(&self.parts), &|v| {
            !matches!(
                v.var,
                Var::Podcast | Var::PodcastAuthor | Var::PodcastId | Var::Username | Var::UserId | Var::Type | Var::Season | Var::Year | Var::Month
            )
        })
    }

    /// Whether no other download can have the names this makes, so an unrecorded file with one is
    /// what an earlier try left.
    pub fn owns_its_names(&self) -> bool {
        self.is_default()
    }

    /// The path of one user's download of an episode.
    pub fn render(&self, values: &EpisodeValues) -> EpisodePath {
        let mut names: Vec<Name> = vec![Name::default()];
        write_parts(&self.parts, values, &mut names);

        // The default names files as they always were, including those Windows would refuse.
        let exact = self.is_default();
        let file = names.pop().unwrap_or_default();
        let mut path = EpisodePath { folders: Vec::new(), name: String::new(), podcast_folder: None };
        for folder in names {
            let of_podcast = folder.of_podcast;
            let mut name = folder.finish(if exact { NAME_BYTES } else { FOLDER_BYTES });
            if name.is_empty() {
                continue;
            }
            if !exact {
                let top = path.folders.is_empty() && TOP_FOLDERS.iter().any(|f| name.eq_ignore_ascii_case(f));
                if top || is_reserved(&name) {
                    name.insert(0, '_');
                }
            }
            path.folders.push(name);
            if of_podcast {
                path.podcast_folder = Some(path.folders.len());
            }
        }
        path.name = file.finish(if exact { NAME_BYTES - 1 - EXTENSION.len() } else { FILE_BYTES });
        if path.name.is_empty() {
            path.name = format!("Episode {}", values.episode_id);
        }
        // "folder" is the podcast's cover.
        if !exact && (is_reserved(&path.name) || path.name.eq_ignore_ascii_case("folder")) {
            path.name.insert(0, '_');
        }
        path
    }
}

fn any_value(parts: &[Part], test: &dyn Fn(&Value) -> bool) -> bool {
    parts.iter().any(|part| match part {
        Part::Value(v) => test(v) || v.fallback.as_ref().is_some_and(|f| any_value(f, test)),
        Part::Section(parts) => any_value(parts, test),
        Part::Text(_) | Part::Folder => false,
    })
}

/// The parts after the last `/` outside a section.
fn file_part(parts: &[Part]) -> &[Part] {
    match parts.iter().rposition(|p| *p == Part::Folder) {
        Some(at) => &parts[at + 1..],
        None => parts,
    }
}

// ---------------------------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------------------------

struct Parser {
    chars: Vec<char>,
    at: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Within {
    Top,
    Section,
    Fallback,
}

const ESCAPABLE: &str = "{}[]()|,:";

fn forbidden_in_text(c: char) -> bool {
    matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn text(&self, from: usize, to: usize) -> String {
        self.chars[from..to].iter().collect()
    }

    fn parts(&mut self, within: Within, depth: usize) -> ParseResult<Vec<Part>> {
        let mut parts = Vec::new();
        let mut text = String::new();
        let flush = |text: &mut String, parts: &mut Vec<Part>| {
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(text)));
            }
        };
        while let Some(c) = self.peek() {
            let start = self.at;
            match c {
                '}' if within == Within::Fallback => break,
                ']' if within == Within::Section => break,
                '}' => return Err(TemplateError::new("stray_brace", "}", start, 1)),
                ']' => return Err(TemplateError::new("stray_bracket", "]", start, 1)),
                '{' => {
                    if depth >= MAX_NESTING {
                        return Err(TemplateError::new("too_deep", "{", start, 1));
                    }
                    flush(&mut text, &mut parts);
                    parts.push(Part::Value(self.value(depth + 1)?));
                }
                '[' if within == Within::Fallback => return Err(TemplateError::new("bad_character", "[", start, 1)),
                '[' => {
                    if depth >= MAX_NESTING {
                        return Err(TemplateError::new("too_deep", "[", start, 1));
                    }
                    flush(&mut text, &mut parts);
                    self.at += 1;
                    let inner = self.parts(Within::Section, depth + 1)?;
                    if self.peek() != Some(']') {
                        return Err(TemplateError::new("unclosed_section", "[", start, 1));
                    }
                    self.at += 1;
                    if !any_value(&inner, &|_| true) {
                        return Err(TemplateError::new("section_without_variable", self.text(start, self.at), start, self.at - start));
                    }
                    parts.push(Part::Section(inner));
                }
                // A fallback is a value, and values can't make folders.
                '/' if within == Within::Fallback => return Err(TemplateError::new("bad_character", "/", start, 1)),
                '/' => {
                    flush(&mut text, &mut parts);
                    parts.push(Part::Folder);
                    self.at += 1;
                }
                '\\' => {
                    let next = self.chars.get(start + 1).copied().filter(|c| ESCAPABLE.contains(*c));
                    match next {
                        None => return Err(TemplateError::new("bad_escape", "\\", start, 1)),
                        // File names can't have these however they are written.
                        Some(c) if forbidden_in_text(c) => return Err(TemplateError::new("bad_character", c, start, 2)),
                        Some(c) => text.push(c),
                    }
                    self.at += 2;
                }
                c if forbidden_in_text(c) => return Err(TemplateError::new("bad_character", shown(c), start, 1)),
                c => {
                    text.push(c);
                    self.at += 1;
                }
            }
        }
        flush(&mut text, &mut parts);
        Ok(parts)
    }

    /// `{name:option:option|fallback}`, starting at its `{`.
    fn value(&mut self, depth: usize) -> ParseResult<Value> {
        let open = self.at;
        let unclosed = || TemplateError::new("unclosed_variable", "{", open, 1);
        self.at += 1;
        let name_at = self.at;
        while self.peek().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ' ' || c == '-') {
            self.at += 1;
        }
        let typed = self.text(name_at, self.at);
        let name = typed.trim().to_ascii_lowercase();
        match self.peek() {
            None => return Err(unclosed()),
            Some(':' | '|' | '}') => {}
            Some('{' | '[' | ']' | '/') => return Err(unclosed()),
            Some(c) => return Err(TemplateError::new("unknown_variable", format!("{typed}{c}"), name_at, self.at + 1 - name_at)),
        }
        if name.is_empty() {
            return Err(TemplateError::new("missing_name", "", open, self.at + 1 - open));
        }
        if name == "ext" || name == "extension" {
            return Err(TemplateError::new("extension", name, open, self.at + 1 - open));
        }
        let Some((_, var, kind)) = VARIABLES.iter().find(|(n, _, _)| *n == name).copied() else {
            return Err(TemplateError::new("unknown_variable", typed.trim(), name_at, self.at - name_at));
        };

        let mut value = Value { var, options: Vec::new(), fallback: None };
        while self.peek() == Some(':') {
            self.at += 1;
            let option = self.option(kind, value.options.is_empty(), &unclosed)?;
            value.options.push(option);
        }
        if self.peek() == Some('|') {
            self.at += 1;
            value.fallback = Some(self.parts(Within::Fallback, depth)?);
        }
        if self.peek() != Some('}') {
            return Err(unclosed());
        }
        self.at += 1;
        Ok(value)
    }

    /// What follows a `:`, up to the next `:`, `|` or `}`.
    fn option(&mut self, kind: Kind, first: bool, unclosed: &dyn Fn() -> TemplateError) -> ParseResult<Opt> {
        let start = self.at;
        while self.peek().is_some_and(|c| !matches!(c, ':' | '|' | '}' | '(' | '{')) {
            self.at += 1;
        }
        let word = self.text(start, self.at);
        let Some(end) = self.peek() else { return Err(unclosed()) };
        let unknown = |to: usize| TemplateError::new("unknown_option", self.text(start, to), start, (to - start).max(1));
        if end == '{' {
            return Err(unclosed());
        }
        if end == '(' {
            let arguments = self.arguments(unclosed)?;
            let bad = || TemplateError::new("bad_argument", self.text(start, self.at), start, self.at - start);
            return match word.trim().to_ascii_lowercase().as_str() {
                "truncate" => match arguments.as_slice() {
                    [n] => n.trim().parse::<usize>().ok().filter(|n| (1..=250).contains(n)).map(Opt::Truncate).ok_or_else(bad),
                    _ => Err(bad()),
                },
                "replace" => match arguments.as_slice() {
                    [from, to] if !from.is_empty() => Ok(Opt::Replace(from.clone(), to.clone())),
                    _ => Err(bad()),
                },
                _ => Err(TemplateError::new("unknown_option", self.text(start, self.at), start, self.at - start)),
            };
        }
        let trimmed = word.trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "lower" => return Ok(Opt::Lower),
            "upper" => return Ok(Opt::Upper),
            "slug" => return Ok(Opt::Slug),
            "plain" => return Ok(Opt::Plain),
            "truncate" | "replace" => return Err(TemplateError::new("bad_argument", trimmed, start, self.at - start)),
            _ => {}
        }
        // How a value is written comes first; the rest changes its text.
        if !first {
            return Err(unknown(self.at));
        }
        match kind {
            Kind::Number if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) => {
                trimmed.parse().ok().filter(|n| (1..=10).contains(n)).map(Opt::Pad).ok_or_else(|| unknown(self.at))
            }
            Kind::Duration if trimmed == "minutes" => Ok(Opt::Minutes),
            Kind::Duration if trimmed == "seconds" => Ok(Opt::Seconds),
            Kind::Date if !trimmed.is_empty() => date_format(&word, start).map(Opt::Date),
            _ => Err(unknown(self.at)),
        }
    }

    /// `(a, b)`, starting at its `(`. A single space after a comma isn't part of the argument.
    fn arguments(&mut self, unclosed: &dyn Fn() -> TemplateError) -> ParseResult<Vec<String>> {
        self.at += 1;
        let mut arguments = vec![String::new()];
        loop {
            let Some(c) = self.peek() else { return Err(unclosed()) };
            self.at += 1;
            match c {
                ')' => return Ok(arguments),
                ',' => {
                    arguments.push(String::new());
                    if self.peek() == Some(' ') && self.chars.get(self.at + 1).is_some_and(|c| *c != ')') {
                        self.at += 1;
                    }
                }
                '\\' => {
                    let Some(next) = self.peek().filter(|c| ESCAPABLE.contains(*c) || *c == '\\') else {
                        return Err(TemplateError::new("bad_escape", "\\", self.at - 1, 1));
                    };
                    self.at += 1;
                    arguments.last_mut().unwrap().push(next);
                }
                c => arguments.last_mut().unwrap().push(c),
            }
        }
    }

    /// Checks each folder and the file name for what can be seen without an episode.
    fn check_names(&self, parts: &[Part]) -> ParseResult<()> {
        // Where the template's own `/` are: outside variables and sections.
        let mut slashes = Vec::new();
        let (mut depth, mut at) = (0usize, 0);
        while at < self.chars.len() {
            match self.chars[at] {
                '\\' => at += 1,
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                '/' if depth == 0 => slashes.push(at),
                _ => {}
            }
            at += 1;
        }
        let mut start = 0;
        for end in slashes.iter().copied().chain([self.chars.len()]) {
            let name = self.text(start, end);
            let blanks = name.chars().take_while(|c| c.is_whitespace()).count();
            if name.trim().is_empty() {
                return Err(match end == self.chars.len() {
                    true => TemplateError::new("no_file_name", "", start, 0),
                    false => TemplateError::new("empty_folder", "", start, end + 1 - start),
                });
            }
            if name.trim_start().starts_with('.') {
                return Err(TemplateError::new("leading_dot", ".", start + blanks, 1));
            }
            start = end + 1;
        }
        let file_at = slashes.last().map_or(0, |s| s + 1);
        if !any_value(file_part(parts), &|_| true) {
            return Err(TemplateError::new("fixed_file_name", self.text(file_at, self.chars.len()), file_at, self.chars.len() - file_at));
        }
        let ending = format!(".{EXTENSION}");
        if let Some(Part::Text(last)) = parts.last() {
            if last.to_ascii_lowercase().ends_with(&ending) {
                let length = ending.len();
                return Err(TemplateError::new("extension", ending, self.chars.len() - length, length));
            }
        }
        if count_folders(parts) > MAX_FOLDERS {
            return Err(TemplateError::new("too_many_folders", "", 0, self.chars.len()));
        }
        Ok(())
    }
}

fn count_folders(parts: &[Part]) -> usize {
    parts
        .iter()
        .map(|p| match p {
            Part::Folder => 1,
            Part::Section(parts) => count_folders(parts),
            _ => 0,
        })
        .sum()
}

fn shown(c: char) -> String {
    if c.is_control() { "line breaks or control characters".into() } else { c.to_string() }
}

fn date_format(format: &str, start: usize) -> ParseResult<Vec<DatePart>> {
    let chars: Vec<char> = format.chars().collect();
    let mut parts = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let rest: String = chars[at..].iter().collect();
        if let Some((token, format)) = DATE_TOKENS.iter().find(|(token, _)| rest.starts_with(token)) {
            parts.push(DatePart::Token(format));
            at += token.len();
            continue;
        }
        let c = chars[at];
        if c.is_alphanumeric() || c == '/' || forbidden_in_text(c) {
            let run = chars[at..].iter().take_while(|x| x.is_alphanumeric() == c.is_alphanumeric() && **x != '/').count().max(1);
            let run = if c.is_alphanumeric() { run } else { 1 };
            let text: String = chars[at..at + run].iter().collect();
            let code = if c.is_alphanumeric() { "date_format" } else { "bad_character" };
            return Err(TemplateError::new(code, text, start + at, run));
        }
        parts.push(DatePart::Text(c));
        at += 1;
    }
    Ok(parts)
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

/// A folder or file name being put together.
#[derive(Default)]
struct Name {
    pieces: Vec<Piece>,
    of_podcast: bool,
}

struct Piece {
    text: String,
    /// From a variable, so it may be shortened when the name is too long.
    value: bool,
}

impl Name {
    fn push(&mut self, text: String, value: bool) {
        self.pieces.push(Piece { text, value });
    }

    /// The name, with its longest values shortened until it fits.
    fn finish(mut self, max: usize) -> String {
        loop {
            let name = tidy(&self.pieces.iter().map(|p| p.text.as_str()).collect::<String>());
            let excess = name.len().saturating_sub(max);
            if excess == 0 {
                return name;
            }
            let mut lengths: Vec<usize> = self.pieces.iter().filter(|p| p.value).map(|p| p.text.len()).collect();
            lengths.sort_unstable();
            let Some(longest) = lengths.pop().filter(|n| *n > 0) else {
                return tidy(cut(&name, max));
            };
            let next = lengths.last().copied().unwrap_or(0);
            let target = (longest - excess.min(longest)).max(next.saturating_sub(1)).min(longest - 1);
            let piece = self.pieces.iter_mut().find(|p| p.value && p.text.len() == longest).unwrap();
            let shorter = cut(&piece.text, target).trim_end().to_string();
            piece.text = shorter;
        }
    }
}

/// What no name may start or end with, on any system.
fn tidy(name: &str) -> String {
    name.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

/// `text` in at most `max` bytes, without splitting a character from its accents or joiners.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    whole_characters(text, end)
}

/// `text[..end]`, moved back to where a visible character ends.
fn whole_characters(text: &str, mut end: usize) -> &str {
    let joins = |c: char| is_combining_mark(c) || matches!(c, '\u{200D}' | '\u{FE0E}' | '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}');
    loop {
        let before = text[..end].chars().next_back();
        let after = text[end..].chars().next();
        let split = after.is_some_and(joins) || before == Some('\u{200D}');
        match before {
            Some(c) if split => end -= c.len_utf8(),
            _ => return &text[..end],
        }
    }
}

/// Names Windows keeps for devices, whatever follows a dot.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$") {
        return true;
    }
    let mut digits = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).unwrap_or_default().chars();
    matches!((digits.next(), digits.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
}

/// Writes `parts` into `names`, starting a new name at each folder.
fn write_parts(parts: &[Part], values: &EpisodeValues, names: &mut Vec<Name>) {
    for part in parts {
        match part {
            Part::Text(text) => names.last_mut().unwrap().push(text.nfc().collect(), false),
            Part::Folder => names.push(Name::default()),
            Part::Value(value) => {
                let name = names.last_mut().unwrap();
                name.of_podcast |= matches!(value.var, Var::Podcast | Var::PodcastId);
                if let Some(text) = value.text(values) {
                    name.push(text, true);
                }
            }
            Part::Section(parts) if complete(parts, values) => write_parts(parts, values, names),
            Part::Section(_) => {}
        }
    }
}

/// Whether every variable of a section has a value. A section inside it may still be left out.
fn complete(parts: &[Part], values: &EpisodeValues) -> bool {
    let mut any = false;
    for part in parts {
        match part {
            Part::Value(v) if v.text(values).is_none() => return false,
            Part::Value(_) => any = true,
            Part::Section(inner) => any |= complete(inner, values),
            Part::Text(_) | Part::Folder => {}
        }
    }
    any
}

impl Value {
    /// The value as it goes into a name; `None` without one.
    fn text(&self, values: &EpisodeValues) -> Option<String> {
        if let Some(mut text) = self.raw(values) {
            let mut plain = false;
            for option in &self.options {
                match option {
                    Opt::Lower => text = text.to_lowercase(),
                    Opt::Upper => text = text.to_uppercase(),
                    Opt::Slug => text = slug(&text),
                    Opt::Plain => {
                        text = plain_text(&text);
                        plain = true;
                    }
                    Opt::Truncate(n) => {
                        let end = text.char_indices().nth(*n).map_or(text.len(), |(at, _)| at);
                        text = whole_characters(&text, end).trim_end().to_string();
                    }
                    Opt::Replace(from, to) => text = text.replace(from.as_str(), to),
                    Opt::Date(_) | Opt::Pad(_) | Opt::Minutes | Opt::Seconds => {}
                }
            }
            // `plain` has already taken out more, and replaced it one for one.
            let changed_after = self.options.iter().rev().take_while(|o| **o != Opt::Plain).count() > 0;
            if !plain || changed_after {
                text = safe_text(&text);
            }
            if !text.is_empty() {
                return Some(text);
            }
        }
        let fallback = self.fallback.as_ref()?;
        let mut text = String::new();
        for part in fallback {
            match part {
                Part::Text(t) => text.push_str(t),
                Part::Value(v) => text.push_str(&v.text(values)?),
                Part::Folder | Part::Section(_) => {}
            }
        }
        (!text.trim().is_empty()).then_some(text)
    }

    fn raw(&self, v: &EpisodeValues) -> Option<String> {
        let number = |n: i64| {
            let width = self.options.iter().find_map(|o| if let Opt::Pad(n) = o { Some(*n) } else { None });
            format!("{n:0width$}", width = width.unwrap_or(1))
        };
        let given = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        // A few feeds have no dates. The day of the download is close, and it doesn't change.
        let published = v.published.unwrap_or(v.downloaded);
        Some(match self.var {
            Var::Podcast => v.podcast.clone(),
            Var::PodcastAuthor => given(&v.podcast_author)?,
            Var::PodcastId => number(v.podcast_id.into()),
            Var::Title => v.title.clone(),
            Var::Id => number(v.episode_id.into()),
            Var::Guid => given(&v.guid)?,
            // Most episodes are full ones, so only the others are worth telling apart.
            Var::Type => given(&v.episode_type).filter(|t| t != "full")?,
            Var::Season => number(v.season?.into()),
            Var::Episode => number(v.episode?.into()),
            Var::Track => number(v.track?.into()),
            Var::Duration => {
                let seconds = v.duration.filter(|d| *d > 0)?;
                if self.options.contains(&Opt::Seconds) {
                    seconds.to_string()
                } else if self.options.contains(&Opt::Minutes) {
                    ((seconds + 30) / 60).max(1).to_string()
                } else {
                    let minutes = ((seconds + 30) / 60).max(1);
                    if minutes < 60 { format!("{minutes}m") } else { format!("{}h{:02}m", minutes / 60, minutes % 60) }
                }
            }
            Var::Date => self.date(published),
            Var::DownloadDate => self.date(v.downloaded),
            Var::Year => number(published.year().into()),
            Var::Month => self.two_digits(published.month()),
            Var::Day => self.two_digits(published.day()),
            Var::Username => v.username.clone(),
            Var::UserId => number(v.user_id.into()),
        })
    }

    fn two_digits(&self, n: u32) -> String {
        let width = self.options.iter().find_map(|o| if let Opt::Pad(n) = o { Some(*n) } else { None });
        format!("{n:0width$}", width = width.unwrap_or(2))
    }

    fn date(&self, date: NaiveDateTime) -> String {
        let format = self.options.iter().find_map(|o| if let Opt::Date(f) = o { Some(f) } else { None });
        let Some(format) = format else { return date.format("%Y-%m-%d").to_string() };
        let mut text = String::new();
        for part in format {
            match part {
                DatePart::Text(c) => text.push(*c),
                // A day has no minutes when the feed's date can't be written, so this can't fail.
                DatePart::Token(token) => {
                    let _ = write!(text, "{}", date.with_nanosecond(0).unwrap_or(date).format(token));
                }
            }
        }
        text
    }
}

/// Letters, digits, spaces, `-` and `_`; anything else becomes `_`. How downloads were always named.
fn plain_text(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Lowercase words joined by `-`.
fn slug(text: &str) -> String {
    let mut slug = String::with_capacity(text.len());
    for c in text.nfc().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || is_combining_mark(c) {
            slug.push(c);
        } else if matches!(c, '\'' | '’') {
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_string()
}

/// A value without anything a file name can't have on Linux, macOS, Windows or a network share.
fn safe_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.nfc().peekable();
    while let Some(c) = chars.next() {
        match c {
            // "Part 1: The end" reads better as "Part 1 - The end" than "Part 1- The end".
            ':' if chars.peek().is_some_and(|c| c.is_whitespace()) && !out.is_empty() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push('-');
            }
            '/' | '\\' | ':' | '|' => out.push('-'),
            '"' => out.push('\''),
            '?' | '*' | '<' | '>' => {}
            // Text direction overrides can disguise a name; the others can't be seen.
            '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{FFF0}'..='\u{FFFB}' => {}
            c if c.is_whitespace() || c.is_control() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn day(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(8, 5, 9).unwrap()
    }

    fn episode() -> EpisodeValues {
        EpisodeValues {
            episode_id: 812,
            podcast_id: 14,
            user_id: 3,
            username: "sam".into(),
            podcast: "The Daily Show".into(),
            podcast_author: Some("Some Network".into()),
            title: "Pilot".into(),
            guid: Some("https://show.example/?p=1".into()),
            episode_type: Some("full".into()),
            season: Some(2),
            episode: Some(7),
            track: Some(19),
            duration: Some(3725),
            published: Some(day(2026, 3, 9)),
            downloaded: day(2026, 12, 1),
        }
    }

    fn path(template: &str, values: &EpisodeValues) -> String {
        Template::parse(template).unwrap_or_else(|e| panic!("{template}: {e:?}")).render(values).display()
    }

    fn titled(template: &str, title: &str) -> String {
        path(template, &EpisodeValues { title: title.into(), ..episode() })
    }

    fn error(template: &str) -> (&'static str, String, usize, usize) {
        let e = Template::parse(template).expect_err(template);
        assert!(!e.message().is_empty());
        assert!(e.position + e.length <= template.trim().chars().count(), "{template}: {e:?}");
        (e.code, e.text, e.position, e.length)
    }

    #[test]
    fn the_default_names_files_as_before() {
        // Copied from the code that named downloads before templates.
        let before = |podcast: &str, title: &str, date: &str, user: i32, id: i32| {
            let safe = |s: &str| {
                s.chars()
                    .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
                    .collect::<String>()
                    .trim()
                    .to_string()
            };
            std::path::Path::new("/d").join(safe(podcast)).join(format!("{date}_{}_{user}_{id}.mp3", safe(title)))
        };
        let template = Template::stored(None);
        assert!(template.is_default());
        for (podcast, title) in [
            ("The Daily Show", "Pilot"),
            (" Spaced  out ", " \"What?\"  An intro: part 1/2 "),
            ("AC/DC & Friends", "../../etc/passwd"),
            ("CON", "..."),
            ("youtube", "Ünïcode – 日本語 🎧"),
            ("...", ""),
            ("folder", "a\u{301}bc\tdef\n"),
        ] {
            let values = EpisodeValues { podcast: podcast.into(), title: title.into(), ..episode() };
            let path = template.render(&values);
            assert_eq!(path.under(std::path::Path::new("/d")), before(podcast, title, "2026-03-09", 3, 812), "{podcast} / {title}");
            assert_eq!(path.podcast_folder, Some(1));
        }
        // Without a publish date, the day of the download.
        let values = EpisodeValues { published: None, ..episode() };
        assert_eq!(template.render(&values).display(), "The Daily Show/2026-12-01_Pilot_3_812.mp3");
        // A title too long for a file name failed to download. It keeps its end now.
        let name = template.render(&EpisodeValues { title: "é".repeat(200), ..episode() }).file_name();
        assert!(name.len() <= 255 && name.ends_with("é_3_812.mp3"), "{name}");
    }

    #[test]
    fn every_preset_is_valid() {
        for (name, template) in PRESETS {
            let parsed = Template::parse(template).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert!(parsed.tells_episodes_apart(), "{name}");
        }
        let show = |name: &str, v: &EpisodeValues| path(PRESETS.iter().find(|(n, _)| *n == name).unwrap().1, v);
        let numbered = episode();
        let bare = EpisodeValues { season: None, episode: None, ..episode() };
        assert_eq!(show("media_server", &numbered), "The Daily Show/Season 02/The Daily Show - S02E07 - Pilot.mp3");
        assert_eq!(show("media_server", &bare), "The Daily Show/The Daily Show - Pilot.mp3");
        assert_eq!(show("season_folders", &numbered), "The Daily Show/Season 2/07 - Pilot.mp3");
        assert_eq!(show("season_folders", &bare), "The Daily Show/Pilot.mp3");
        assert_eq!(show("audiobookshelf", &bare), "The Daily Show/Pilot.mp3");
        assert_eq!(show("by_year", &bare), "The Daily Show/2026/2026-03-09 - Pilot.mp3");
        assert_eq!(show("track_numbers", &bare), "The Daily Show/0019 - Pilot.mp3");
        assert_eq!(show("one_folder", &bare), "The Daily Show - 2026-03-09 - Pilot.mp3");
    }

    #[test]
    fn variables_and_formats() {
        let v = episode();
        assert_eq!(path("{podcast_author}/{podcast_id}/{id}", &v), "Some Network/14/812.mp3");
        assert_eq!(path("{guid}", &v), "https---show.example-p=1.mp3");
        assert_eq!(path("{year}/{month}/{day} {title}", &v), "2026/03/09 Pilot.mp3");
        assert_eq!(path("{month:1} {day:3} {title}", &v), "3 009 Pilot.mp3");
        assert_eq!(path("{date:DD.MM.YY} {title}", &v), "09.03.26 Pilot.mp3");
        assert_eq!(path("{date:D MMM YYYY, dddd HH-mm-ss}", &v), "9 Mar 2026, Monday 08-05-09.mp3");
        assert_eq!(path("{date:MMMM ddd M}", &v), "March Mon 3.mp3");
        assert_eq!(path("{download_date} {title}", &v), "2026-12-01 Pilot.mp3");
        assert_eq!(path("{season:02}x{episode:003} {track:1}", &v), "02x007 19.mp3");
        assert_eq!(path("{duration} {duration:minutes} {duration:seconds} {title}", &v), "1h02m 62 3725 Pilot.mp3");
        assert_eq!(path("{duration}", &EpisodeValues { duration: Some(20), ..v.clone() }), "1m.mp3");
        assert_eq!(path("{username} {user_id} {title}", &v), "sam 3 Pilot.mp3");
        assert_eq!(path("{ TITLE }", &v), "Pilot.mp3");
    }

    #[test]
    fn only_special_episodes_have_a_type() {
        let mut v = episode();
        assert_eq!(path("{title}[ ({type})]", &v), "Pilot.mp3");
        assert_eq!(path("{type|full} {title}", &v), "full Pilot.mp3");
        v.episode_type = Some("bonus".into());
        assert_eq!(path("{title}[ ({type})]", &v), "Pilot (bonus).mp3");
    }

    #[test]
    fn sections_vanish_without_a_value() {
        let full = episode();
        let bare = EpisodeValues { season: None, episode: None, ..episode() };
        let no_season = EpisodeValues { season: None, ..episode() };
        let t = "[S{season:02}E{episode:02} - ]{title}";
        assert_eq!(path(t, &full), "S02E07 - Pilot.mp3");
        assert_eq!(path(t, &bare), "Pilot.mp3");
        assert_eq!(path(t, &no_season), "Pilot.mp3");
        // Nested: each part goes on its own.
        let t = "[[S{season}]E{episode} ]{title}";
        assert_eq!(path(t, &full), "S2E7 Pilot.mp3");
        assert_eq!(path(t, &no_season), "E7 Pilot.mp3");
        assert_eq!(path(t, &bare), "Pilot.mp3");
        // A section with a folder in it takes the folder along.
        assert_eq!(path("{podcast}/[Season {season}/]{title}", &full), "The Daily Show/Season 2/Pilot.mp3");
        assert_eq!(path("{podcast}/[Season {season}/]{title}", &bare), "The Daily Show/Pilot.mp3");
        // Zero is a season (specials), not a missing one.
        assert_eq!(path("[S{season} ]{title}", &EpisodeValues { season: Some(0), ..episode() }), "S0 Pilot.mp3");
    }

    #[test]
    fn fallbacks_stand_in_for_missing_values() {
        let bare = EpisodeValues { season: None, podcast_author: Some("  ".into()), ..episode() };
        assert_eq!(path("{season|0} {title}", &bare), "0 Pilot.mp3");
        assert_eq!(path("{season:02|0} {title}", &episode()), "02 Pilot.mp3");
        assert_eq!(path("{podcast_author|Unknown author}/{title}", &bare), "Unknown author/Pilot.mp3");
        assert_eq!(path("{season|{year}}/{title}", &bare), "2026/Pilot.mp3");
        assert_eq!(path("{season|{podcast_author|none}} {title}", &bare), "none Pilot.mp3");
        // A section whose variable falls back is complete.
        assert_eq!(path("[S{season|1} ]{title}", &bare), "S1 Pilot.mp3");
        assert_eq!(path("{season|} {title}", &bare), "Pilot.mp3");
        // A value that is empty once cleaned counts as missing.
        assert_eq!(titled("{title|Untitled}", "???"), "Untitled.mp3");
    }

    #[test]
    fn modifiers() {
        assert_eq!(titled("{title:lower}", "ÀB c"), "àb c.mp3");
        assert_eq!(titled("{title:upper}", "straße"), "STRASSE.mp3");
        assert_eq!(titled("{title:slug}", "  It's: A \"Test\" — №5! "), "its-a-test-5.mp3");
        assert_eq!(titled("{title:plain}", "It's: A/B"), "It_s_ A_B.mp3");
        assert_eq!(titled("{title:truncate(4)}", "Hi there"), "Hi t.mp3");
        assert_eq!(titled("{title:truncate(3)}", "Hi there"), "Hi.mp3");
        assert_eq!(titled("{title:replace( ,_)}", "a b c"), "a_b_c.mp3");
        assert_eq!(titled("{title:replace(:, –)}", "Part 1: End"), "Part 1– End.mp3");
        assert_eq!(titled("{title:replace(Ep.,)}", "Ep. 5"), "5.mp3");
        assert_eq!(titled("{title:replace(\\,,;):replace(\\),!)}", "a,b)"), "a;b!.mp3");
        assert_eq!(titled("{title:lower:replace(the ,):truncate(5):upper}", "The Great Escape"), "GREAT.mp3");
        assert_eq!(path("{podcast:truncate(1):upper}/{podcast}/{title}", &episode()), "T/The Daily Show/Pilot.mp3");
        assert_eq!(path("{date:MMMM YYYY:lower} {title}", &episode()), "march 2026 Pilot.mp3");
    }

    #[test]
    fn values_never_add_folders_or_escape() {
        let root = std::path::Path::new("/downloads");
        let bad = [
            "../../etc/passwd", "..", ".", "/", "\\", "..\\..\\x", "/abs", "a/../b", "~", "C:\\x", "\0", "a\0b", "..\u{202E}/", "．．／", "%2e%2e%2f",
            "{title}", "[{id}]", "\n../", " .. ", "...", "-", "NUL", "con.txt", "a\r\nb",
        ];
        let templates = [
            "{podcast}/{title}", "{title}/{title}", "{title}", "x{title}/{guid}", "{title:lower}/{title:slug}", "{title:replace(a,/)}/{title:replace(a,..)}",
            "{title:replace(e,\\\\)}", "{title:truncate(2)}/{title:truncate(1)}", "{title:plain:replace(_,/)}", "{username}/{podcast_author|x}/{title:upper}",
            "[{guid}/]{title}", DEFAULT_TEMPLATE,
        ];
        for template in templates {
            let parsed = Template::parse(template).unwrap();
            let folders = template.matches('/').count();
            for value in bad {
                let v = EpisodeValues {
                    title: value.into(),
                    podcast: value.into(),
                    podcast_author: Some(value.into()),
                    guid: Some(value.into()),
                    username: value.into(),
                    ..episode()
                };
                let path = parsed.render(&v);
                let full = path.under(root);
                assert!(full.starts_with(root), "{template} {value:?}: {full:?}");
                assert!(path.folders.len() <= folders, "{template} {value:?}: {path:?}");
                assert_eq!(full.components().count(), 2 + path.folders.len() + 1, "{template} {value:?}: {full:?}");
                for name in path.folders.iter().chain([&path.name]) {
                    assert!(!name.is_empty() && name != "." && name != "..", "{template} {value:?}: {path:?}");
                    assert!(!name.contains(['/', '\\', '\0']) && !name.chars().any(char::is_control), "{template} {value:?}: {path:?}");
                    if template != DEFAULT_TEMPLATE {
                        assert!(!name.starts_with(['.', ' ']) && !name.ends_with(['.', ' ']), "{template} {value:?}: {path:?}");
                        assert!(!name.contains([':', '*', '?', '"', '<', '>', '|']), "{template} {value:?}: {path:?}");
                        assert!(!is_reserved(name), "{template} {value:?}: {path:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn awkward_titles_stay_readable() {
        assert_eq!(titled("{title}", "Part 1: The end"), "Part 1 - The end.mp3");
        assert_eq!(titled("{title}", "Part 1 : The end"), "Part 1 - The end.mp3");
        assert_eq!(titled("{title}", "10:30 AC/DC"), "10-30 AC-DC.mp3");
        assert_eq!(titled("{title}", "What \"now\"?"), "What 'now'.mp3");
        assert_eq!(titled("{title}", "a\t b\u{a0} c"), "a b c.mp3");
        assert_eq!(titled("{title}", "Wait..."), "Wait.mp3");
        assert_eq!(titled("{title}", ".hidden"), "hidden.mp3");
        assert_eq!(titled("{title}", "日本語のエピソード 🎧 – Ünï"), "日本語のエピソード 🎧 – Ünï.mp3");
        assert_eq!(titled("{title}", "می\u{200C}خواهم 👩\u{200D}🚀"), "می\u{200C}خواهم 👩\u{200D}🚀.mp3");
        // One spelling, so the same title is the same file on every system.
        assert_eq!(titled("{title}", "e\u{301}"), titled("{title}", "\u{e9}"));
        assert_eq!(titled("{podcast}/{title}", "???"), "The Daily Show/Episode 812.mp3");
    }

    #[test]
    fn names_with_a_meaning_are_avoided() {
        for name in ["CON", "nul", "Com1", "LPT¹", "aux.v2", "prn "] {
            let path = titled("{title}/{title}", name);
            assert!(path.starts_with('_') && path.contains("/_"), "{path}");
        }
        assert_eq!(titled("{title}", "Console"), "Console.mp3");
        assert_eq!(titled("{title}", "COM10"), "COM10.mp3");
        assert_eq!(titled("{podcast}/{title}", "Folder"), "The Daily Show/_Folder.mp3");
        let v = EpisodeValues { podcast: "YouTube".into(), ..episode() };
        assert_eq!(path("{podcast}/{podcast}/{title}", &v), "_YouTube/YouTube/Pilot.mp3");
    }

    #[test]
    fn long_names_are_cut_by_bytes_and_keep_their_end() {
        let family = "👩\u{200D}👩\u{200D}👧";
        for title in ["x".repeat(400), "é".repeat(200), "語".repeat(200), "🎧".repeat(120), "e\u{301}\u{302}".repeat(100), family.repeat(30)] {
            let v = EpisodeValues { title: title.clone(), podcast: title.clone(), ..episode() };
            let path = Template::parse("{podcast}/{podcast} - {title} - E{episode}").unwrap().render(&v);
            assert!(path.name.ends_with(" - E7"), "{}", path.name);
            assert!(path.name.len() > 200, "{}", path.name.len());
            for (name, room) in path.folders.iter().map(|f| (f.clone(), 0)).chain([(path.numbered(i32::MAX, 99).name, ".json".len())]) {
                assert!(name.len() + room <= 255, "{} bytes", name.len());
                assert!(!name.trim_end().ends_with('\u{200D}'));
            }
            // Never half a character.
            let kept = path.name.split(" - ").nth(1).unwrap();
            assert!(title.nfc().collect::<String>().starts_with(kept), "{kept}");
            assert!(!title.contains('\u{200D}') || kept.ends_with('👧') || kept.ends_with('👩'), "{kept}");
        }
        // Text the template wrote is only cut when nothing else is left.
        let text = "a".repeat(300);
        let path = Template::parse(&format!("{text}{{title}}")).unwrap().render(&episode());
        assert_eq!(path.name, "a".repeat(FILE_BYTES));
    }

    #[test]
    fn episodes_with_one_name_get_their_id() {
        let path = Template::parse("{podcast}/{title}").unwrap().render(&episode());
        assert_eq!(path.numbered(812, 0), path);
        assert_eq!(path.numbered(812, 1).display(), "The Daily Show/Pilot (812).mp3");
        assert_eq!(path.numbered(812, 2).display(), "The Daily Show/Pilot (812-2).mp3");
    }

    #[test]
    fn the_podcast_folder_is_the_one_named_after_it() {
        let folder = |t: &str| Template::parse(t).unwrap().render(&episode()).podcast_folder;
        assert_eq!(folder("{podcast}/{title}"), Some(1));
        assert_eq!(folder("{podcast_author}/{podcast}/{year}/{title}"), Some(2));
        assert_eq!(folder("{podcast:truncate(1)}/{podcast}/{title}"), Some(2));
        assert_eq!(folder("{year}/{podcast} - {title}"), None);
        assert_eq!(folder("{podcast} {title}"), None);
    }

    #[test]
    fn text_can_be_escaped() {
        assert_eq!(path("\\[{year}\\] \\{{title}\\} (a, b)", &episode()), "[2026] {Pilot} (a, b).mp3");
    }

    #[test]
    fn errors_say_what_and_where() {
        assert_eq!(error("  "), ("empty", "".into(), 0, 0));
        assert_eq!(error(&"{id}".repeat(200)).0, "too_long");
        assert_eq!(error("{podcast}/{titel}"), ("unknown_variable", "titel".into(), 11, 5));
        assert_eq!(error("{podcast}/{title"), ("unclosed_variable", "{".into(), 10, 1));
        assert_eq!(error("{podcast/{title}"), ("unclosed_variable", "{".into(), 0, 1));
        assert_eq!(error("{title:lower"), ("unclosed_variable", "{".into(), 0, 1));
        assert_eq!(error("{title:truncate(4}"), ("unclosed_variable", "{".into(), 0, 1));
        assert_eq!(error("{title|x"), ("unclosed_variable", "{".into(), 0, 1));
        assert_eq!(error("{title} [S{season}"), ("unclosed_section", "[".into(), 8, 1));
        assert_eq!(error("{title}}"), ("stray_brace", "}".into(), 7, 1));
        assert_eq!(error("{title}]"), ("stray_bracket", "]".into(), 7, 1));
        assert_eq!(error("{} {title}"), ("missing_name", "".into(), 0, 2));
        assert_eq!(error("{title}.{ext}"), ("extension", "ext".into(), 8, 5));
        assert_eq!(error("{title}.MP3"), ("extension", ".mp3".into(), 7, 4));
        assert_eq!(error("{title:bold}"), ("unknown_option", "bold".into(), 7, 4));
        assert_eq!(error("{title:02}"), ("unknown_option", "02".into(), 7, 2));
        assert_eq!(error("{title:lower:02}"), ("unknown_option", "02".into(), 13, 2));
        assert_eq!(error("{episode:0}"), ("unknown_option", "0".into(), 9, 1));
        assert_eq!(error("{episode:99999999999999999999999}").0, "unknown_option");
        assert_eq!(error("{title:}"), ("unknown_option", "".into(), 7, 1));
        assert_eq!(error("{date:YYYY-QQ}"), ("date_format", "QQ".into(), 11, 2));
        assert_eq!(error("{date:YYYY/MM}"), ("bad_character", "/".into(), 10, 1));
        assert_eq!(error("{date:HH:mm} {title}").0, "unknown_option");
        assert_eq!(error("{title:truncate(x)}"), ("bad_argument", "truncate(x)".into(), 7, 11));
        assert_eq!(error("{title:truncate}").0, "bad_argument");
        assert_eq!(error("{title:truncate(0)}").0, "bad_argument");
        assert_eq!(error("{title:replace(a)}").0, "bad_argument");
        assert_eq!(error("{title:replace(,b)}").0, "bad_argument");
        assert_eq!(error("{podcast}: {title}"), ("bad_character", ":".into(), 9, 1));
        assert_eq!(error("日本? {title}"), ("bad_character", "?".into(), 2, 1));
        assert_eq!(error("a\n{title}").0, "bad_character");
        assert_eq!(error("{podcast}\\{title}").0, "stray_brace");
        assert_eq!(error("{podcast}\\x{title}"), ("bad_escape", "\\".into(), 9, 1));
        assert_eq!(error("{podcast}\\:{title}").0, "bad_character");
        assert_eq!(error("{season|a/b}"), ("bad_character", "/".into(), 9, 1));
        assert_eq!(error("{season|[a]}").0, "bad_character");
        assert_eq!(error("../{title}"), ("leading_dot", ".".into(), 0, 1));
        assert_eq!(error("{podcast}/ .{title}"), ("leading_dot", ".".into(), 11, 1));
        assert_eq!(error("/{title}"), ("empty_folder", "".into(), 0, 1));
        assert_eq!(error("{podcast}//{title}"), ("empty_folder", "".into(), 10, 1));
        assert_eq!(error("{podcast}/{title}/"), ("no_file_name", "".into(), 18, 0));
        assert_eq!(error("{podcast}/episode"), ("fixed_file_name", "episode".into(), 10, 7));
        assert_eq!(error("[bonus ]{title}"), ("section_without_variable", "[bonus ]".into(), 0, 8));
        assert_eq!(error("[[[[[[{id}]]]]]]").0, "too_deep");
        assert_eq!(error("{season|{season|{season|{season|{season|{id}}}}}}").0, "too_deep");
        assert_eq!(error(&format!("{}{{title}}", "a/".repeat(11))).0, "too_many_folders");
    }

    #[test]
    fn any_input_is_refused_or_safe() {
        // Every string of a few awkward pieces, in every order.
        let pieces = ["{title}", "{", "}", "[", "]", "/", "\\", "..", "{season", ":02", "|", "x", "{date:YYYY}", " "];
        let v = EpisodeValues { title: "../é".into(), ..episode() };
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    for d in pieces {
                        let source = [a, b, c, d].concat();
                        match Template::parse(&source) {
                            Err(e) => assert!(e.position + e.length <= source.trim().chars().count(), "{source}: {e:?}"),
                            Ok(t) => {
                                let path = t.render(&v);
                                let names = path.folders.iter().chain([&path.name]);
                                assert!(names.clone().all(|n| !n.is_empty() && !n.starts_with('.') && !n.contains('/')), "{source}: {path:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn templates_without_a_distinct_name_are_noticed() {
        let apart = |t: &str| Template::parse(t).unwrap().tells_episodes_apart();
        assert!(apart("{podcast}/{title}") && apart("{podcast} [{episode}]") && apart("{season|{id}}"));
        assert!(!apart("{title}/{podcast}") && !apart("{podcast} S{season}"));
    }
}
