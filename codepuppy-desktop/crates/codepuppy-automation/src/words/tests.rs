//! The sentences are those of the released client (`packages/ui-mac/src/shared/automation-nl.test.ts`), and
//! those it read wrongly.

use super::*;

/// What `sentence` is read as: the cron expression or the minutes of the interval, and what to do.
fn read(sentence: &str) -> (Option<String>, String) {
    let said = read_schedule(sentence);
    let schedule = said.schedule.map(|schedule| match schedule {
        ScheduleSpec::Cron { expr } => expr.expression().to_owned(),
        ScheduleSpec::Interval { every_minutes } => every_minutes.to_string(),
        ScheduleSpec::OnceAt { .. } => unreachable!("no sentence names one day"),
    });
    (schedule, said.prompt)
}

fn check(sentences: &[(&str, &str, &str)]) {
    for (sentence, schedule, prompt) in sentences {
        assert_eq!(read(sentence), (Some((*schedule).to_owned()), (*prompt).to_owned()), "{sentence}");
    }
}

#[test]
fn a_day_and_a_time_are_a_schedule_and_the_rest_is_what_to_do() {
    check(&[
        ("每天早上 9 点,检查本项目未处理的 TODO 并生成清单", "0 9 * * *", "检查本项目未处理的 TODO 并生成清单"),
        ("每天 18:30 总结今日提交", "30 18 * * *", "总结今日提交"),
        ("每天下午 3 点半 汇总", "30 15 * * *", "汇总"),
        ("每晚 10 点 备份笔记", "0 22 * * *", "备份笔记"),
        ("每天 检查 CI 状态", "0 9 * * *", "检查 CI 状态"),
        ("工作日 9 点 站会准备", "0 9 * * 1-5", "站会准备"),
        ("周末 10 点 整理 issue", "0 10 * * 0,6", "整理 issue"),
        ("每周一 9 点 周报", "0 9 * * 1", "周报"),
        ("每周一和周四 9 点 同步", "0 9 * * 1,4", "同步"),
        ("每月 1 号 9 点 出月报", "0 9 1 * *", "出月报"),
        ("每个工作日 02:17，检查待处理事项", "17 2 * * 1-5", "检查待处理事项"),
        ("每天下午 3 点 15 分，整理当天记录", "15 15 * * *", "整理当天记录"),
        // The templates of the page.
        (
            "每个工作日早上 9 点，汇总昨天合并的拉取请求和还没关闭的议题",
            "0 9 * * 1-5",
            "汇总昨天合并的拉取请求和还没关闭的议题",
        ),
        ("每个周末上午 10 点，整理这周的议题", "0 10 * * 0,6", "整理这周的议题"),
        ("每周末 10 点 备份笔记", "0 10 * * 0,6", "备份笔记"),
        // The whole hour, and the word that only begins like it.
        ("每天 9 点整跑测试", "0 9 * * *", "跑测试"),
        ("每天 9 点钟跑测试", "0 9 * * *", "跑测试"),
        ("每周一 10 点整理周报", "0 10 * * 1", "整理周报"),
        ("每天 18 点整合当天的记录", "0 18 * * *", "整合当天的记录"),
        // What an input method for Chinese writes between the two.
        ("每天 18:30；总结今日提交", "30 18 * * *", "总结今日提交"),
        ("每周一 9 点：整理周报", "0 9 * * 1", "整理周报"),
        ("每天 9 点，拉取更新，再跑测试；", "0 9 * * *", "拉取更新，再跑测试"),
    ]);
}

#[test]
fn an_interval_is_one_in_minutes() {
    check(&[
        ("每 30 分钟检查一次构建", "30", "检查一次构建"),
        ("每 2 小时同步依赖", "120", "同步依赖"),
        ("每 2 个小时同步依赖", "120", "同步依赖"),
        ("每半小时看一眼队列", "30", "看一眼队列"),
        ("每小时看一眼队列", "60", "看一眼队列"),
        ("every 15 minutes poll the queue", "15", "poll the queue"),
        ("hourly check the deploy", "60", "check the deploy"),
    ]);
    // None at all, and longer than a week.
    for sentence in ["每 0 分钟刷一次", "每 999999999999 分钟刷一次", "每 200 小时刷一次"] {
        assert_eq!(read(sentence), (None, sentence.to_owned()));
    }
}

#[test]
fn a_sentence_in_english_is_read_too() {
    check(&[
        ("every day at 9am summarize new commits", "0 9 * * *", "summarize new commits"),
        ("daily at 18:30 check TODOs", "30 18 * * *", "check TODOs"),
        ("every monday at 9 write weekly report", "0 9 * * 1", "write weekly report"),
        ("weekdays at 8:15 standup prep", "15 8 * * 1-5", "standup prep"),
        ("monthly on the 1st at 9am billing check", "0 9 1 * *", "billing check"),
        ("Every day at 6pm collect release notes", "0 18 * * *", "collect release notes"),
        ("every Mon, Wed and Friday at 12am rotate logs", "0 0 * * 1,3,5", "rotate logs"),
        ("daily 8:30 pm say good night", "30 20 * * *", "say good night"),
    ]);
}

/// The released client read these as another time than the one they say, without a word about it.
#[test]
fn what_a_sentence_says_is_never_another_time() {
    check(&[
        ("每天早上八点，看邮件", "0 8 * * *", "看邮件"),
        ("每天九点一刻看邮件", "15 9 * * *", "看邮件"),
        ("每天十一点钟看邮件", "0 11 * * *", "看邮件"),
        ("每周一到周五 9 点 站会", "0 9 * * 1,2,3,4,5", "站会"),
        ("每周五至周一 9 点 值班", "0 9 * * 0,1,5,6", "值班"),
        ("每周一、三、五晚上 8 点 复盘", "0 20 * * 1,3,5", "复盘"),
        ("每周一，三件事各写一句", "0 9 * * 1", "三件事各写一句"),
        ("每周一，日报合成周报", "0 9 * * 1", "日报合成周报"),
        ("每晚 12 点 备份", "0 0 * * *", "备份"),
        ("每天夜里 2 点 备份", "0 2 * * *", "备份"),
        ("每天中午 1 点 看邮件", "0 13 * * *", "看邮件"),
        ("每天 9 点 3 个仓库各看一遍", "0 9 * * *", "3 个仓库各看一遍"),
        ("每天学一点英语", "0 9 * * *", "学一点英语"),
        ("每天 汇总周一的数据", "0 9 * * *", "汇总周一的数据"),
        ("每天请求 127.0.0.1:8080 一次", "0 9 * * *", "请求 127.0.0.1:8080 一次"),
    ]);
}

#[test]
fn without_a_day_there_is_no_schedule_and_the_sentence_stays_whole() {
    let sentences =
        ["把 README 里的安装步骤更新一下", "9 点跑一下测试", "整理上周五的会议纪要", "每 3 天跑一次测试", "  "];
    for sentence in sentences {
        assert_eq!(read(sentence), (None, sentence.trim().to_owned()));
    }
}

#[test]
fn a_time_that_does_not_exist_is_named_and_not_made_another() {
    for (sentence, time, prompt) in [
        ("  每天 25:61，汇总当天待处理事项", "25:61", "汇总当天待处理事项"),
        ("每个工作日 24 点 同步", "24 点", "同步"),
        ("每天 9 点 70 分 备份", "9 点 70 分", "备份"),
        ("每天下午 25 点 备份", "下午 25 点", "备份"),
    ] {
        let said = read_schedule(sentence);
        assert_eq!(said.time, SaidTime::Impossible(time.to_owned()), "{sentence}");
        assert_eq!(said.prompt, prompt);
        assert!(said.schedule.is_some(), "the days are known");
    }
    assert_eq!(read_schedule("每天 9 点 备份").time, SaidTime::Known);
    assert_eq!(read_schedule("每天 备份").time, SaidTime::Nothing);
}

/// Whatever is typed is read while it is typed.
#[test]
fn every_beginning_of_a_sentence_is_read_without_a_fault() {
    for sentence in ["每周一、三、五晚上 8 点半，做 é 和 日报：每 30 分钟", "every Mon, Wed at 8:30 pm — 每月 31 号"]
    {
        for (at, _) in sentence.char_indices() {
            let (begin, end) = sentence.split_at(at);
            read_schedule(begin);
            read_schedule(end);
        }
    }
}
