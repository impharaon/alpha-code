//! The sign-in with the service of a connector, over whichever page the user asked for it on: it waits for the browser,
//! or says why it came to nothing and what helps (`PackageOAuthDialog` of the released client).

use codepuppy_ui::components::{Button, CollapsibleGroup, Dialog, InlineNotice, Text, TextField};
use codepuppy_ui::i18n::I18nCatalog;
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{Message, Node, UiIntent, nodes};

/// Key of the dialog.
pub const SIGN_IN: &str = "customization/sign-in";
/// Key of the field for the address the browser ended at.
pub const SIGN_IN_ADDRESS: &str = "customization/sign-in-address";

const GIVE_UP: &str = "customization.sign-in.give-up";
const OPEN_AGAIN: &str = "customization.sign-in.open-again";
const HAND_IN: &str = "customization.sign-in.hand-in";
const COPY: &str = "customization.sign-in.copy";
const AGAIN: &str = "customization.sign-in.again";
const ANEW: &str = "customization.sign-in.anew";

/// How far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInStep {
    /// The page to sign in on is not there yet.
    Begins,
    InBrowser {
        /// There is a way to hand in the address the browser ended at.
        takes_address: bool,
        /// What was typed of it so far.
        address: String,
        /// Why the last one was not taken.
        refused: Option<Message>,
    },
    Failed {
        why: Message,
        /// Only another client helps.
        wants_new_client: bool,
        is_copied: bool,
    },
}

/// One sign-in, with the name of the connector it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInView {
    pub name: String,
    pub step: SignInStep,
}

/// What a press in the dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInPress {
    GiveUp,
    OpenAgain,
    HandIn,
    /// What somebody who can help has to know goes on the clipboard.
    Copy,
    Again,
    /// The same, after this app is registered anew with the service.
    Anew,
}

/// What `intent` means in the dialog.
pub fn press(intent: UiIntent) -> Option<SignInPress> {
    let UiIntent::Command(command) = intent else { return None };
    Some(match command {
        GIVE_UP => SignInPress::GiveUp,
        OPEN_AGAIN => SignInPress::OpenAgain,
        HAND_IN => SignInPress::HandIn,
        COPY => SignInPress::Copy,
        AGAIN => SignInPress::Again,
        ANEW => SignInPress::Anew,
        _ => return None,
    })
}

pub fn view(sign_in: &SignInView, catalog: &I18nCatalog) -> Node {
    let SignInView { name, step } = sign_in;
    let key = |part: &str| format!("{SIGN_IN}:{part}");
    let dialog = Dialog::new(SIGN_IN, catalog.filled(Message::SignInTitle, name)).close(GIVE_UP);
    let waits = |is_open: bool| {
        let give_up = Button::ghost(key("cancel"), Message::CommonCancel).press(GIVE_UP);
        let again = Button::new(key("open-again"), Message::SignInOpenAgain).enabled(is_open).press(OPEN_AGAIN);
        nodes![give_up, again]
    };
    let says = Text::new(key("waits"), Message::SignInWaits);
    match step {
        SignInStep::Begins => dialog.children(nodes![says]).footer(waits(false)),
        SignInStep::InBrowser { takes_address: false, .. } => dialog.children(nodes![says]).footer(waits(true)),
        SignInStep::InBrowser { takes_address: true, address, refused } => {
            let field = TextField::new(SIGN_IN_ADDRESS, Message::SignInAddress, address.clone())
                .error(*refused)
                .submit(HAND_IN);
            let hand_in = Button::new(key("hand-in"), Message::CommonSubmit)
                .sm()
                .enabled(!address.trim().is_empty())
                .press(HAND_IN);
            let not_back = CollapsibleGroup::new(key("not-back"), Message::SignInNotBack);
            dialog.children(nodes![says, not_back.children(nodes![field, hand_in])]).footer(waits(true))
        }
        SignInStep::Failed { why, wants_new_client, is_copied } => {
            let title = catalog.filled(Message::SignInNotDone, name);
            let notice = InlineNotice::new(key("failed"), Tone::Danger, *why).title(title);
            let copied = if *is_copied { Message::SignInCopied } else { Message::SignInCopy };
            let copy = Button::new(key("copy"), copied).press(COPY);
            let (words, helps) =
                if *wants_new_client { (Message::SignInAnew, ANEW) } else { (Message::CommonRetry, AGAIN) };
            let again = Button::primary(key("again"), words).press(helps);
            dialog.children(nodes![notice]).footer(nodes![copy, again])
        }
    }
    .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_ui::{ChoiceLabel, Locale};

    use super::*;

    /// The dialog at `step`, which has its words in every language.
    fn at(step: SignInStep) -> Node {
        let shown = SignInView { name: String::from("Supabase"), step };
        for locale in Locale::ALL {
            let catalog = I18nCatalog::new(locale);
            let node = view(&shown, &catalog);
            assert_eq!((node.validate(), catalog.missing_keys(&node)), (Ok(()), Vec::new()), "{shown:?}");
        }
        view(&shown, &I18nCatalog::new(Locale::ZhCn))
    }

    fn words(label: &ChoiceLabel) -> String {
        match label {
            ChoiceLabel::Message(key) => I18nCatalog::new(Locale::ZhCn).text_or_key(key).to_owned(),
            ChoiceLabel::Text(text) => text.clone(),
        }
    }

    fn all(node: &Node) -> Vec<&Node> {
        std::iter::once(node).chain(node.children().iter().flat_map(all)).collect()
    }

    /// The buttons of the dialog in their order, and what each asks for that can be pressed.
    fn buttons(node: &Node) -> Vec<(String, Option<SignInPress>)> {
        let buttons = all(node).into_iter().filter_map(|node| <&Button>::try_from(node).ok());
        buttons.map(|it| (words(&it.label), it.press.filter(|_| it.is_usable()).and_then(press))).collect()
    }

    fn field(node: &Node) -> Option<&TextField> {
        all(node).into_iter().find_map(|node| <&TextField>::try_from(node).ok())
    }

    fn named(name: &str, does: SignInPress) -> (String, Option<SignInPress>) {
        (name.to_owned(), Some(does))
    }

    #[test]
    fn it_waits_for_the_browser_and_takes_the_address_of_one_that_did_not_come_back() {
        let begins = at(SignInStep::Begins);
        let give_up = named("取消", SignInPress::GiveUp);
        assert_eq!(buttons(&begins), [give_up.clone(), ("重新打开浏览器".to_owned(), None)], "there is no page yet");
        let dialog = <&Dialog>::try_from(&begins).unwrap();
        assert_eq!(words(&dialog.title), "连接 Supabase 账户");
        assert_eq!(dialog.close.and_then(press), Some(SignInPress::GiveUp), "to close it is to give it up");
        assert!(field(&begins).is_none());

        let in_browser = |takes_address, address: &str, refused| {
            at(SignInStep::InBrowser { takes_address, address: address.to_owned(), refused })
        };
        let again = named("重新打开浏览器", SignInPress::OpenAgain);
        assert_eq!(buttons(&in_browser(false, "", None)), [give_up.clone(), again.clone()]);
        let nothing = in_browser(true, "  ", None);
        assert_eq!(buttons(&nothing), [("提交".to_owned(), None), give_up.clone(), again.clone()]);
        let refused = in_browser(true, "https://elsewhere", Some(Message::SignInAddressOfAnother));
        assert_eq!(buttons(&refused), [named("提交", SignInPress::HandIn), give_up, again]);
        let field = field(&refused).unwrap();
        assert_eq!(
            (words(&field.label).as_str(), field.value.as_str()),
            ("粘贴浏览器地址栏里的地址", "https://elsewhere")
        );
        assert_eq!(field.error.as_ref().map(words).as_deref(), Some("这个地址属于另一次登录"));
        assert_eq!(field.submit.and_then(press), Some(SignInPress::HandIn));
    }

    #[test]
    fn a_failed_one_says_why_and_what_helps() {
        let failed = |why, wants_new_client, is_copied| at(SignInStep::Failed { why, wants_new_client, is_copied });
        for (wants_new_client, is_copied, copy, helps) in [
            (false, false, "复制诊断码", named("重试", SignInPress::Again)),
            (true, true, "诊断码已复制", named("重置登录配置并重试", SignInPress::Anew)),
        ] {
            let node = failed(Message::SignInDenied, wants_new_client, is_copied);
            assert_eq!(buttons(&node), [named(copy, SignInPress::Copy), helps]);
            let notice = all(&node).into_iter().find_map(|node| <&InlineNotice>::try_from(node).ok()).unwrap();
            let title = notice.title.as_ref().map(words);
            assert_eq!(
                (title.as_deref(), words(&notice.words).as_str()),
                (Some("Supabase 登录没有完成"), "登录被拒绝")
            );
        }
    }
}
