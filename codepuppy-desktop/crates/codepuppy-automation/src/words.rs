//! A schedule in plain words. 「每天早上 9 点，检查 TODO」 comes at nine every day, and what is left of the
//! sentence is what to do.
//!
//! These are the phrases of the released client, in Chinese and English, known by heart: whatever is not
//! among them has no schedule, and nobody guesses one. A day without a time is nine o'clock.

use std::ops::Range;

use crate::schedule::ScheduleSpec;

/// What a sentence says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    /// When; `None` when it says that in no phrase known here.
    pub schedule: Option<ScheduleSpec>,
    /// What to do: the sentence without the words for the time.
    pub prompt: String,
    pub time: SaidTime,
}

/// What a sentence says of the time of the day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaidTime {
    Nothing,
    Known,
    /// There is no such time. The schedule has nine o'clock for it, and the user has to choose another.
    Impossible(String),
}

/// Nine o'clock.
const DEFAULT_TIME: (u32, u32) = (9, 0);
/// The longest interval, in minutes: a week.
const LONGEST: u32 = 7 * 24 * 60;
const DAYS: [&str; 8] = ["日", "一", "二", "三", "四", "五", "六", "天"];
const WEEKS: [&str; 3] = ["周", "星期", "礼拜"];
const EVERY_WEEK: [&str; 6] = ["每周", "每星期", "每礼拜", "每个周", "每个星期", "每个礼拜"];
/// The days in English, from Sunday. A longer name stands before the shorter one it begins with.
const ENGLISH_DAYS: [(&str, usize); 17] = [
    ("sunday", 0),
    ("sun", 0),
    ("monday", 1),
    ("mon", 1),
    ("tuesday", 2),
    ("tues", 2),
    ("tue", 2),
    ("wednesday", 3),
    ("wed", 3),
    ("thursday", 4),
    ("thurs", 4),
    ("thur", 4),
    ("thu", 4),
    ("friday", 5),
    ("fri", 5),
    ("saturday", 6),
    ("sat", 6),
];
const PARTS_OF_DAY: [&str; 10] = ["上午", "早上", "早晨", "清晨", "凌晨", "中午", "下午", "傍晚", "晚上", "夜里"];

/// Reads when `sentence` says something is to be done, and what.
pub fn read_schedule(sentence: &str) -> Said {
    let text = sentence.trim();
    let nothing = |time| Said { schedule: None, prompt: text.to_owned(), time };
    if let Some((minutes, at)) = interval(text) {
        return match minutes {
            1..=LONGEST => Said {
                schedule: Some(ScheduleSpec::Interval { every_minutes: minutes }),
                prompt: without(text, &[at]),
                time: SaidTime::Nothing,
            },
            _ => nothing(SaidTime::Nothing),
        };
    }
    let days = days(text);
    let evening = days.as_ref().is_some_and(|(_, at)| text.get(at.clone()) == Some("每晚"));
    let time = Time::of(text, days.as_ref().map(|(_, at)| at.end));
    let of_day = time.as_ref().and_then(|time| time.of_day(evening));
    let said = match &time {
        None => SaidTime::Nothing,
        Some(_) if of_day.is_some() => SaidTime::Known,
        Some(time) => SaidTime::Impossible(text.get(time.at.clone()).unwrap_or_default().to_owned()),
    };
    // A time alone says no day.
    let Some((days, at)) = days else { return nothing(said) };
    let (hour, minute) = of_day.unwrap_or(DEFAULT_TIME);
    let phrases: Vec<_> = [Some(at), time.map(|time| time.at)].into_iter().flatten().collect();
    Said {
        schedule: ScheduleSpec::cron(&format!("{minute} {hour} {days}")).ok(),
        prompt: without(text, &phrases),
        time: said,
    }
}

/// `text` without `phrases` and without what separated them from the rest. A sentence of nothing else stays
/// as it is.
fn without(text: &str, phrases: &[Range<usize>]) -> String {
    let mut phrases = phrases.to_vec();
    phrases.sort_by_key(|phrase| phrase.start);
    let ends = std::iter::once(0).chain(phrases.iter().map(|phrase| phrase.end));
    let starts = phrases.iter().map(|phrase| phrase.start).chain([text.len()]);
    let rest: Vec<&str> = ends.zip(starts).filter_map(|(from, to)| text.get(from..to)).collect();
    let separates = |character: char| character.is_whitespace() || ",，。.;；、:：-—".contains(character);
    let rest = rest.join(" ").trim_matches(separates).to_owned();
    if rest.is_empty() { text.to_owned() } else { rest }
}

/// A place in a sentence.
#[derive(Clone, Copy)]
struct Place<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Place<'a> {
    fn rest(self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn past(self, bytes: usize) -> Self {
        Self { at: self.at + bytes, ..self }
    }

    fn next(self) -> Option<char> {
        self.rest().chars().next()
    }

    fn before(self) -> Option<char> {
        self.text.get(..self.at)?.chars().next_back()
    }

    /// Past the first of `words` that stands here, in capitals or not, and which one that is.
    fn word(self, words: &[&str]) -> Option<(usize, Self)> {
        let stands = |word: &&str| self.rest().get(..word.len()).is_some_and(|here| here.eq_ignore_ascii_case(word));
        words.iter().enumerate().find(|(_, word)| stands(word)).map(|(index, word)| (index, self.past(word.len())))
    }

    /// The same, or here when none of them does.
    fn maybe(self, words: &[&str]) -> Self {
        self.word(words).map_or(self, |(_, after)| after)
    }

    fn spaces(self) -> Self {
        self.past(self.rest().len() - self.rest().trim_start().len())
    }

    /// Past white space, of which there has to be some.
    fn space(self) -> Option<Self> {
        Some(self.spaces()).filter(|after| after.at > self.at)
    }

    /// A number in digits.
    fn digits(self) -> Option<(u32, Self)> {
        let rest = self.rest();
        let length = rest.find(|character: char| !character.is_ascii_digit()).unwrap_or(rest.len());
        Some((rest.get(..length)?.parse().ok()?, self.past(length)))
    }

    /// A number in digits or, below a hundred, in Chinese.
    fn number(self) -> Option<(u32, Self)> {
        self.digits().or_else(|| {
            let numeral = |place: Self| {
                let value = "零一二三四五六七八九".chars().position(|numeral| Some(numeral) == place.next());
                let value = value.or_else(|| (place.next() == Some('两')).then_some(2))?;
                Some((u32::try_from(value).ok()?, place.past("零".len())))
            };
            let first = numeral(self);
            let (tens, after) = first.unwrap_or((1, self));
            match after.word(&["十"]) {
                Some((_, after)) => {
                    Some(numeral(after).map_or((tens * 10, after), |(ones, end)| (tens * 10 + ones, end)))
                }
                None => first,
            }
        })
    }

    /// Whether no English word goes on across this place.
    fn is_edge(self) -> bool {
        let letter = |character: Option<char>| character.is_some_and(|character| character.is_ascii_alphanumeric());
        !(letter(self.before()) && letter(self.next()))
    }

    /// Whether a day of the week ends here that was named by its numeral alone.
    fn ends_day(self) -> bool {
        self.word(&PARTS_OF_DAY).is_some()
            || self.word(&["和", "及", "与", "到", "至"]).is_some()
            || self.next().is_none_or(|next| next.is_ascii() || next.is_whitespace() || "，、；：。".contains(next))
    }

    /// Past an English word of `words`.
    fn english(self, words: &[&str]) -> Option<(usize, Self)> {
        self.word(words).filter(|(_, after)| self.is_edge() && after.is_edge())
    }
}

/// What `reads` finds first in `text`, and where.
fn find<'a, T>(text: &'a str, reads: impl Fn(Place<'a>) -> Option<(T, Place<'a>)>) -> Option<(T, Range<usize>)> {
    text.char_indices().find_map(|(at, _)| reads(Place { text, at }).map(|(found, after)| (found, at..after.at)))
}

/// `every so many minutes`, in minutes.
fn interval(text: &str) -> Option<(u32, Range<usize>)> {
    find(text, |place| {
        let (_, after) = place.word(&["每"])?;
        if let Some((which, after)) = after.word(&["半小时", "半个小时", "小时", "个小时"]) {
            return Some((if which < 2 { 30 } else { 60 }, after));
        }
        let (number, after) = after.spaces().number()?;
        let (unit, after) = after.spaces().word(&["分钟", "小时", "个小时"])?;
        Some((number.saturating_mul(if unit == 0 { 1 } else { 60 }), after))
    })
    .or_else(|| {
        find(text, |place| {
            if let Some((_, after)) = place.english(&["hourly"]) {
                return Some((60, after));
            }
            let (number, after) = place.english(&["every"])?.1.space()?.digits()?;
            let (unit, after) = after.spaces().word(&["minutes", "minute", "mins", "min", "hours", "hour"])?;
            after.is_edge().then_some((number.saturating_mul(if unit < 4 { 1 } else { 60 }), after))
        })
    })
}

/// The days a sentence names, as the last three fields of a cron expression.
fn days(text: &str) -> Option<(String, Range<usize>)> {
    let list = |days: Vec<usize>| {
        let mut days = days;
        days.sort_unstable();
        days.dedup();
        format!("* * {}", days.iter().map(ToString::to_string).collect::<Vec<_>>().join(","))
    };
    let named = |words: &'static [&'static str], days: &'static str| {
        move |text: &str| find(text, |place| Some((days.to_owned(), place.word(words)?.1)))
    };
    find(text, day_of_month)
        .or_else(|| find(text, |place| weekdays(place, &EVERY_WEEK)).map(|(days, at)| (list(days), at)))
        .or_else(|| find(text, english_weekdays).map(|(days, at)| (list(days), at)))
        .or_else(|| named(&["每个工作日", "每工作日", "工作日"], "* * 1-5")(text))
        .or_else(|| named(&["每个周末", "每周末", "周末"], "* * 0,6")(text))
        .or_else(|| find(text, |place| Some((String::from("* * 1-5"), place.english(&["weekdays", "weekday"])?.1))))
        .or_else(|| find(text, |place| Some((String::from("* * 0,6"), place.english(&["weekends", "weekend"])?.1))))
        .or_else(|| named(&["每天", "每日", "每早", "每晚"], "* * *")(text))
        .or_else(|| {
            let daily = ["every day", "everyday", "daily"];
            find(text, |place| Some((String::from("* * *"), place.english(&daily)?.1)))
        })
        .or_else(|| find(text, plain_weekdays).map(|(days, at)| (list(days), at)))
}

/// `周一 9 点` is every week where no other day is named, but `上周一` is one that is gone.
fn plain_weekdays(place: Place<'_>) -> Option<(Vec<usize>, Place<'_>)> {
    let one_week = place.before().is_some_and(|before| "上下本这".contains(before));
    if one_week { None } else { weekdays(place, &WEEKS) }
}

/// `每月 1 号` and `monthly on the 1st`.
fn day_of_month(place: Place<'_>) -> Option<(String, Place<'_>)> {
    let chinese = || {
        let (day, after) = place.word(&["每月", "每个月"])?.1.spaces().number()?;
        Some((day, after.spaces().word(&["日", "号"])?.1))
    };
    let english = || {
        let on = place.english(&["monthly"])?.1.space()?.english(&["on"])?.1.space()?;
        let the = on.english(&["the"]).and_then(|(_, after)| after.space()).unwrap_or(on);
        let (day, after) = the.digits()?;
        Some((day, after.maybe(&["st", "nd", "rd", "th"]))).filter(|(_, after)| after.is_edge())
    };
    let (day, after) = chinese().or_else(english)?;
    (1..=31).contains(&day).then(|| (format!("{day} * *"), after))
}

/// A day of the week, and those that are listed behind it: `每周一、三、五`, `每周一和周四`, `周一到周五`.
fn weekdays<'a>(place: Place<'a>, begins: &[&str]) -> Option<(Vec<usize>, Place<'a>)> {
    let (day, mut after) = place.word(begins)?.1.word(&DAYS)?;
    let mut days = vec![day % 7];
    loop {
        let to = after.spaces().word(&["到", "至", "-", "~"]).map(|(_, after)| after.spaces());
        let and = || after.spaces().word(&["、", "，", ",", "/", "和", "及", "与"]).map(|(_, after)| after.spaces());
        let another = |from: Place<'a>| {
            let named = from.word(&WEEKS).and_then(|(_, after)| after.word(&DAYS));
            // 「日报」 and 「三件事」 are none.
            named.or_else(|| from.word(&DAYS).filter(|(_, after)| after.ends_day()))
        };
        let Some((day, end)) = to.or_else(and).and_then(another) else { return Some((days, after)) };
        if let (Some(_), Some(first)) = (to, days.last().copied()) {
            days.extend((1..7).map(|step| (first + step) % 7).take_while(|between| *between != day % 7));
        }
        days.push(day % 7);
        after = end;
    }
}

/// `every monday, wednesday and friday`.
fn english_weekdays(place: Place<'_>) -> Option<(Vec<usize>, Place<'_>)> {
    let names = ENGLISH_DAYS.map(|(name, _)| name);
    let named = |place: Place<'_>| {
        let (name, after) = place.word(&names)?;
        let after = after.maybe(&["s"]);
        after.is_edge().then(|| (ENGLISH_DAYS[name].1, after.at))
    };
    let every = place.english(&["every"])?.1.space()?;
    let (day, end) = named(every)?;
    let (mut days, mut after) = (vec![day], Place { at: end, ..place });
    loop {
        let from = after.spaces().maybe(&[","]).spaces();
        let from = from.english(&["and"]).and_then(|(_, after)| after.space()).unwrap_or(from);
        let Some((day, end)) = named(from) else { return Some((days, after)) };
        days.push(day);
        after = Place { at: end, ..place };
    }
}

/// A time of the day as a sentence says it.
struct Time {
    hour: u32,
    minute: u32,
    /// Which of [`PARTS_OF_DAY`] it is in, or half of the day in English.
    part: Option<&'static str>,
    at: Range<usize>,
}

impl Time {
    /// The first one in `text`, whose days end at `days`.
    fn of(text: &str, days: Option<usize>) -> Option<Self> {
        let directly = |place: Place<'_>| days.is_some_and(|days| text.get(days..place.at).is_some_and(blank));
        let found = find(text, |place| clock(place, directly(place)));
        found.map(|((hour, minute, part), at)| Self { hour, minute, part, at })
    }

    /// The hour and the minute of the day; `None` when there is no such time. An hour of a night, and of an
    /// `evening` that the days name, is one of the second half of the day.
    fn of_day(&self, evening: bool) -> Option<(u32, u32)> {
        let part = self.part.or(evening.then_some("晚上"));
        let hour = match (part, self.hour) {
            (Some("凌晨" | "夜里" | "晚上" | "am"), 12) => 0,
            (Some("夜里" | "晚上"), hour @ 5..=11) => hour + 12,
            (Some("下午" | "傍晚" | "pm"), hour @ 0..=11) => hour + 12,
            (Some("中午"), hour @ 0..=5) => hour + 12,
            (_, hour) => hour,
        };
        (hour < 24 && self.minute < 60).then_some((hour, self.minute))
    }
}

fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

type Clock = (u32, u32, Option<&'static str>);

/// What to do can begin with the word for a whole hour: 「10 点整理周报」.
const BEGIN_WITH_WHOLE: [&str; 7] = ["整理", "整合", "整改", "整顿", "整治", "整编", "整个"];

/// `早上 9 点半`, `9 点 15 分`, `18:30`, `at 8`, `at 8:30 pm`. `directly` behind the days an hour may be a
/// Chinese numeral too: 「学一点」 is no time.
fn clock(place: Place<'_>, directly: bool) -> Option<(Clock, Place<'_>)> {
    let at = place.english(&["at"]).and_then(|(_, after)| after.space());
    let part = place.word(&PARTS_OF_DAY);
    let from = at.or(part.map(|(_, after)| after.spaces())).unwrap_or(place);
    // Not from the middle of a number.
    if from.before().is_some_and(|before| before.is_ascii_digit()) {
        return None;
    }
    let (hour, after) = if directly || part.is_some() { from.number() } else { from.digits() }?;
    let part = part.map(|(part, _)| PARTS_OF_DAY[part]);
    if let Some((_, after)) = after.spaces().word(&["点", "时"]) {
        let is_word = |word: &&str| after.rest().starts_with(word);
        let after = if BEGIN_WITH_WHOLE.iter().any(is_word) { after } else { after.maybe(&["钟", "整"]) };
        let (minute, after) = minutes(after.spaces()).unwrap_or((0, after));
        return Some(((hour, minute, part), after));
    }
    let digits = |(_, colon): (usize, Place<'_>)| {
        let two = colon.digits().filter(|(_, after)| after.at == colon.at + 2);
        two.map(|(minute, after)| (minute, after.at))
    };
    let minute = after.word(&[":", "："]).and_then(digits);
    let after = Place { at: minute.map_or(after.at, |(_, end)| end), ..place };
    let half = after.spaces().word(&["am", "pm"]).filter(|(_, after)| after.is_edge());
    // `at 8`, but no `8` alone.
    if minute.is_none() && half.is_none() && (at.is_none() || !after.is_edge()) {
        return None;
    }
    let (part, after) = half.map_or((part, after), |(half, after)| (Some(["am", "pm"][half]), after));
    Some(((hour, minute.map_or(0, |(minute, _)| minute), part), after))
}

/// The minutes behind a full hour. One digit is some only with 「分」: 「9 点 3 个仓库」.
fn minutes(place: Place<'_>) -> Option<(u32, Place<'_>)> {
    if let Some((_, after)) = place.word(&["半"]) {
        return Some((30, after));
    }
    let (number, after) = place.number()?;
    if let Some((_, after)) = after.word(&["刻"]) {
        return Some((number.saturating_mul(15), after));
    }
    let written = place.text.get(place.at..after.at)?.chars().count();
    let end = after.spaces().word(&["分"]).map(|(_, after)| after);
    end.or((written > 1).then_some(after)).map(|after| (number, after))
}

const TASK_NAME_CHARS: usize = 24;
const MODEL_NAME_CHARS: usize = 32;
const MODEL_INSTRUCTION: &str = r#"你是一个定时任务解析器。把用户的一句话拆成 JSON(只输出 JSON,不要任何其它文字/代码块围栏):
{"name":"<8字内任务名>","schedule":{"kind":"cron","expr":"<5字段 cron(分 时 日 月 周)>"} 或 {"kind":"interval","everyMinutes":<数字,≥1>},"prompt":"<给执行 agent 的任务指令,保留用户意图,不含时间信息>"}
规则:能用 cron 表达就用 cron;模糊时间取合理值(如「饭点前」= 11:30);解析不出周期就输出 {"error":"<一句原因>"}。
用户输入:"#;

/// What a model parsed out of a user's natural-language schedule sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSaid {
    pub name: String,
    pub prompt: String,
    pub schedule: ScheduleSpec,
}

/// Builds the prompt asking a model to parse `sentence` into a structured schedule.
pub fn model_schedule_prompt(sentence: &str) -> String {
    format!("{MODEL_INSTRUCTION}{sentence}")
}

/// Parses a model's JSON answer into a validated [`ModelSaid`], ignoring surrounding prose or fences.
pub fn parse_model_schedule(answer: &str) -> Option<ModelSaid> {
    let block = answer.get(answer.find('{')?..=answer.rfind('}')?)?;
    let said: serde_json::Value = serde_json::from_str(block).ok()?;
    let line = |member: &str| Some(said.get(member)?.as_str()?.trim()).filter(|text| !text.is_empty());
    let schedule = said.get("schedule")?;
    let schedule = match schedule.get("kind")?.as_str()? {
        "cron" => ScheduleSpec::cron(schedule.get("expr")?.as_str()?.trim()).ok()?,
        "interval" => {
            let every_minutes = u32::try_from(schedule.get("everyMinutes")?.as_u64()?).ok()?;
            ScheduleSpec::Interval { every_minutes }
        }
        _ => return None,
    };
    schedule.validate().ok()?;
    let name = line("name")?.chars().take(MODEL_NAME_CHARS).collect();
    Some(ModelSaid { name, prompt: line("prompt")?.to_owned(), schedule })
}

/// Updates `(heard, plan)` when the user edits the natural-language sentence of a new task.
/// An impossible time is left open (`plan.clock = None`) so nobody chooses one for the user.
pub fn hear_schedule_sentence(
    previous_heard: &Option<(ScheduleSpec, Option<String>)>,
    current_plan: &crate::Plan,
    sentence: &str,
) -> (Option<(ScheduleSpec, Option<String>)>, crate::Plan) {
    let said = read_schedule(sentence);
    let impossible = match said.time {
        SaidTime::Impossible(words) => Some(words),
        SaidTime::Nothing | SaidTime::Known => None,
    };
    let heard = said.schedule.map(|schedule| (schedule, impossible));
    let mut plan = current_plan.clone();
    if let Some((schedule, impossible)) = heard.as_ref().filter(|_| &heard != previous_heard) {
        plan = crate::Plan::of(schedule);
        plan.clock = plan.clock.filter(|_| impossible.is_none());
    }
    (heard, plan)
}

/// Derives `(name, prompt)` for a new task from `sentence`, any matching `model_said`, offered `templates`,
/// and whether Chinese default naming applies.
pub fn derive_task_text(
    sentence: &str,
    model_said: Option<&ModelSaid>,
    templates: impl IntoIterator<Item = (String, String)>,
    zh_cn: bool,
) -> (String, String) {
    if let Some(ModelSaid { name, prompt, .. }) = model_said {
        return (name.clone(), prompt.clone());
    }
    let prompt = read_schedule(sentence).prompt;
    let template = templates.into_iter().find(|(_, text)| text == sentence).map(|(name, _)| name);
    let first: String = prompt.lines().next().unwrap_or_default().chars().take(TASK_NAME_CHARS).collect();
    let first = first.trim();
    let unnamed = || String::from(if zh_cn { "未命名任务" } else { "Untitled automation" });
    let name = template.unwrap_or_else(|| if first.is_empty() { unnamed() } else { first.to_owned() });
    (name, prompt)
}

#[cfg(test)]
mod tests;
