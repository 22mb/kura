use std::fs::OpenOptions;
use std::io::{self, Stderr, Write};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode, size as terminal_size};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

use crate::scan::Repo;
use crate::tty;

pub enum Outcome {
    Selected(String),
    Aborted,
}

const VIEWPORT_HEIGHT_PERCENT: u16 = 40;
const MIN_VIEWPORT_ROWS: u16 = 3;
const FALLBACK_TERMINAL_ROWS: u16 = 24;

/// `Drop` alone does not run under `panic = "abort"`, which would leave the
/// terminal stuck in raw mode after a panic.
struct RawModeGuard;

impl RawModeGuard {
    fn enable() -> Result<Self, String> {
        enable_raw_mode().map_err(|e| format!("failed to enter terminal raw mode: {e}"))?;
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = disable_raw_mode();
            default_hook(info);
        }));
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

pub fn run(repos: &[Repo], query: &str) -> Result<Outcome, String> {
    let mut state = State::new(repos, query);
    // Scripts invoke `-q` outside an interactive terminal, so an unambiguous
    // match must succeed without opening `/dev/tty`.
    if !query.is_empty()
        && state.hits.len() == 1
        && let Some(repo) = state.selected_repo()
    {
        return Ok(Outcome::Selected(
            repo.abs_path.to_string_lossy().into_owned(),
        ));
    }

    // Terminal cursor probes write escape sequences to this descriptor in
    // addition to reading responses from it.
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|e| format!("failed to open /dev/tty: {e}"))?;
    // Crossterm queries `/dev/tty` before falling back to stdout, so piped
    // stdout does not prevent reading the terminal height.
    let rows = match terminal_size() {
        Ok((_, rows)) if rows > 0 => rows,
        _ => FALLBACK_TERMINAL_ROWS,
    };
    // Multiplying `rows * VIEWPORT_HEIGHT_PERCENT` in `u16` would overflow on
    // tall terminals.
    let height = ((rows as u32 * VIEWPORT_HEIGHT_PERCENT as u32 / 100) as u16)
        .clamp(MIN_VIEWPORT_ROWS, rows.max(MIN_VIEWPORT_ROWS));

    let stdout_guard = tty::StdoutGuard::redirect_to(&tty)?;

    let raw_mode = RawModeGuard::enable()?;
    let backend = CrosstermBackend::new(io::stderr());
    let terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    );

    let result = match terminal {
        Ok(mut terminal) => {
            let outcome = event_loop(&mut terminal, &mut state);
            let _ = terminal.clear();
            let _ = terminal.show_cursor();
            // `Terminal::clear()` leaves the cursor at the prompt's caret column
            // instead of column 0.
            let _ = write!(io::stderr(), "\r");
            let _ = io::stderr().flush();
            outcome
        }
        Err(e) => Err(format!("failed to initialize terminal UI: {e}")),
    };

    drop(raw_mode);
    drop(stdout_guard);
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stderr>>,
    state: &mut State,
) -> Result<Outcome, String> {
    loop {
        terminal
            .draw(|frame| state.render(frame))
            .map_err(|e| format!("failed to render selector UI: {e}"))?;

        let ev = event::read().map_err(|e| format!("failed to read terminal input: {e}"))?;
        let Event::Key(key) = ev else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match state.handle(key) {
            Action::Continue => {}
            Action::Abort => return Ok(Outcome::Aborted),
            Action::Accept => {
                return Ok(match state.selected_repo() {
                    Some(repo) => Outcome::Selected(repo.abs_path.to_string_lossy().into_owned()),
                    None => Outcome::Aborted,
                });
            }
        }
    }
}

enum Action {
    Continue,
    Abort,
    Accept,
}

struct Hit {
    repo_index: usize,
    matched_graphemes: Vec<u32>,
}

struct State<'a> {
    repos: &'a [Repo],
    query: String,
    caret: usize,
    hits: Vec<Hit>,
    cursor: usize,
    offset: usize,
    matcher: Matcher,
}

impl<'a> State<'a> {
    fn new(repos: &'a [Repo], query: &str) -> Self {
        let mut state = Self {
            repos,
            query: query.to_string(),
            caret: query.chars().count(),
            hits: Vec::new(),
            cursor: 0,
            offset: 0,
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
        };
        state.refilter();
        state
    }

    fn byte_offset_of_char(&self, char_index: usize) -> usize {
        self.query
            .char_indices()
            .nth(char_index)
            .map_or(self.query.len(), |(i, _)| i)
    }

    fn query_chars(&self) -> usize {
        self.query.chars().count()
    }

    /// Double-width glyphs occupy two terminal columns, so a `char` count
    /// would misalign the cursor.
    fn display_width_before_caret(&self) -> u16 {
        self.query
            .chars()
            .take(self.caret)
            .map(|c| c.width().unwrap_or(0) as u32)
            .sum::<u32>()
            .min(u16::MAX as u32) as u16
    }

    fn refilter(&mut self) {
        self.hits.clear();

        if self.query.is_empty() {
            self.hits
                .extend((0..self.repos.len()).map(|repo_index| Hit {
                    repo_index,
                    matched_graphemes: Vec::new(),
                }));
        } else {
            let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
            let mut buf = Vec::new();
            let mut scored: Vec<(u32, Hit)> = Vec::new();
            for (repo_index, repo) in self.repos.iter().enumerate() {
                let mut matched_graphemes = Vec::new();
                let haystack = Utf32Str::new(&repo.rel_path, &mut buf);
                if let Some(score) =
                    pattern.indices(haystack, &mut self.matcher, &mut matched_graphemes)
                {
                    matched_graphemes.sort_unstable();
                    matched_graphemes.dedup();
                    scored.push((
                        score,
                        Hit {
                            repo_index,
                            matched_graphemes,
                        },
                    ));
                }
            }
            // Unstable sorting would scramble tied candidates while typing instead of
            // keeping `repos`'s path order.
            scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            self.hits.extend(scored.into_iter().map(|(_, hit)| hit));
        }

        self.cursor = 0;
        self.offset = 0;
    }

    fn selected_repo(&self) -> Option<&Repo> {
        self.hits
            .get(self.cursor)
            .map(|hit| &self.repos[hit.repo_index])
    }

    fn handle(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter => return Action::Accept,
            KeyCode::Esc => return Action::Abort,
            KeyCode::Char('c') if ctrl => return Action::Abort,
            KeyCode::Up => self.move_cursor(-1),
            KeyCode::Down => self.move_cursor(1),
            KeyCode::Char('p' | 'k') if ctrl => self.move_cursor(-1),
            KeyCode::Char('n' | 'j') if ctrl => self.move_cursor(1),
            KeyCode::Left => self.caret = self.caret.saturating_sub(1),
            KeyCode::Right => self.caret = (self.caret + 1).min(self.query_chars()),
            KeyCode::Char('b') if ctrl => self.caret = self.caret.saturating_sub(1),
            KeyCode::Char('f') if ctrl => {
                self.caret = (self.caret + 1).min(self.query_chars());
            }
            KeyCode::Home => self.caret = 0,
            KeyCode::End => self.caret = self.query_chars(),
            KeyCode::Char('a') if ctrl => self.caret = 0,
            KeyCode::Char('e') if ctrl => self.caret = self.query_chars(),
            KeyCode::Char('u') if ctrl => self.delete_before_caret(),
            KeyCode::Char('w') if ctrl => self.delete_word_before_caret(),
            KeyCode::Backspace => self.delete_char_before_caret(),
            KeyCode::Delete => self.delete_char_at_caret(),
            KeyCode::Char('d') if ctrl => self.delete_char_at_caret(),
            KeyCode::Char(c) if !ctrl => self.insert_char(c),
            _ => {}
        }
        Action::Continue
    }

    fn insert_char(&mut self, c: char) {
        let at = self.byte_offset_of_char(self.caret);
        self.query.insert(at, c);
        self.caret += 1;
        self.refilter();
    }

    fn delete_char_before_caret(&mut self) {
        if self.caret > 0 {
            let start = self.byte_offset_of_char(self.caret - 1);
            let end = self.byte_offset_of_char(self.caret);
            self.query.replace_range(start..end, "");
            self.caret -= 1;
            self.refilter();
        }
    }

    fn delete_char_at_caret(&mut self) {
        if self.caret < self.query_chars() {
            let start = self.byte_offset_of_char(self.caret);
            let end = self.byte_offset_of_char(self.caret + 1);
            self.query.replace_range(start..end, "");
            self.refilter();
        }
    }

    fn delete_before_caret(&mut self) {
        let end = self.byte_offset_of_char(self.caret);
        self.query.replace_range(..end, "");
        self.caret = 0;
        self.refilter();
    }

    fn delete_word_before_caret(&mut self) {
        let end = self.byte_offset_of_char(self.caret);
        let before = &self.query[..end];
        let is_sep = |c: char| c.is_whitespace() || c == '/';
        // Scanning directly from a trailing separator would stop there and delete
        // nothing, unlike readline.
        let stripped = before.trim_end_matches(is_sep);
        // Multi-byte separators such as U+3000 are wider than 1 byte, so `+ 1`
        // would slice mid-codepoint and panic.
        let start = stripped
            .char_indices()
            .rev()
            .find(|(_, c)| is_sep(*c))
            .map_or(0, |(pos, c)| pos + c.len_utf8());
        self.query.replace_range(start..end, "");
        self.caret = self.query[..start].chars().count();
        self.refilter();
    }

    fn move_cursor(&mut self, delta: i32) {
        if self.hits.is_empty() {
            return;
        }
        let last = self.hits.len() - 1;
        self.cursor = match delta {
            d if d < 0 => self.cursor.saturating_sub(1),
            _ => (self.cursor + 1).min(last),
        };
    }

    fn render(&mut self, frame: &mut Frame) {
        let [prompt_area, list_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(frame.area());

        self.render_prompt(frame, prompt_area);
        self.render_list(frame, list_area);
    }

    fn render_prompt(&self, frame: &mut Frame, area: Rect) {
        let counter = format!("{}/{}", self.hits.len(), self.repos.len());
        let prompt = Line::from(vec![
            Span::styled("> ", Style::default().fg(Color::Red)),
            Span::raw(&self.query),
        ]);
        frame.render_widget(Paragraph::new(prompt), area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                counter,
                Style::default().fg(Color::DarkGray),
            )))
            .right_aligned(),
            area,
        );

        let cursor_x = (area.x + 2).saturating_add(self.display_width_before_caret());
        frame.set_cursor_position((cursor_x.min(area.right().saturating_sub(1)), area.y));
    }

    fn render_list(&mut self, frame: &mut Frame, area: Rect) {
        let visible = area.height as usize;
        if visible == 0 {
            return;
        }
        self.scroll_to_cursor(visible);

        let lines: Vec<Line> = self
            .hits
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(visible)
            .map(|(i, hit)| self.render_row(hit, i == self.cursor))
            .collect();

        frame.render_widget(Paragraph::new(lines), area);
    }

    fn scroll_to_cursor(&mut self, visible: usize) {
        if self.cursor < self.offset {
            self.offset = self.cursor;
        } else if self.cursor >= self.offset + visible {
            self.offset = self.cursor + 1 - visible;
        }
    }

    fn render_row(&self, hit: &Hit, selected: bool) -> Line<'static> {
        let repo = &self.repos[hit.repo_index];
        // Visual emphasis belongs on the repository name rather than the
        // host/owner prefix.
        let name_start = repo.rel_path.rfind('/').map_or(0, |pos| pos + 1);

        let mut spans = vec![Span::styled(
            if selected { "❯ " } else { "  " },
            Style::default().fg(Color::Red),
        )];

        let base = if selected {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };

        let mut current = String::new();
        let mut current_style: Option<Style> = None;
        // Nucleo's `Utf32Str` reports matched indices in grapheme units rather
        // than `char`s or bytes.
        for (grapheme_index, (byte_index, grapheme)) in
            repo.rel_path.grapheme_indices(true).enumerate()
        {
            let style = if hit.matched_graphemes.contains(&(grapheme_index as u32)) {
                base.fg(Color::Green)
            } else if byte_index < name_start {
                base.fg(Color::DarkGray)
            } else {
                base
            };
            if current_style != Some(style) {
                if let Some(prev) = current_style {
                    spans.push(Span::styled(std::mem::take(&mut current), prev));
                }
                current_style = Some(style);
            }
            current.push_str(grapheme);
        }
        if let Some(style) = current_style {
            spans.push(Span::styled(current, style));
        }

        let line = Line::from(spans);
        if selected {
            line.style(Style::default().bg(Color::Indexed(236)))
        } else {
            line
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repos(names: &[&str]) -> Vec<Repo> {
        names
            .iter()
            .map(|n| Repo {
                abs_path: PathBuf::from(format!("/root/{n}")),
                rel_path: n.to_string(),
            })
            .collect()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn type_str(state: &mut State, s: &str) {
        for c in s.chars() {
            state.handle(key(KeyCode::Char(c)));
        }
    }

    #[test]
    fn insert_at_caret_in_the_middle() {
        let repos = repos(&["github.com/a/kura"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "ura");
        state.handle(ctrl('a'));
        type_str(&mut state, "k");
        assert_eq!(state.query, "kura");
        assert_eq!(state.caret, 1);
    }

    #[test]
    fn backspace_removes_cjk_before_caret() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日本語");
        state.handle(key(KeyCode::Backspace));
        assert_eq!(state.query, "日本");
        assert_eq!(state.caret, 2);
    }

    #[test]
    fn delete_at_caret_removes_cjk() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日本語");
        state.handle(ctrl('a'));
        state.handle(key(KeyCode::Delete));
        assert_eq!(state.query, "本語");
        assert_eq!(state.caret, 0);
    }

    #[test]
    fn ctrl_w_with_fullwidth_space_does_not_panic() {
        // U+3000 is a 3-byte separator, so advancing past it by 1 byte would
        // panic on a non-char boundary.
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "ab\u{3000}cd");
        state.handle(ctrl('w'));
        assert_eq!(state.query, "ab\u{3000}");
        assert_eq!(state.caret, 3);
    }

    #[test]
    fn ctrl_w_deletes_word_before_caret_only() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "foo/bar");
        state.handle(ctrl('a'));
        for _ in 0..4 {
            state.handle(key(KeyCode::Right));
        }
        state.handle(ctrl('w'));
        assert_eq!(state.query, "bar");
        assert_eq!(state.caret, 0);
    }

    #[test]
    fn ctrl_u_deletes_before_caret_only() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日本語abc");
        state.handle(key(KeyCode::Left));
        state.handle(ctrl('u'));
        assert_eq!(state.query, "c");
        assert_eq!(state.caret, 0);
    }

    #[test]
    fn caret_movement_clamps_at_edges() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "ab");
        state.handle(key(KeyCode::Right));
        assert_eq!(state.caret, 2);
        state.handle(ctrl('a'));
        state.handle(key(KeyCode::Left));
        assert_eq!(state.caret, 0);
    }

    #[test]
    fn display_width_before_caret_counts_wide_chars_as_two() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日a");
        assert_eq!(state.display_width_before_caret(), 3);
    }

    #[test]
    fn filter_matches_and_selects() {
        let repos = repos(&["github.com/a/apple", "github.com/a/kura"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "kura");
        assert_eq!(state.hits.len(), 1);
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/kura");
    }

    #[test]
    fn initial_query_is_typed_with_caret_at_end() {
        let repos = repos(&["github.com/a/apple", "github.com/a/kura"]);
        let mut state = State::new(&repos, "ku");
        assert_eq!(state.caret, 2);
        assert_eq!(state.hits.len(), 1);
        type_str(&mut state, "ra");
        assert_eq!(state.query, "kura");
    }

    #[test]
    fn run_answers_a_unique_query_without_a_terminal() {
        let repos = repos(&["github.com/a/apple", "github.com/a/kura"]);
        match run(&repos, "kura") {
            Ok(Outcome::Selected(path)) => assert_eq!(path, "/root/github.com/a/kura"),
            _ => panic!("expected the single match to be selected"),
        }
    }

    #[test]
    fn filter_matches_cjk() {
        let repos = repos(&["github.com/a/日本語メモ", "github.com/a/other"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日本");
        assert_eq!(state.hits.len(), 1);
        assert_eq!(
            state.selected_repo().unwrap().rel_path,
            "github.com/a/日本語メモ"
        );
    }

    #[test]
    fn enter_accepts_esc_and_ctrl_c_abort() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        assert!(matches!(state.handle(key(KeyCode::Enter)), Action::Accept));
        assert!(matches!(state.handle(key(KeyCode::Esc)), Action::Abort));
        assert!(matches!(state.handle(ctrl('c')), Action::Abort));
    }

    #[test]
    fn enter_with_no_hits_has_nothing_selected() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "zzz");
        assert!(state.hits.is_empty());
        assert!(matches!(state.handle(key(KeyCode::Enter)), Action::Accept));
        assert!(state.selected_repo().is_none());
    }

    #[test]
    fn list_cursor_moves_and_clamps_at_both_ends() {
        let repos = repos(&["github.com/a/x", "github.com/a/y", "github.com/a/z"]);
        let mut state = State::new(&repos, "");
        for _ in 0..5 {
            state.handle(key(KeyCode::Down));
        }
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/z");
        for _ in 0..5 {
            state.handle(key(KeyCode::Up));
        }
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/x");
        state.handle(ctrl('n'));
        state.handle(ctrl('j'));
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/z");
        state.handle(ctrl('p'));
        state.handle(ctrl('k'));
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/x");
    }

    #[test]
    fn typing_resets_list_cursor_to_top() {
        let repos = repos(&["github.com/a/x", "github.com/a/y"]);
        let mut state = State::new(&repos, "");
        state.handle(key(KeyCode::Down));
        assert_eq!(state.cursor, 1);
        type_str(&mut state, "a");
        assert_eq!(state.cursor, 0);
    }

    #[test]
    fn deleting_forward_at_the_end_is_a_no_op() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "ab");
        state.handle(key(KeyCode::Delete));
        state.handle(ctrl('d'));
        assert_eq!(state.query, "ab");
        assert_eq!(state.caret, 2);
    }

    #[test]
    fn deleting_backward_at_the_start_is_a_no_op() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "ab");
        state.handle(key(KeyCode::Home));
        state.handle(key(KeyCode::Backspace));
        state.handle(ctrl('w'));
        state.handle(ctrl('u'));
        assert_eq!(state.query, "ab");
        assert_eq!(state.caret, 0);
    }

    #[test]
    fn home_end_and_ctrl_b_f_move_the_caret() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "abc");
        state.handle(key(KeyCode::Home));
        assert_eq!(state.caret, 0);
        state.handle(ctrl('f'));
        assert_eq!(state.caret, 1);
        state.handle(key(KeyCode::End));
        assert_eq!(state.caret, 3);
        state.handle(ctrl('b'));
        assert_eq!(state.caret, 2);
    }

    #[test]
    fn empty_query_lists_everything_in_order_without_highlights() {
        let repos = repos(&["github.com/a/x", "github.com/a/y", "gitlab.com/b/z"]);
        let state = State::new(&repos, "");
        let rels: Vec<&str> = state
            .hits
            .iter()
            .map(|h| repos[h.repo_index].rel_path.as_str())
            .collect();
        assert_eq!(rels, ["github.com/a/x", "github.com/a/y", "gitlab.com/b/z"]);
        assert!(state.hits.iter().all(|h| h.matched_graphemes.is_empty()));
    }

    #[test]
    fn lowercase_query_matches_uppercase_name() {
        let repos = repos(&["github.com/a/Kura", "github.com/b/other"]);
        let state = State::new(&repos, "kura");
        assert_eq!(state.hits.len(), 1);
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/a/Kura");
    }

    #[test]
    fn uppercase_in_query_makes_it_case_sensitive() {
        let repos = repos(&["github.com/a/kura", "github.com/b/Kura"]);
        let state = State::new(&repos, "Kura");
        assert_eq!(state.hits.len(), 1);
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/b/Kura");
    }

    #[test]
    fn contiguous_match_ranks_above_scattered_match() {
        // If the better match came first alphabetically, the test would pass
        // even without score-based ranking.
        let repos = repos(&["github.com/a/k-u-r-a", "github.com/b/kura"]);
        let state = State::new(&repos, "kura");
        assert_eq!(state.hits.len(), 2);
        assert_eq!(state.selected_repo().unwrap().rel_path, "github.com/b/kura");
    }

    #[test]
    fn equal_scores_keep_the_sorted_order() {
        let repos = repos(&["github.com/a/kura", "github.com/c/kura"]);
        let state = State::new(&repos, "kura");
        let rels: Vec<&str> = state
            .hits
            .iter()
            .map(|h| repos[h.repo_index].rel_path.as_str())
            .collect();
        assert_eq!(rels, ["github.com/a/kura", "github.com/c/kura"]);
    }

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;

    const PROMPT_ROW: u16 = 0;
    const FIRST_ROW: u16 = 1;
    const SECOND_ROW: u16 = 2;

    fn width(s: &str) -> u16 {
        s.width() as u16
    }

    fn column_after(prefix: &str) -> u16 {
        width("❯ ") + width(prefix)
    }

    fn draw(state: &mut State, width: u16, height: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| state.render(frame)).unwrap();
        terminal
    }

    /// Wide glyphs leave trailing continuation cells in ratatui's buffer, so
    /// stepping by 1 column would include extra placeholder cells.
    fn row_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        let mut x = 0;
        while x < buf.area.width {
            let symbol = buf[(x, y)].symbol();
            text.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        text
    }

    #[test]
    fn renders_prompt_with_query_and_counter() {
        let repos = repos(&["github.com/a/apple", "github.com/a/kura"]);
        let mut state = State::new(&repos, "ku");
        let terminal = draw(&mut state, 40, 4);
        let prompt = row_text(&terminal, PROMPT_ROW);
        assert!(prompt.starts_with("> ku"), "{prompt:?}");
        assert!(prompt.trim_end().ends_with("1/2"), "{prompt:?}");
    }

    #[test]
    fn renders_marker_on_the_selected_row_only() {
        let repos = repos(&["github.com/a/x", "github.com/a/y"]);
        let mut state = State::new(&repos, "");
        let terminal = draw(&mut state, 40, 4);
        assert!(row_text(&terminal, FIRST_ROW).starts_with("❯ github.com/a/x"));
        assert!(row_text(&terminal, SECOND_ROW).starts_with("  github.com/a/y"));

        state.handle(key(KeyCode::Down));
        let terminal = draw(&mut state, 40, 4);
        assert!(row_text(&terminal, FIRST_ROW).starts_with("  github.com/a/x"));
        assert!(row_text(&terminal, SECOND_ROW).starts_with("❯ github.com/a/y"));
    }

    #[test]
    fn dims_host_and_owner_and_highlights_matches() {
        let repos = repos(&["github.com/a/apple", "github.com/a/kura"]);
        let mut state = State::new(&repos, "kura");
        let terminal = draw(&mut state, 40, 4);
        let buf = terminal.backend().buffer();
        let host = column_after("");
        let name = column_after("github.com/a/");
        let last = column_after("github.com/a/kur");
        assert_eq!(buf[(host, FIRST_ROW)].symbol(), "g");
        assert_eq!(buf[(host, FIRST_ROW)].fg, Color::DarkGray);
        assert_eq!(buf[(name, FIRST_ROW)].symbol(), "k");
        assert_eq!(buf[(name, FIRST_ROW)].fg, Color::Green);
        assert_eq!(buf[(last, FIRST_ROW)].symbol(), "a");
        assert_eq!(buf[(last, FIRST_ROW)].fg, Color::Green);
    }

    #[test]
    fn unmatched_name_keeps_the_default_color() {
        let repos = repos(&["github.com/a/x"]);
        let mut state = State::new(&repos, "");
        let terminal = draw(&mut state, 40, 4);
        let buf = terminal.backend().buffer();
        let host = column_after("");
        let name = column_after("github.com/a/");
        assert_eq!(buf[(host, FIRST_ROW)].fg, Color::DarkGray);
        assert_eq!(buf[(name, FIRST_ROW)].symbol(), "x");
        assert_eq!(buf[(name, FIRST_ROW)].fg, Color::Reset);
    }

    #[test]
    fn selected_row_is_bold_on_a_dark_background() {
        let repos = repos(&["github.com/a/x", "github.com/a/y"]);
        let mut state = State::new(&repos, "");
        let terminal = draw(&mut state, 40, 4);
        let buf = terminal.backend().buffer();
        let name = column_after("github.com/a/");
        assert_eq!(buf[(name, FIRST_ROW)].bg, Color::Indexed(236));
        assert!(buf[(name, FIRST_ROW)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(name, SECOND_ROW)].bg, Color::Reset);
        assert!(!buf[(name, SECOND_ROW)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn cursor_sits_after_the_query_in_display_columns() {
        let repos = repos(&["github.com/a/b"]);
        let mut state = State::new(&repos, "");
        type_str(&mut state, "日a");
        let mut terminal = draw(&mut state, 40, 4);
        terminal
            .backend_mut()
            .assert_cursor_position((width("> ") + width("日a"), PROMPT_ROW));
    }

    #[test]
    fn list_scrolls_to_keep_the_cursor_visible() {
        let names: Vec<String> = (0..10).map(|i| format!("github.com/a/r{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let repos = repos(&refs);
        let mut state = State::new(&repos, "");
        let list_rows = 2;
        let height = FIRST_ROW + list_rows;
        for _ in 0..=list_rows {
            state.handle(key(KeyCode::Down));
        }
        let terminal = draw(&mut state, 40, height);
        assert!(row_text(&terminal, FIRST_ROW).starts_with("  github.com/a/r2"));
        assert!(row_text(&terminal, SECOND_ROW).starts_with("❯ github.com/a/r3"));

        for _ in 0..=list_rows {
            state.handle(key(KeyCode::Up));
        }
        let terminal = draw(&mut state, 40, height);
        assert!(row_text(&terminal, FIRST_ROW).starts_with("❯ github.com/a/r0"));
        assert!(row_text(&terminal, SECOND_ROW).starts_with("  github.com/a/r1"));
    }

    #[test]
    fn wide_names_render_and_highlight_by_grapheme() {
        let repos = repos(&["github.com/a/日本語メモ"]);
        let mut state = State::new(&repos, "本");
        let terminal = draw(&mut state, 40, 4);
        let row = row_text(&terminal, FIRST_ROW);
        assert!(row.starts_with("❯ github.com/a/日本語メモ"), "{row:?}");
        let buf = terminal.backend().buffer();
        let nichi = column_after("github.com/a/");
        let hon = column_after("github.com/a/日");
        assert_eq!(buf[(hon, FIRST_ROW)].symbol(), "本");
        assert_eq!(buf[(hon, FIRST_ROW)].fg, Color::Green);
        assert_ne!(buf[(nichi, FIRST_ROW)].fg, Color::Green);
    }
}
