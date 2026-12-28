//! The model picker rendered from the models domain's decisions, filtered by search text, and
//! the intents its controls produce.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use codepuppy_contracts::models::{ModelId, PreflightBlockReason};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime};
use codepuppy_ui::{DesktopTheme, RenderContext, ThemeChoice, render_node};

use super::*;
use crate::FeatureAction;
use crate::form::{CustomProviderField, FormProblem};

/// A save that failed, for a reason that has words of its own.
const NOT_SAVED: FormProblem = FormProblem::NotSaved(Message::AppKeychainUnavailable);

fn key(source: ModelSource, provider: &str, model: &str) -> ModelKey {
    ModelKey { source, provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
}

fn variant(id: &str) -> ReasoningVariantId {
    ReasoningVariantId::new(id).unwrap()
}

fn row(key: ModelKey, name: &str) -> PickerRow {
    PickerRow { key, name: String::from(name), supplier: None, unavailable: None, image_input: false, reasoning: false }
}

fn custom(id: &str, name: &str, enabled: bool) -> CustomProviderRow {
    CustomProviderRow { provider_id: ProviderId::new(id).unwrap(), display_name: String::from(name), enabled }
}

/// Signed out: the platform model is kept but needs a sign-in; BYOK and custom models stay usable.
fn props() -> PickerProps {
    PickerProps {
        readiness: Readiness::Ready,
        rows: vec![
            PickerRow {
                unavailable: Some(SelectedInvalidReason::NeedsLogin),
                reasoning: true,
                ..row(key(ModelSource::Platform, "codepuppy", "deepseek-v4-flash"), "DeepSeek V4 Flash")
            },
            PickerRow {
                image_input: true,
                reasoning: true,
                ..row(key(ModelSource::Byok, "deepseek-byok", "deepseek-reasoner"), "DeepSeek Reasoner")
            },
            row(key(ModelSource::Custom, "lab", "qwen3-coder"), "Qwen3 Coder"),
            row(key(ModelSource::Custom, "lab", "glm-5"), "GLM 5"),
        ],
        selected: Some(key(ModelSource::Byok, "deepseek-byok", "deepseek-reasoner")),
        query: String::new(),
        variant_choices: vec![variant("低"), variant("高")],
        variant: Some(variant("高")),
        send_block: None,
        misses_key: false,
        recovery: None,
        custom_providers: vec![custom("lab", "实验室网关", true), custom("home-lab", "家里的节点", false)],
        byok_providers: vec![byok("deepseek", true), byok("zhipuai", false), byok("minimax", false)],
        form: None,
        is_custom_damaged: false,
        is_unread: false,
    }
}

fn byok(id: &str, configured: bool) -> ByokProviderRow {
    ByokProviderRow { provider_id: ProviderId::new(id).unwrap(), configured }
}

/// The form as it opens for the stored endpoint `lab`.
fn editing_lab() -> CustomProviderForm {
    CustomProviderForm {
        editing: Some(ProviderId::new("lab").unwrap()),
        id: String::from("lab"),
        name: String::from("实验室网关"),
        base_url: String::from("https://lab.example.com/v1"),
        model: String::from("qwen3-coder, glm-5"),
        ..CustomProviderForm::default()
    }
}

/// The form that takes the key of the built-in provider `id`.
fn key_of(id: &str) -> CustomProviderForm {
    CustomProviderForm::for_key_of(ProviderId::new(id).unwrap())
}

fn names(tree: &Node, list: &str) -> Vec<String> {
    match tree.find(list) {
        Some(Node::Listbox { choices, .. }) => choices
            .iter()
            .map(|choice| match &choice.label {
                ChoiceLabel::Text(text) => text.clone(),
                ChoiceLabel::Message(message) => (*message).to_owned(),
            })
            .collect(),
        Some(other) => panic!("{list} is not a listbox: {other:?}"),
        None => Vec::new(),
    }
}

fn missing(tree: &Node) -> BTreeSet<&'static str> {
    Locale::ALL.iter().flat_map(|locale| I18nCatalog::new(*locale).missing_keys(tree)).collect()
}

#[test]
fn every_state_validates_and_every_key_resolves_in_both_locales() {
    let blocked = PickerProps {
        send_block: Some(SendBlockReason::Preflight(PreflightBlockReason::PlatformNeedsLogin)),
        recovery: Some(RecoveryLink::SignIn),
        ..props()
    };
    let states = [
        props(),
        blocked.clone(),
        PickerProps { recovery: Some(RecoveryLink::OpenAccount), ..blocked.clone() },
        PickerProps { send_block: Some(SendBlockReason::NoModel), recovery: None, ..props() },
        PickerProps { readiness: Readiness::Loading, rows: Vec::new(), selected: None, ..props() },
        PickerProps { query: String::from("没有这个模型"), ..props() },
        PickerProps { variant_choices: Vec::new(), variant: None, custom_providers: Vec::new(), ..props() },
        PickerProps { form: Some(CustomProviderForm::default()), ..props() },
        PickerProps { form: Some(editing_lab()), ..props() },
        PickerProps { form: Some(CustomProviderForm { problem: Some(NOT_SAVED), ..editing_lab() }), ..props() },
        PickerProps {
            form: Some(CustomProviderForm { problem: Some(FormProblem::Unconfirmed), ..editing_lab() }),
            ..props()
        },
        PickerProps { is_custom_damaged: true, custom_providers: Vec::new(), ..props() },
        PickerProps { form: Some(key_of("zhipuai")), ..props() },
        PickerProps { form: Some(CustomProviderForm { problem: Some(NOT_SAVED), ..key_of("deepseek") }), ..props() },
    ];
    for state in &states {
        let tree = view_picker(state);
        assert_eq!(tree.validate(), Ok(()), "{state:?}");
        assert_eq!(missing(&tree), BTreeSet::new(), "{state:?}");
    }
}

#[test]
fn rows_are_grouped_by_source_with_the_domain_verdicts() {
    let tree = view_picker(&props());
    for (section, title) in [
        ("models/group-platform", "models.source.platform"),
        ("models/group-byok", "models.source.byok"),
        ("models/group-custom", "models.source.custom"),
    ] {
        assert!(matches!(tree.find(section), Some(Node::Section { title_message, .. }) if *title_message == title));
    }
    let Some(Node::Listbox { choices, .. }) = tree.find("models/picker-list-platform") else { panic!() };
    assert!(!choices[0].enabled, "needs a sign-in: shown, not choosable");
    let Some(Node::Listbox { choices, .. }) = tree.find("models/picker-list-byok") else { panic!() };
    assert!(choices[0].enabled && choices[0].selected);
    assert_eq!(names(&tree, "models/picker-list-custom"), ["Qwen3 Coder", "GLM 5"]);
    let loading = view_picker(&PickerProps { readiness: Readiness::Loading, ..props() });
    assert!(loading.find("models/picker-loading").is_some());
    assert!(loading.find("models/group-byok").is_none());
}

#[test]
fn search_matches_name_reference_and_group_name_in_either_language() {
    let all = props();
    let hits = |query: &str| -> Vec<String> {
        all.rows.iter().filter(|row| matches_query(row, query)).map(|row| row.name.clone()).collect()
    };
    assert_eq!(hits(""), ["DeepSeek V4 Flash", "DeepSeek Reasoner", "Qwen3 Coder", "GLM 5"]);
    assert_eq!(hits("  "), hits(""), "a blank query matches everything");
    assert_eq!(hits(" qwen3 "), ["Qwen3 Coder"], "trimmed, case-insensitive name match");
    assert_eq!(hits("deepseek-byok/deepseek-r"), ["DeepSeek Reasoner"], "provider/model reference");
    assert_eq!(hits("LAB/GLM"), ["GLM 5"]);
    assert_eq!(hits("自定义"), ["Qwen3 Coder", "GLM 5"], "group name, Chinese");
    assert_eq!(hits("custom endpoint"), ["Qwen3 Coder", "GLM 5"], "group name, English");
    assert_eq!(hits("直连"), ["DeepSeek Reasoner"]);
    assert_eq!(hits("v4-flash"), ["DeepSeek V4 Flash"]);
    assert_eq!(hits("没有这个模型"), Vec::<String>::new());

    let filtered = view_picker(&PickerProps { query: String::from("glm"), ..props() });
    assert_eq!(names(&filtered, "models/picker-list-custom"), ["GLM 5"]);
    assert!(filtered.find("models/group-platform").is_none(), "groups without a match are not shown");
    assert!(filtered.find("models/group-byok").is_none());
    assert!(matches!(filtered.find(SEARCH_KEY), Some(Node::TextInput { value, editable: true, .. }) if value == "glm"));
    let nothing = view_picker(&PickerProps { query: String::from("没有这个模型"), ..props() });
    assert!(GROUPS.iter().all(|group| nothing.find(group.section).is_none()));
    assert!(nothing.find("models/custom").is_some(), "the endpoint list does not filter by model search");
}

#[test]
fn choosing_follows_the_filtered_rows_and_never_picks_an_unavailable_model() {
    let filtered = PickerProps { query: String::from("glm"), ..props() };
    assert_eq!(
        picker_intent_action(&filtered, UiIntent::Choose { listbox: "models/picker-list-custom", index: 0 }),
        Some(PickerAction::Select(key(ModelSource::Custom, "lab", "glm-5"))),
        "position 0 of the filtered list, not of all custom rows"
    );
    let all = props();
    assert_eq!(
        picker_intent_action(&all, UiIntent::Choose { listbox: "models/picker-list-custom", index: 0 }),
        Some(PickerAction::Select(key(ModelSource::Custom, "lab", "qwen3-coder")))
    );
    assert_eq!(picker_intent_action(&all, UiIntent::Choose { listbox: "models/picker-list-platform", index: 0 }), None);
    assert_eq!(picker_intent_action(&all, UiIntent::Choose { listbox: "models/picker-list-byok", index: 1 }), None);
    assert_eq!(picker_intent_action(&all, UiIntent::Choose { listbox: "models/list-byok", index: 0 }), None);
}

#[test]
fn the_selected_model_shows_its_badges() {
    let tree = view_picker(&props());
    assert!(
        matches!(tree.find("models/picker-selected-name"), Some(Node::Text { text, .. }) if text == "DeepSeek Reasoner")
    );
    assert!(matches!(
        tree.find("models/badge-image"),
        Some(Node::Badge { tone: Tone::Info, label: ChoiceLabel::Message("models.badge.image"), .. })
    ));
    assert!(tree.find("models/badge-reasoning").is_some());
    assert!(tree.find("models/badge-unavailable").is_none());

    let kept = PickerProps { selected: Some(key(ModelSource::Platform, "codepuppy", "deepseek-v4-flash")), ..props() };
    let tree = view_picker(&kept);
    assert!(matches!(
        tree.find("models/badge-unavailable"),
        Some(Node::Badge { tone: Tone::Warning, label: ChoiceLabel::Message("models.selected.needs-login"), .. })
    ));
    assert!(tree.find("models/badge-image").is_none());

    let gone = PickerProps { selected: Some(key(ModelSource::Custom, "old", "model")), ..props() };
    assert!(
        matches!(view_picker(&gone).find("models/picker-selected-name"), Some(Node::Text { text, .. }) if text == "old/model")
    );
}

#[test]
fn reasoning_variants_offer_the_default_level_first() {
    let props = props();
    let tree = view_picker(&props);
    let Some(Node::Tabs { tabs, label_message, .. }) = tree.find("models/variant") else { panic!() };
    assert_eq!(*label_message, "models.variant.label");
    assert_eq!(tabs[0].label, ChoiceLabel::Message("models.variant.default"));
    assert_eq!(tabs.iter().map(|tab| tab.selected).collect::<Vec<_>>(), [false, false, true]);
    let choose = |index| picker_intent_action(&props, UiIntent::Choose { listbox: "models/variant", index });
    assert_eq!(choose(0), Some(PickerAction::SelectVariant(None)));
    assert_eq!(choose(1), Some(PickerAction::SelectVariant(Some(variant("低")))));
    assert_eq!(choose(2), Some(PickerAction::SelectVariant(Some(variant("高")))));
    assert_eq!(choose(3), None);
    let default = view_picker(&PickerProps { variant: None, ..props.clone() });
    let Some(Node::Tabs { tabs, .. }) = default.find("models/variant") else { panic!() };
    assert!(tabs[0].selected);
    let none = view_picker(&PickerProps { variant_choices: Vec::new(), variant: None, ..props });
    assert!(none.find("models/variant").is_none(), "a model without variants shows no selector");
}

#[test]
fn a_blocked_send_names_the_reason_and_offers_the_domain_recovery() {
    let blocked = PickerProps {
        send_block: Some(SendBlockReason::Selected(SelectedInvalidReason::NeedsLogin)),
        recovery: Some(RecoveryLink::SignIn),
        ..props()
    };
    let tree = view_picker(&blocked);
    assert!(matches!(
        tree.find("models/picker-send-blocked"),
        Some(Node::Alert { message: "models.selected.needs-login", .. })
    ));
    assert!(matches!(tree.find("models/picker-recovery"), Some(Node::Button { command: "account.sign-in", .. })));
    let account = view_picker(&PickerProps { recovery: Some(RecoveryLink::OpenAccount), ..blocked.clone() });
    assert!(matches!(account.find("models/picker-recovery"), Some(Node::Button { command: "account.open", .. })));
    let no_recovery = view_picker(&PickerProps { recovery: None, ..blocked.clone() });
    assert!(no_recovery.find("models/picker-recovery").is_none());
    let unblocked = view_picker(&PickerProps { send_block: None, ..blocked.clone() });
    assert!(unblocked.find("models/picker-send-blocked").is_none());
    assert!(unblocked.find("models/picker-recovery").is_none(), "no recovery without a block");
    for command in ["account.sign-in", "account.open"] {
        assert_eq!(picker_intent_action(&blocked, UiIntent::Command(command)), None, "the shell routes it");
    }
}

#[test]
fn custom_endpoints_can_be_added_edited_toggled_and_removed() {
    let props = props();
    let tree = view_picker(&props);
    assert!(
        matches!(tree.find("models/custom-enabled"), Some(Node::ActionList { entries, .. }) if entries == &["实验室网关"])
    );
    assert!(
        matches!(tree.find("models/custom-disabled"), Some(Node::ActionList { entries, .. }) if entries == &["家里的节点"])
    );
    let choose = |listbox, index| picker_intent_action(&props, UiIntent::Choose { listbox, index });
    let lab = ProviderId::new("lab").unwrap();
    let home = ProviderId::new("home-lab").unwrap();
    for (list, provider_id, enabled) in [("models/custom-enabled", lab, true), ("models/custom-disabled", home, false)]
    {
        assert_eq!(choose(list, 0), Some(PickerAction::EditCustomProvider(provider_id.clone())));
        assert_eq!(
            choose(list, 1),
            Some(PickerAction::ToggleCustomProvider { provider_id: provider_id.clone(), enabled: !enabled })
        );
        assert_eq!(choose(list, 2), Some(PickerAction::RemoveCustomProvider(provider_id)));
        assert_eq!(choose(list, 3), None, "one endpoint, three buttons");
    }
    assert_eq!(
        picker_intent_action(&props, UiIntent::Command(ADD_CUSTOM_PROVIDER_COMMAND)),
        Some(PickerAction::AddCustomProvider)
    );
    assert_eq!(picker_intent_action(&props, UiIntent::Command("models.picker.toggle")), None);
    let empty = view_picker(&PickerProps { custom_providers: Vec::new(), ..props });
    assert!(empty.find("models/custom-enabled").is_none() && empty.find("models/custom-disabled").is_none());
    assert!(empty.find("models/custom-add").is_some(), "adding is always offered");
}

#[test]
fn search_edits_produce_the_next_query() {
    let props = PickerProps { query: String::from("qw"), ..props() };
    assert_eq!(
        edit_search(&props, SearchEdit::Append(String::from("en"))),
        PickerAction::SetSearchQuery("qwen".into())
    );
    assert_eq!(edit_search(&props, SearchEdit::DeleteBackward), PickerAction::SetSearchQuery("q".into()));
    assert_eq!(edit_search(&props, SearchEdit::Clear), PickerAction::SetSearchQuery(String::new()));
    let chinese = PickerProps { query: String::from("自定"), ..props };
    assert_eq!(edit_search(&chinese, SearchEdit::DeleteBackward), PickerAction::SetSearchQuery("自".into()));
}

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: &PickerProps, locale: Locale) -> Runtime<Window> {
    let window = Window { node: view_picker(props), locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (720.0, 2400.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.state.intents.last().copied()
}

#[test]
fn the_rendered_picker_exposes_aria_roles_and_its_presses_map_to_actions() {
    let props = PickerProps {
        send_block: Some(SendBlockReason::Preflight(PreflightBlockReason::PlatformNeedsLogin)),
        recovery: Some(RecoveryLink::SignIn),
        ..props()
    };
    let mut rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, SEARCH_KEY).role, "textbox");
    for (key, role, label) in [
        ("models/group-platform", "group", Some("Code Puppy 模型")),
        ("models/group-platform:title", "heading", None),
        ("models/group-byok", "group", Some("国内直连 · 自带密钥")),
        ("models/group-custom", "group", Some("自定义节点")),
        ("models/picker-list-byok", "listbox", Some("可用模型")),
        ("models/picker-option-byok", "option", Some("DeepSeek Reasoner")),
        ("models/picker-option-custom#0", "option", Some("Qwen3 Coder")),
        ("models/picker-option-custom#1", "option", Some("GLM 5")),
        ("models/badge-image", "status", None),
        ("models/badge-reasoning", "status", None),
        ("models/variant", "tablist", None),
        ("models/variant-option#0", "tab", None),
        ("models/variant-option#2", "tab", Some("高")),
        ("models/picker-send-blocked", "alert", None),
        ("models/picker-recovery", "button", Some("登录 Code Puppy")),
        ("models/custom", "group", Some("自定义节点")),
        ("models/custom-enabled", "list", None),
        ("models/custom-enabled#0", "listitem", Some("实验室网关")),
        ("models/custom-disabled#0", "listitem", Some("家里的节点")),
        ("models/custom-add", "button", None),
        ("models/byok", "group", Some("内置服务商密钥")),
        ("models/byok-configured#0", "listitem", Some("deepseek")),
        ("models/byok-missing#1", "listitem", Some("minimax")),
    ] {
        let info = element(&rt, key);
        assert_eq!(info.role, role, "{key}");
        if let Some(label) = label {
            assert_eq!(info.label.as_deref(), Some(label), "{key}");
        }
    }
    assert!(element(&rt, "models/picker-option-platform").disabled, "needs a sign-in: not choosable");
    assert!(!element(&rt, "models/picker-option-byok").disabled);

    let intent = press(&mut rt, "models/picker-option-custom#1").unwrap();
    assert_eq!(
        picker_intent_action(&props, intent),
        Some(PickerAction::Select(key(ModelSource::Custom, "lab", "glm-5")))
    );
    let intent = press(&mut rt, "models/variant-option#0").unwrap();
    assert_eq!(picker_intent_action(&props, intent), Some(PickerAction::SelectVariant(None)));
    let intent = press(&mut rt, "models/custom-enabled#0:remove").unwrap();
    assert_eq!(
        picker_intent_action(&props, intent),
        Some(PickerAction::RemoveCustomProvider(ProviderId::new("lab").unwrap()))
    );
    let intent = press(&mut rt, "models/custom-enabled#0:edit").unwrap();
    assert_eq!(
        picker_intent_action(&props, intent),
        Some(PickerAction::EditCustomProvider(ProviderId::new("lab").unwrap()))
    );
    let intent = press(&mut rt, "models/custom-disabled#0:toggle").unwrap();
    assert_eq!(
        picker_intent_action(&props, intent),
        Some(PickerAction::ToggleCustomProvider { provider_id: ProviderId::new("home-lab").unwrap(), enabled: true })
    );
    let intent = press(&mut rt, "models/custom-add").unwrap();
    assert_eq!(picker_intent_action(&props, intent), Some(PickerAction::AddCustomProvider));
    let intent = press(&mut rt, "models/byok-configured#0:remove").unwrap();
    let deepseek = ProviderId::new("deepseek").unwrap();
    assert_eq!(picker_intent_action(&props, intent), Some(PickerAction::RemoveByokKey(deepseek)));
    let intent = press(&mut rt, "models/picker-recovery").unwrap();
    assert_eq!(intent.command(), Some(Command::AccountSignIn), "the recovery is the shell's sign-in");
    assert_eq!(picker_intent_action(&props, intent), None);

    let english = runtime(&props, Locale::EnUs);
    assert_eq!(element(&english, "models/group-custom").label.as_deref(), Some("Custom endpoint"));
    assert_eq!(element(&english, "models/picker-recovery").label.as_deref(), Some("Sign in to Code Puppy"));
}

/// The composer page with the picker open and drawn.
fn page() -> crate::ViewProps {
    crate::ViewProps {
        readiness: Readiness::Ready,
        rows: Vec::new(),
        selected: None,
        selected_invalid: None,
        misses_key: false,
        preflight: None,
        picker_open: true,
        draft: String::new(),
        preedit: None,
        followup: codepuppy_contracts::session::PromptDelivery::Queue,
        notice: None,
        recovery: None,
        picker: Some(props()),
    }
}

#[test]
fn every_picker_press_arrives_through_the_page_entry_as_a_picker_action() {
    let lab = ProviderId::new("lab").unwrap();
    let presses = [
        (
            UiIntent::Choose { listbox: "models/picker-list-custom", index: 1 },
            PickerAction::Select(key(ModelSource::Custom, "lab", "glm-5")),
        ),
        (UiIntent::Choose { listbox: "models/variant", index: 0 }, PickerAction::SelectVariant(None)),
        (
            UiIntent::Choose { listbox: "models/custom-enabled", index: 0 },
            PickerAction::EditCustomProvider(lab.clone()),
        ),
        (
            UiIntent::Choose { listbox: "models/custom-enabled", index: 1 },
            PickerAction::ToggleCustomProvider { provider_id: lab.clone(), enabled: false },
        ),
        (UiIntent::Choose { listbox: "models/custom-enabled", index: 2 }, PickerAction::RemoveCustomProvider(lab)),
        (UiIntent::Command(ADD_CUSTOM_PROVIDER_COMMAND), PickerAction::AddCustomProvider),
    ];
    let closed = crate::ViewProps { picker_open: false, ..page() };
    let plain = crate::ViewProps { picker: None, ..page() };
    for (intent, action) in presses {
        assert_eq!(crate::intent_action(&page(), intent), Some(FeatureAction::Picker(action)), "{intent:?}");
        for undrawn in [&closed, &plain] {
            assert_eq!(crate::intent_action(undrawn, intent), None, "no picker is drawn: {intent:?}");
        }
    }
}

#[test]
fn an_open_picker_leaves_the_page_controls_their_own_actions() {
    for (command, action) in [
        ("models.picker.toggle", FeatureAction::TogglePicker),
        ("conversation.send", FeatureAction::Send),
        ("conversation.reconcile", FeatureAction::Reconcile),
    ] {
        assert_eq!(crate::intent_action(&page(), UiIntent::Command(command)), Some(action), "{command}");
    }
    for (what, intent) in [
        ("an unavailable model", UiIntent::Choose { listbox: "models/picker-list-platform", index: 0 }),
        ("the shell's sign-in", UiIntent::Command("account.sign-in")),
        ("another page's list", UiIntent::Choose { listbox: "settings/followup", index: 0 }),
    ] {
        assert_eq!(crate::intent_action(&page(), intent), None, "{what}");
    }
}

#[test]
fn the_custom_endpoint_form_keeps_each_field_and_never_prints_the_key() {
    let mut form = CustomProviderForm::default();
    let mut labels = BTreeSet::new();
    for field in CustomProviderField::ALL {
        assert_eq!(CustomProviderField::from_key(field.key()), Some(field));
        assert!(labels.insert(field.label().key()), "{field:?} shares a label");
        form.set_text(field, format!("typed {}", field.key()));
    }
    for field in CustomProviderField::ALL {
        assert_eq!(form.text(field), format!("typed {}", field.key()), "{field:?}");
    }
    assert_eq!(CustomProviderField::from_key(SEARCH_KEY), None);
    let printed = format!("{form:?}");
    assert!(printed.contains("typed models/custom-url") && !printed.contains("typed models/custom-key"), "{printed}");
}

/// Every text a node of the tree carries, as the renderer reads it.
fn drawn_text(props: &PickerProps) -> String {
    format!("{:?}", view_picker(props))
}

#[test]
fn the_open_form_draws_every_field_and_shows_a_key_only_as_dots() {
    let mut form = CustomProviderForm::default();
    form.set_text(CustomProviderField::Name, String::from("公司网关"));
    form.set_text(CustomProviderField::ApiKey, String::from("sk-秘密1"));
    let open = PickerProps { form: Some(form), ..props() };
    let tree = view_picker(&open);
    for field in CustomProviderField::ALL {
        assert!(
            matches!(tree.find(field.key()), Some(Node::Textbox { message, .. }) if *message == field.label().key()),
            "{field:?} takes typing"
        );
    }
    assert!(matches!(tree.find("models/custom-name"), Some(Node::Textbox { value, .. }) if value == "公司网关"));
    assert!(matches!(tree.find("models/custom-key"), Some(Node::Textbox { value, .. }) if value == "••••••"));
    assert!(!drawn_text(&open).contains("sk-") && !drawn_text(&open).contains("秘密"));
    assert!(tree.find("models/custom-add").is_none(), "the form is what adding opened");
    assert!(matches!(tree.find("models/custom-form"), Some(Node::Section { title_message: "models.custom.add", .. })));

    // The endpoint that is edited keeps its id; its stored key is not shown in any form.
    let mut form = editing_lab();
    form.set_text(CustomProviderField::Id, String::from("other"));
    assert_eq!(form.id, "lab");
    let tree = view_picker(&PickerProps { form: Some(form), ..props() });
    assert!(
        matches!(tree.find("models/custom-id"), Some(Node::TextInput { editable: false, value, .. }) if value == "lab")
    );
    assert!(matches!(tree.find("models/custom-key"), Some(Node::Textbox { value, .. }) if value.is_empty()));
    assert!(matches!(tree.find("models/custom-form"), Some(Node::Section { title_message: "models.custom.edit", .. })));
}

#[test]
fn the_forms_controls_ask_for_its_own_actions_only_while_it_is_open() {
    let form = editing_lab();
    let presses = [
        (UiIntent::Command("models.custom.save"), PickerAction::SaveCustomProvider),
        (UiIntent::Command("models.custom.cancel"), PickerAction::CancelCustomProvider),
        (
            UiIntent::Choose { listbox: "models/custom-protocol", index: 1 },
            PickerAction::SetCustomProviderProtocol(EndpointProtocol::Anthropic),
        ),
    ];
    let open = PickerProps { form: Some(form.clone()), ..props() };
    for (intent, action) in presses {
        assert_eq!(picker_intent_action(&open, intent), Some(action), "{intent:?}");
        assert_eq!(picker_intent_action(&props(), intent), None, "no form is open: {intent:?}");
    }
    // The save on its way is not asked for twice; it can still be left.
    let saving = PickerProps { form: Some(CustomProviderForm { saving: Some(1), ..form.clone() }), ..props() };
    let save = UiIntent::Command("models.custom.save");
    assert_eq!(picker_intent_action(&saving, save), None);
    assert!(matches!(view_picker(&saving).find("models/custom-save"), Some(Node::Button { enabled: false, .. })));
    assert!(matches!(view_picker(&saving).find("models/custom-cancel"), Some(Node::Button { enabled: true, .. })));
    // A change of the text is a new one to save.
    let mut changed = CustomProviderForm { saving: Some(1), ..form };
    changed.set_protocol(EndpointProtocol::Anthropic);
    assert_eq!(changed.saving, None);
    let changed = PickerProps { form: Some(changed), ..props() };
    assert_eq!(picker_intent_action(&changed, save), Some(PickerAction::SaveCustomProvider));
    let tree = view_picker(&changed);
    let Some(Node::Tabs { tabs, .. }) = tree.find("models/custom-protocol") else { panic!("no protocol choice") };
    assert_eq!(tabs.iter().map(|tab| tab.selected).collect::<Vec<_>>(), [false, true]);
}

#[test]
fn a_refused_field_is_named_right_after_it_until_the_text_changes() {
    for field in CustomProviderField::ALL {
        let mut form =
            CustomProviderForm { problem: Some(FormProblem::Refused(field)), ..CustomProviderForm::default() };
        let tree = view_form(&form);
        let Node::Section { children, .. } = &tree else { panic!("the form is a section") };
        let at = children.iter().position(|node| matches!(node, Node::Alert { .. })).unwrap();
        assert!(
            matches!(children.get(at - 1), Some(Node::Textbox { key, .. }) if *key == field.key()),
            "{field:?}: {:?}",
            children.get(at - 1)
        );
        form.set_text(field, String::from("x"));
        assert!(view_form(&form).find("models/custom-problem").is_none(), "{field:?}");
    }
}

/// The entries of an action list with the parts of the buttons each has; `None` when it is not drawn.
fn listed(tree: &Node, list: &str) -> Option<(Vec<String>, Vec<&'static str>)> {
    match tree.find(list)? {
        Node::ActionList { entries, buttons, .. } => {
            Some((entries.clone(), buttons.iter().map(|button| button.part).collect()))
        }
        other => panic!("{list} is not an action list: {other:?}"),
    }
}

#[test]
fn every_built_in_provider_is_listed_by_whether_it_has_a_key() {
    let tree = view_picker(&props());
    assert!(
        matches!(tree.find("models/byok"), Some(Node::Section { title_message, .. }) if *title_message == "models.byok.label")
    );
    let named = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    assert_eq!(listed(&tree, "models/byok-configured"), Some((named(&["deepseek"]), vec!["edit", "remove"])));
    assert_eq!(listed(&tree, "models/byok-missing"), Some((named(&["zhipuai", "minimax"]), vec!["edit"])));
    for (list, says) in
        [("models/byok-configured", "models.byok.configured"), ("models/byok-missing", "models.byok.not-configured")]
    {
        assert!(matches!(tree.find(list), Some(Node::ActionList { label_message, .. }) if *label_message == says));
    }

    let choose = |listbox, index| picker_intent_action(&props(), UiIntent::Choose { listbox, index });
    let id = |id: &str| ProviderId::new(id).unwrap();
    assert_eq!(choose("models/byok-configured", 0), Some(PickerAction::EditByokKey(id("deepseek"))));
    assert_eq!(choose("models/byok-configured", 1), Some(PickerAction::RemoveByokKey(id("deepseek"))));
    assert_eq!(choose("models/byok-configured", 2), None, "one provider, two buttons");
    assert_eq!(choose("models/byok-missing", 1), Some(PickerAction::EditByokKey(id("minimax"))), "nothing to remove");
    assert_eq!(choose("models/byok-missing", 2), None);

    // Until it is known who has a key nobody is said to lack one.
    let unknown = view_picker(&PickerProps { byok_providers: Vec::new(), ..props() });
    assert!(unknown.find("models/byok").is_none());
}

#[test]
fn the_key_form_takes_one_key_shows_it_as_dots_and_asks_for_its_own_save() {
    let mut form = key_of("zhipuai");
    for field in CustomProviderField::ALL {
        form.set_text(field, String::from("sk-秘密1"));
    }
    let only_the_key = CustomProviderForm { api_key: form.api_key.clone(), ..key_of("zhipuai") };
    assert_eq!(form, only_the_key, "it has no other field");
    let open = PickerProps { form: Some(form.clone()), ..props() };
    let tree = view_picker(&open);
    assert!(matches!(tree.find("models/byok-provider"), Some(Node::Text { text, .. }) if text == "zhipuai"));
    assert!(matches!(
        tree.find("models/custom-key"),
        Some(Node::Textbox { message: "models.byok.key.placeholder", value, .. }) if value == "••••••"
    ));
    assert!(!drawn_text(&open).contains("sk-") && !drawn_text(&open).contains("秘密"));
    let others = CustomProviderField::ALL.into_iter().filter(|field| *field != CustomProviderField::ApiKey);
    assert!(others.into_iter().all(|field| tree.find(field.key()).is_none()));
    assert!(tree.find("models/custom-form").is_none() && tree.find("models/custom-add").is_some());

    let (save, cancel) = (UiIntent::Command("models.byok.save"), UiIntent::Command("models.custom.cancel"));
    assert_eq!(picker_intent_action(&open, save), Some(PickerAction::SaveByokKey));
    assert_eq!(picker_intent_action(&open, cancel), Some(PickerAction::CancelCustomProvider));
    assert_eq!(picker_intent_action(&open, UiIntent::Command("models.custom.save")), None, "it saves no endpoint");
    let endpoint = PickerProps { form: Some(editing_lab()), ..props() };
    for props in [&props(), &endpoint] {
        assert_eq!(picker_intent_action(props, save), None, "no key form is open");
    }

    let saving = PickerProps { form: Some(CustomProviderForm { saving: Some(1), ..form.clone() }), ..props() };
    assert_eq!(picker_intent_action(&saving, save), None, "it is on its way");
    assert!(matches!(view_picker(&saving).find("models/byok-save"), Some(Node::Button { enabled: false, .. })));
    for problem in [FormProblem::Refused(CustomProviderField::ApiKey), NOT_SAVED, FormProblem::Unconfirmed] {
        let mut refused = CustomProviderForm { problem: Some(problem.clone()), ..form.clone() };
        assert!(view_form(&refused).find("models/custom-problem").is_some(), "{problem:?}");
        refused.set_text(CustomProviderField::ApiKey, String::from("sk-2"));
        assert!(view_form(&refused).find("models/custom-problem").is_none(), "{problem:?}");
    }
}

#[test]
fn a_blocked_send_offers_its_recovery_once_whether_or_not_the_picker_is_open() {
    let reason = SendBlockReason::Selected(SelectedInvalidReason::NeedsCredit);
    let open = crate::ViewProps {
        notice: Some(crate::SendNotice::Blocked(reason)),
        recovery: Some(RecoveryLink::OpenAccount),
        picker: Some(PickerProps { send_block: Some(reason), recovery: Some(RecoveryLink::OpenAccount), ..props() }),
        ..page()
    };
    let tree = crate::view(&open);
    assert_eq!(tree.validate(), Ok(()));
    assert!(tree.find("models/picker-recovery").is_some() && tree.find("models/recovery").is_none());
    let closed = crate::ViewProps { picker_open: false, picker: None, ..open.clone() };
    assert!(matches!(
        crate::view(&closed).find("models/recovery"),
        Some(Node::Button { command: "account.open", enabled: true, .. })
    ));
    for quiet in [
        crate::ViewProps { recovery: None, ..closed.clone() },
        crate::ViewProps { notice: None, ..closed.clone() },
        crate::ViewProps { notice: Some(crate::SendNotice::EngineOffline), ..closed },
    ] {
        assert!(crate::view(&quiet).find("models/recovery").is_none(), "{:?}", quiet.notice);
    }
}

#[test]
fn the_composer_page_embeds_one_picker_under_its_toggle_in_place_of_the_plain_lists() {
    let page = page();
    let tree = crate::view(&page);
    assert_eq!(tree.validate(), Ok(()));
    assert_eq!(I18nCatalog::new(Locale::ZhCn).missing_keys(&tree), Vec::<&str>::new());
    let Node::Column { children, .. } = &tree else { panic!("page root is a column") };
    assert!(matches!(children.first(), Some(Node::Button { key: "models/picker", .. })));
    assert!(
        matches!(children.get(1), Some(Node::Column { key: "models/picker-root", .. })),
        "the picker follows its toggle"
    );
    assert!(tree.find(SEARCH_KEY).is_some());
    assert!(tree.find("models/list-byok").is_none(), "the plain lists are not drawn next to the picker");

    let closed = crate::ViewProps { picker_open: false, ..page.clone() };
    let tree = crate::view(&closed);
    assert!(tree.find("models/picker-root").is_none(), "a closed picker draws nothing");
    let plain = crate::ViewProps { picker: None, ..page };
    let tree = crate::view(&plain);
    assert!(tree.find("models/picker-root").is_none(), "without a picker the plain lists are drawn");
}

/// A save nobody confirmed is not a save that failed: only the second can simply be pressed again.
#[test]
fn a_form_tells_a_save_that_failed_from_one_nobody_confirmed() {
    let said = |form: CustomProviderForm, problem| {
        let form = CustomProviderForm { problem: Some(problem), ..form };
        match view_form(&form).find("models/custom-problem") {
            Some(Node::Alert { message, .. }) => *message,
            other => panic!("{other:?}"),
        }
    };
    for form in [editing_lab(), key_of("deepseek")] {
        let [failed, unconfirmed] = [NOT_SAVED, FormProblem::Unconfirmed].map(|problem| said(form.clone(), problem));
        assert_eq!(failed, Message::AppKeychainUnavailable.key());
        assert_ne!(unconfirmed, failed);
    }
    assert_eq!(said(editing_lab(), FormProblem::Unconfirmed), Message::ModelsCustomUnconfirmed.key());
}

/// Only the repair helps a damaged endpoint file. It is offered beside the reason, also under an open form.
#[test]
fn a_damaged_endpoint_file_is_named_with_its_repair_beside_it() {
    let sound = view_picker(&props());
    assert!(sound.find("models/custom-damaged").is_none() && sound.find("models/custom-repair").is_none());
    for form in [None, Some(CustomProviderForm::default())] {
        let props = PickerProps { is_custom_damaged: true, form, ..props() };
        let mut rt = runtime(&props, Locale::ZhCn);
        assert_eq!(element(&rt, "models/custom-damaged").role, "alert");
        let intent = press(&mut rt, "models/custom-repair").unwrap();
        assert_eq!(picker_intent_action(&props, intent), Some(PickerAction::RepairCustomProviders));
    }
}
