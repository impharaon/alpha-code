//! The times of a recording in an answer: what can be pressed, how it looks among the words, what is told.

use super::*;

const TIMES: &str = "test/times";
const WORDS: &str = "价格在 [12:30] 和 [1:02:03],见 [纪要](notes.md)。";

fn answer(words: &str, has_recording: bool) -> Vec<Node> {
    let answer = Markdown::new("test/links", words).among("test/answer", 1 << 32);
    nodes![if has_recording { answer.times(TIMES) } else { answer }]
}

fn links(rt: &Runtime<Window>) -> Vec<(String, Option<String>)> {
    let links = rt.elements().into_iter().filter(|info| info.role == "link");
    links.map(|info| (info.key.unwrap_or_default(), info.label)).collect()
}

#[test]
fn a_time_is_pressed_while_there_is_a_recording_and_a_word_without_one() {
    let mut rt = window(answer(WORDS, false));
    let words = |rt: &Runtime<Window>| element(rt, "test/answer:block0").text;
    let as_written = words(&rt);
    let before = links(&rt);
    assert_eq!(before, [(String::from("test/answer:link0"), Some(String::from("纪要")))]);
    let plain = element(&rt, "test/answer:block0").rect;

    // One is opened while the answer stands there.
    show(&mut rt, answer(WORDS, true));
    let time = |number: usize, second: usize| format!("test/answer:time{number}@{second}");
    let [first, second] = [(time(0, 750), "跳到 12:30"), (time(1, 3723), "跳到 1:02:03")];
    let named = |(key, label): &(String, &str)| (key.clone(), Some(label.to_string()));
    assert_eq!(links(&rt), [vec![named(&first), named(&second)], before].concat());
    assert_eq!(words(&rt), as_written, "what is read and copied stays as it was written");
    assert_eq!(element(&rt, "test/answer:block0").rect, plain, "and the line as high");
    let [_, _, width, height] = element(&rt, &first.0).rect;
    assert!((36.0..60.0).contains(&width) && (15.0..=24.0).contains(&height), "{width} and {height}");
    assert_eq!(stops(&mut rt), [&first.0, &second.0, "test/answer:link0"]);
    for key in [&*first.0, &second.0, "test/answer:link0"] {
        press_at(&mut rt, key);
    }
    let told = |listbox, index: usize| UiIntent::Choose { listbox, index: (1 << 32) + index };
    assert_eq!(rt.state.intents, [told(TIMES, 750), told(TIMES, 3723), told("test/links", 0)]);

    show(&mut rt, answer(WORDS, false));
    assert_eq!(links(&rt).len(), 1, "it is closed again");
}

#[test]
fn a_time_is_whole_in_the_narrowest_cell_of_a_table() {
    let cells = "| 时间 | 说了什么 |\n|-|-|\n| [00:05] | WORDS |\n".replace("WORDS", &"一句很长的话 ".repeat(40));
    let mut rt = window(answer(&cells, true));
    let key = "test/answer:time0@5";
    let [_, _, width, height] = element(&rt, key).rect;
    assert!(height <= 24.0 && width > 36.0, "in one line: {width} and {height}");
    press_at(&mut rt, key);
    assert_eq!(rt.state.intents.len(), 1);
}
