//! What a tool gave, as its step shows it.

use codepuppy_contracts::session::{
    AnsweredQuestion, ChangedRow, Excerpt, FileFate, FoundLine, FoundPage, GivenFrom, LineChange, StepFile, StepResult,
};

use crate::tool_display::REDACTED;
use crate::tool_result::{
    answered, changed, error, files_changed, files_found, files_given, files_of_task, lines_found, pages_found,
    said_of_failure, written, wrote,
};

fn output(text: &str) -> Excerpt<str> {
    let StepResult::Wrote { text, .. } = wrote(text, None) else { panic!() };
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

/// A question is read to its end, and no key the user typed as an answer is kept.
#[test]
fn an_answered_question_keeps_what_was_chosen_and_no_secret() {
    let long = "说明 ".repeat(300);
    let asked = [(&*long, vec!["是", "否"], vec!["否"]), ("用哪个钥匙？", Vec::new(), vec!["token=hunter2"])];
    let StepResult::Answers(all) = answered(asked) else { panic!() };
    let first = AnsweredQuestion {
        question: long.trim().to_owned(),
        options: vec![(String::from("是"), false), (String::from("否"), true)],
        own: Vec::new(),
    };
    let second = AnsweredQuestion {
        question: String::from("用哪个钥匙？"),
        options: Vec::new(),
        own: vec![format!("token={REDACTED}")],
    };
    assert_eq!(*all, [first, second]);
    assert_eq!(all[0].answers().collect::<Vec<_>>(), ["否"]);
}

fn line(change: LineChange, number: u32, text: &str) -> ChangedRow {
    let (old, new) = match change {
        LineChange::Same => (Some(number), Some(number)),
        LineChange::Added => (None, Some(number)),
        LineChange::Removed => (Some(number), None),
    };
    ChangedRow::Line { change, old, new, text: text.into() }
}

#[test]
fn a_change_is_shown_line_by_line_without_a_secret() {
    use LineChange::{Added, Removed, Same};
    let rows = || {
        vec![
            line(Same, 1, "const url = base"),
            line(Removed, 2, "token = \"abc123\""),
            line(Added, 2, "-----BEGIN PRIVATE KEY-----"),
            line(Added, 3, "MIIEvQIBADAN"),
            line(Added, 4, "-----END PRIVATE KEY-----"),
            ChangedRow::Gap,
            line(Same, 9, "\tdone()\r"),
        ]
    };
    let StepResult::Changed { rows: Some(shown), added, removed } = changed(&["@@"], (3, 1), rows) else { panic!() };
    let expected = [
        line(Same, 1, "const url = base"),
        line(Removed, 2, &format!("token = \"{REDACTED}\"")),
        line(Added, 2, REDACTED),
        line(Added, 3, REDACTED),
        line(Added, 4, REDACTED),
        ChangedRow::Gap,
        line(Same, 9, "\tdone()"),
    ];
    assert_eq!((&*shown.all, shown.first, added, removed), (&expected[..], 7, 3, 1));

    let many = || (1..=300).map(|number| line(Added, number, "x")).collect();
    let StepResult::Changed { rows: Some(shown), .. } = changed(&["@@"], (300, 0), many) else { panic!() };
    assert_eq!((shown.first().len(), shown.all.len()), (160, 300));
    // `DIFF_PATCH_MAX_CHARS` and `DIFF_PATCH_MAX_LINES` of the released client.
    for long in ["+\n".repeat(4_001), "x".repeat(200_001)] {
        let result = changed(&[&long], (4_001, 0), || panic!("it is not taken apart"));
        assert_eq!(result, StepResult::Changed { rows: None, added: 4_001, removed: 0 });
    }
}

#[test]
fn a_file_that_was_written_shows_where_it_is_how_it_begins_and_how_long_it_is() {
    let StepResult::Written { path, text, lines } = written("/Users/ann/work/.env", "A=1\nAPI_KEY=abc\nB=2\n") else {
        panic!()
    };
    assert_eq!((path.as_str(), lines), ("~/work/.env", 3));
    assert_eq!(
        (text.first(), &*text.all),
        (&*format!("A=1\nAPI_KEY={REDACTED}"), &*format!("A=1\nAPI_KEY={REDACTED}\nB=2"))
    );

    let files = [("C:\\Users\\ann\\a.ts", FileFate::Added, 3, 0), ("src/b.ts", FileFate::Deleted, 0, 9)];
    let StepResult::Files(shown) = files_changed(files) else { panic!() };
    let file = |path: &str, fate| StepFile { path: path.to_owned(), fate: Some(fate) };
    let expected = [file("~/a.ts", (FileFate::Added, 3, 0)), file("src/b.ts", (FileFate::Deleted, 0, 9))];
    assert_eq!(&*shown.all, expected);
}

#[test]
fn files_and_lines_that_were_found_show_the_first_of_them_and_where_the_word_stands() {
    let paths: Vec<String> = (0..600).map(|number| format!("/home/ann/work/{number}.ts")).collect();
    let found = |count: usize, is_short| {
        let StepResult::Files(files) = files_found(paths[..count].iter().map(String::as_str), is_short) else {
            panic!()
        };
        (files.first().len(), files.all.len(), files.is_cut)
    };
    assert_eq!([found(3, false), found(60, true), found(600, false)], [(3, 3, false), (50, 60, true), (50, 500, true)]);
    let StepResult::Files(one) = files_found(["/home/ann/work/a.ts"], false) else { panic!() };
    assert_eq!(&*one.all, [StepFile { path: String::from("~/work/a.ts"), fate: None }]);

    let line = |text: &str, hits| FoundLine::Line { number: 7, text: text.into(), hits };
    let rows = [FoundLine::File(String::from("/Users/ann/a.ts")), line("a.b(a.b) token=abc123", Vec::new())];
    let StepResult::Lines(lines) = lines_found(rows, "a.b", false) else { panic!() };
    let shown = line(&format!("a.b(a.b) token={REDACTED}"), vec![0..3, 4..7]);
    assert_eq!(&*lines.all, [FoundLine::File(String::from("~/a.ts")), shown]);
    let StepResult::Lines(lines) = lines_found([line("aXb", Vec::new())], "a.b", true) else { panic!() };
    assert_eq!((&*lines.all, lines.is_cut), (&[line("aXb", Vec::new())][..], true), "the pattern is not run");
}

#[test]
fn a_page_that_was_found_opens_where_it_is_and_shows_no_query() {
    let found = [
        ("https://www.example.com/item?id=1#top", Some("  A title\nof two lines ")),
        ("https://www.example.com/item?id=1#top", Some("again")),
        ("https://ann:pw@host.dev/", None),
        ("https://api.dev/v1?api_key=abcdef", Some("https://api.dev/v1")),
        ("javascript:alert(1)", Some("no page")),
        ("file:///etc/passwd", None),
    ];
    let StepResult::Pages(pages) = pages_found(found) else { panic!() };
    let page = |url: &str, title: Option<&str>, address: &str, host: &str| FoundPage {
        url: url.to_owned(),
        title: title.map(str::to_owned),
        address: address.to_owned(),
        host: host.to_owned(),
    };
    let expected = [
        page(
            "https://www.example.com/item?id=1#top",
            Some("A title of two lines"),
            "https://www.example.com/item",
            "example.com",
        ),
        page("https://host.dev/", None, "https://host.dev", "host.dev"),
        page("https://api.dev/v1", None, "https://api.dev/v1", "api.dev"),
    ];
    assert_eq!(&*pages.all, expected);
    let many: Vec<String> = (0..12).map(|number| format!("https://example.com/{number}")).collect();
    let StepResult::Pages(pages) = pages_found(many.iter().map(|url| (url.as_str(), None))) else { panic!() };
    assert_eq!((pages.first().len(), pages.all.len()), (8, 12));
}

/// The bounds of the released client (`TOOL_ATTACHMENTS_MAX`, `TOOL_ATTACHMENTS_SCAN_MAX`, `ARTIFACT_LINKS_MAX`).
#[test]
fn a_file_a_call_gave_is_known_by_its_name_and_by_who_has_it() {
    let given = |result: Option<StepResult>| {
        let Some(StepResult::Given(files)) = result else { panic!("{result:?}") };
        files.iter().map(|file| (file.index, file.name.clone(), file.from.clone())).collect::<Vec<_>>()
    };
    let call = |mime: &str| GivenFrom::Call { mime: mime.to_owned() };
    let files = [
        (1, "image/png", Some("/Users/ann/secret plan/chart.png")),
        (2, "", Some("nothing.bin")),
        (4, "application/pdf", None),
        (5, "image/jpeg", Some("token=hunter2")),
    ];
    let expected = [
        (1, String::from("chart.png"), call("image/png")),
        (4, String::from("application/pdf"), call("application/pdf")),
        (5, format!("token={REDACTED}"), call("image/jpeg")),
    ];
    assert_eq!(given(files_given(files)), expected);
    assert_eq!(given(files_given((0..60).map(|index| (index, "image/png", Some("a.png"))))).len(), 6);
    let late = (0..60).map(|index| (index, if index < 50 { "" } else { "image/png" }, None));
    assert_eq!(files_given(late), None, "so many are not even looked at");

    let task = |id: Option<&str>| GivenFrom::Task { run: String::from("job_1"), id: id.map(str::to_owned) };
    let files = [(Some("art_a"), "out/report.md"), (Some("art_b"), " "), (None, "chart.png")];
    let expected = [(0, String::from("report.md"), task(Some("art_a"))), (2, String::from("chart.png"), task(None))];
    assert_eq!(given(files_of_task("job_1", files)), expected);
    assert_eq!(given(files_of_task("job_1", (0..20).map(|_| (None, "a.md")))).len(), 12);
    assert_eq!((files_of_task("job_1", []), files_of_task("", files)), (None, None));
}

/// What failed is told by a service or by the engine. It may repeat a key, and where a file is here helps nobody.
#[test]
fn what_is_said_of_a_failure_names_no_secret_and_no_place_of_this_computer() {
    let said = "Incorrect API key: sk-proj-0123456789.\nENOENT: open '/Users/ann/work/a b.txt' (see ~/x.log, C:\\a\\b)";
    let shown = "Incorrect API key: sk-[REDACTED].\nENOENT: open '[REDACTED] b.txt' (see [REDACTED], [REDACTED])";
    assert_eq!(said_of_failure(said), shown);
    // An address and a path of the service are no places here.
    let kept = "POST https://api.example.com/v1/users/tmp failed at /v1/chat and 3/4";
    assert_eq!(said_of_failure(kept), kept);
    assert_eq!(said_of_failure(&"字".repeat(5_000)).chars().count(), 4_000);
}
