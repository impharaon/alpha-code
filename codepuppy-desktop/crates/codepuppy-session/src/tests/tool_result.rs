//! What a tool gave, as its step shows it.

use codepuppy_contracts::session::{Excerpt, StepResult};

use crate::tool_display::REDACTED;
use crate::tool_result::{error, wrote};

fn output(text: &str) -> Excerpt<str> {
    let StepResult::Wrote { text, .. } = wrote(text, None);
    text
}

#[test]
fn what_a_command_wrote_is_read_without_the_signs_of_a_terminal_and_without_a_secret() {
    let raw = "\u{1b}[1m\u{1b}[32m✓\u{1b}[0m 3 pass\r\n10%\r55%\r100%\n\u{1b}]0;title\u{7}\tindented\u{1b}(B\u{200B}\n\
               token=hunter2\nexport OPENAI_API_KEY=\"sk-proj-0123456789\"\n\n";
    let shown = output(raw);
    let expected = format!("✓ 3 pass\n100%\n\tindented\ntoken={REDACTED}\nexport OPENAI_API_KEY=\"{REDACTED}\"");
    assert_eq!((&*shown.all, shown.first(), shown.is_cut), (expected.as_str(), expected.as_str(), false));
    assert_eq!(wrote("a.txt", Some(1)), StepResult::Wrote { text: "a.txt".into(), exit: Some(1) });
    assert!(output("\n").is_empty());
}

/// The bounds of the released client (`TOOL_BODY_MAX_CHARS`, `TOOL_BODY_MAX_LINES`, `TOOL_SCAN_MAX_CHARS`).
#[test]
fn a_long_output_shows_its_beginning_and_keeps_the_rest_for_who_asks() {
    let lines: Vec<String> = (0..900).map(|number| format!("第 {number} 行")).collect();
    let shown = output(&lines.join("\n"));
    assert_eq!((shown.first(), &*shown.all), (&*lines[..400].join("\n"), &*lines.join("\n")));
    assert!(!shown.is_cut);

    let words = "四个字 ".repeat(20_000);
    let shown = output(&words);
    assert_eq!((shown.first().chars().count(), shown.is_cut), (16_000, true));
    assert!(shown.all.chars().count() > 63_000, "{}", shown.all.chars().count());

    // A secret at the place it is cut at is not there by half.
    let half = format!("{} Bearer {}", "a".repeat(63_970), "b9".repeat(500));
    let shown = output(&half);
    assert!(shown.is_cut && !shown.all.contains("b9"), "{}", &shown.all[63_900..]);
    let one_word = output(&"x".repeat(70_000));
    assert_eq!((one_word.all.len(), one_word.is_cut), (64_000 - 512, true));
}

#[test]
fn an_error_keeps_its_lines_and_loses_its_secrets() {
    let said = error("fatal: unable to access\n  https://ann:pw@host/x.git\n");
    assert_eq!(&*said.all, format!("fatal: unable to access\n  https://{REDACTED}@host/x.git"));
    let long = error(&"Error: no such file\n".repeat(400));
    assert_eq!((long.first().chars().count(), long.all.chars().count() > 7_000), (4_000, true));
}
