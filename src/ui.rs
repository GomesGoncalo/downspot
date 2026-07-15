//! Terminal presentation: colored status lines, headers, and progress styles.
//!
//! `console`'s `for_stderr`/`for_stdout` make styles no-op when the stream isn't
//! a terminal or `NO_COLOR` is set, so callers never branch on color themselves.

use std::fmt::Display;

use console::Style;
use indicatif::{MultiProgress, ProgressStyle};

/// Green `✓ …` status line for saved files.
pub fn ok(msg: impl Display) -> String {
    format!(
        "{} {}",
        Style::new().green().bold().for_stderr().apply_to("✓"),
        msg
    )
}

/// Dimmed `· …` status line for skips and soft notices.
pub fn skip(msg: impl Display) -> String {
    Style::new()
        .dim()
        .for_stderr()
        .apply_to(format!("· {msg}"))
        .to_string()
}

/// Red `✗ …` status line for failures and unavailable items.
pub fn fail(msg: impl Display) -> String {
    format!(
        "{} {}",
        Style::new().red().bold().for_stderr().apply_to("✗"),
        msg
    )
}

/// Dimmed inline tag, e.g. `[exists — will skip]` in dry-run output (stdout).
pub fn dim_tag(msg: impl Display) -> String {
    Style::new().dim().for_stdout().apply_to(msg).to_string()
}

/// Print a one-line "what matched" header, e.g. `Track: Name — Artist` or
/// `Album: Name — 12 tracks → <folder>`. `detail` is an optional trailing clause.
pub fn print_match(mp: &MultiProgress, kind: &str, name: &str, detail: Option<&str>) {
    let head = Style::new().cyan().bold().for_stderr().apply_to(kind);
    let line = match detail {
        Some(d) => format!("{head}: {name} — {d}"),
        None => format!("{head}: {name}"),
    };
    let _ = mp.println(line);
}

/// Style for the shared overall (tracks-completed) progress bar.
pub fn overall_style() -> ProgressStyle {
    ProgressStyle::with_template(
        "{prefix:>7} [{bar:30}] {pos}/{len} tracks · {elapsed_precise} / ETA {eta}",
    )
    .unwrap()
    .progress_chars("=> ")
}

/// Style for a per-track recording progress bar: `<label> [bar] NN% <title>`.
pub fn track_style() -> ProgressStyle {
    ProgressStyle::with_template("{prefix:>7} [{bar:30}] {percent:>3}% {msg}")
        .unwrap()
        .progress_chars("=> ")
}

/// Determinate encode bar; `marker` (e.g. `→mp3`) distinguishes it from the
/// recording bars it runs alongside.
pub fn encode_bar_style(marker: &str) -> ProgressStyle {
    ProgressStyle::with_template(&format!(
        "{{prefix:>7}} [{{bar:30}}] {{percent:>3}}% {marker} {{msg}}"
    ))
    .unwrap()
    .progress_chars("=> ")
}

/// Indeterminate encode spinner for formats whose output size isn't predictable.
pub fn encode_spinner_style(marker: &str) -> ProgressStyle {
    ProgressStyle::with_template(&format!(
        "{{prefix:>7}} {{spinner}} {marker} encoding {{msg}}"
    ))
    .unwrap()
}
