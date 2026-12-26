use super::{PLATFORM, pid};
use crate::{Payer, suggestion_counts};

#[test]
fn a_model_the_user_did_not_choose_counts_as_long_as_the_same_one_pays() {
    let (platform, lab, byok) = (pid(PLATFORM), pid("lab"), pid("openai-byok"));
    assert_eq!([&platform, &lab, &byok].map(Payer::of), [Payer::Platform, Payer::User, Payer::User]);
    for (chat, named, counts) in [
        (&platform, &platform, true),
        (&lab, &lab, true),
        (&lab, &byok, true),
        (&lab, &platform, false),
        (&platform, &byok, false),
    ] {
        assert_eq!(suggestion_counts(chat, named), counts, "{chat:?} {named:?}");
    }
}
