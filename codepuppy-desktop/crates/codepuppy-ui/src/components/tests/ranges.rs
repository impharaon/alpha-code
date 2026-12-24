//! Numbers between two bounds: the slider and the stepper.

use super::*;

fn slider(value: i32) -> Slider {
    Slider::new("test/slider", text("字号"), value, 10..=20).unit(text("px"))
}

fn stepper(value: i32) -> NumberStepper {
    NumberStepper::new("test/stepper", text("并行数"), value, 1..=40)
}

fn type_in(rt: &mut Runtime<Window>, digits: &str) {
    digits.chars().for_each(|digit| press_key(rt, Key::Text(digit.to_string())));
}

#[test]
fn a_slider_moves_with_the_keys_by_its_step() {
    let mut rt = window(nodes![slider(14)]);
    let said = read(&rt, "test/slider");
    assert_eq!((said.role(), said.label(), said.value()), (A11yRole::Slider, Some("字号"), Some("14 px")));
    assert_eq!(said.numeric_value(), Some(14.0));
    assert_eq!((said.min_numeric_value(), said.max_numeric_value()), (Some(10.0), Some(20.0)));
    focus(&mut rt, "test/slider");
    for key in [Key::Right, Key::Up, Key::Left, Key::Down, Key::Home, Key::End] {
        press_key(&mut rt, key);
    }
    // The page still has 14: each key starts there. The index is the distance from 10.
    let expected = [5, 5, 3, 3, 0, 10].map(|above| choose("test/slider", above));
    assert_eq!(sent(&mut rt), expected);

    show(&mut rt, nodes![slider(20).by(5)]);
    focus(&mut rt, "test/slider");
    press_key(&mut rt, Key::Right);
    assert_eq!(sent(&mut rt), [], "it is at the end");
    press_key(&mut rt, Key::Left);
    assert_eq!(sent(&mut rt), [choose("test/slider", 5)]);
}

#[test]
fn a_drag_shows_every_number_and_gives_the_page_the_last() {
    let mut rt = window(nodes![slider(10)]);
    let [left, top, width, height] = element(&rt, "test/slider").rect;
    let y = top + height / 2.0;
    let at = |share: f32| left + 8.0 + (width - 16.0) * share;
    rt.pointer_move(at(0.0), y);
    rt.pointer_down(at(0.0), y);
    for share in [0.2, 0.5, 0.8] {
        rt.pointer_move(at(share), y);
        settle(&mut rt);
    }
    assert_eq!(read(&rt, "test/slider").value(), Some("18 px"), "while it is held");
    assert_eq!(sent(&mut rt), [], "the page does not hear of it yet");
    rt.pointer_up(at(0.8), y);
    settle(&mut rt);
    assert_eq!(sent(&mut rt), [choose("test/slider", 8)]);
    assert_eq!(read(&rt, "test/slider").value(), Some("10 px"), "the page did not take it");
    show(&mut rt, nodes![slider(18).enabled(false)]);
    press_point(&mut rt, at(0.2), y);
    assert_eq!(sent(&mut rt), []);
    assert!(read(&rt, "test/slider").is_disabled());
}

#[test]
fn a_stepper_goes_up_and_down_and_stops_at_its_ends() {
    let mut rt = window(nodes![stepper(4).by(3)]);
    let names = ["less", "more"].map(|part| read(&rt, &format!("test/stepper:{part}")).label().map(str::to_owned));
    assert_eq!(names, [Some(text("减少 并行数")), Some(text("增加 并行数"))]);
    press_at(&mut rt, "test/stepper:less");
    press_at(&mut rt, "test/stepper:more");
    focus(&mut rt, "test/stepper");
    press_key(&mut rt, Key::Up);
    press_key(&mut rt, Key::Down);
    assert_eq!(sent(&mut rt), [0, 6, 6, 0].map(|above| choose("test/stepper", above)));
    let said = read(&rt, "test/stepper");
    assert_eq!((said.role(), said.label(), said.numeric_value()), (A11yRole::SpinButton, Some("并行数"), Some(4.0)));

    show(&mut rt, nodes![stepper(1)]);
    assert!(read(&rt, "test/stepper:less").is_disabled() && !read(&rt, "test/stepper:more").is_disabled());
    show(&mut rt, nodes![stepper(40)]);
    assert!(read(&rt, "test/stepper:more").is_disabled());
    show(&mut rt, nodes![stepper(4).enabled(false)]);
    assert_eq!(stops(&mut rt), Vec::<String>::new());
}

#[test]
fn a_number_is_typed_into_a_stepper() {
    let mut rt = window(nodes![stepper(4), Button::new("test/after", text("好"))]);
    let digits = |rt: &Runtime<Window>| {
        let shown = rt.elements().into_iter().filter_map(|info| info.text).collect::<Vec<_>>();
        shown.into_iter().find(|text| text.chars().all(|digit| digit.is_ascii_digit())).unwrap_or_default()
    };
    focus(&mut rt, "test/stepper");
    type_in(&mut rt, "12");
    assert_eq!((digits(&rt), sent(&mut rt)), (text("12"), vec![]), "it takes the place of the old one");
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [choose("test/stepper", 11)]);

    type_in(&mut rt, "9x9");
    press_key(&mut rt, Key::Backspace);
    assert_eq!(digits(&rt), "9", "only digits are taken");
    press_key(&mut rt, Key::Escape);
    assert_eq!((digits(&rt), sent(&mut rt)), (text("4"), vec![]), "Escape drops it");

    type_in(&mut rt, "99");
    press_key(&mut rt, Key::Tab);
    assert_eq!(sent(&mut rt), [choose("test/stepper", 39)], "leaving gives the nearest one that is allowed");
    focus(&mut rt, "test/stepper");
    press_key(&mut rt, Key::Backspace);
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [], "nothing typed is no number");
    type_in(&mut rt, "4");
    press_key(&mut rt, Key::Enter);
    assert_eq!(sent(&mut rt), [], "the number it has already");
}
