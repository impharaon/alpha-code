use super::{PLATFORM, mref, pid};
use crate::resolve::{own_default, uses_platform_quota};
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
    let (plat_model, own_model) = (mref(PLATFORM, "deepseek-v4-flash"), mref("lab", "own-large"));
    assert_eq!(own_default(&Some(plat_model.clone())), None);
    assert_eq!(own_default(&Some(own_model.clone())), Some(&own_model));
    assert!(uses_platform_quota(Some(&plat_model), true));
    assert!(!uses_platform_quota(Some(&own_model), true));
    assert!(uses_platform_quota(None, true));
    assert!(!uses_platform_quota(Some(&plat_model), false));
}
