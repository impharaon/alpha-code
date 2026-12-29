//! What a search finds outside the catalog, under what the page itself has that fits (`plugin-source-results.tsx`): how
//! far the marketplaces, npm and the MCP registry are, which of them did not answer, and what the others have.

use std::sync::Arc;

use codepuppy_ui::components::{Button, CatalogCard, InlineNotice, Rows, Text, TextSize};
use codepuppy_ui::{IconName, Tone};

use super::*;

/// The button that asks those that did not answer once more.
pub(crate) const SEARCH_AGAIN: &str = "customization.found.again";
/// The lists a press on a hit, on 诊断 and on what that says is a choice of.
const TAKE: &str = "customization/found-take";
const DIAGNOSE: &str = "customization/found-diagnose";
const COPY: &str = "customization/found-copy";

/// The key of the row of the hit `id`; its button has it with `:add` after it.
pub fn hit_key(id: &str) -> String {
    format!("customization/hit/{id}")
}

/// The key of what is said of the source at `source` that did not answer. Its buttons have it with `:diagnose`, `:again`
/// and `:copy` after it.
pub fn source_failure_key(source: usize) -> String {
    format!("customization/source-failure/{source}")
}

/// An extension one of them has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsideHit {
    /// By which it is asked for.
    pub id: String,
    pub offer: SourceOffer,
    /// Who publishes it, what it is and whether that runs in the cloud, as far as its source says.
    pub publisher: Option<String>,
    pub kind: Option<Message>,
    pub is_hosted: Option<bool>,
    /// What it is given before it can be used.
    pub needs_sign_in: bool,
    pub needs_key: bool,
}

impl OutsideHit {
    /// All that is known of it, in one line, and what it is for.
    pub fn about(&self, say: &I18nCatalog) -> String {
        let place = self.is_hosted.map(|is_hosted| match is_hosted {
            true => Message::AutomationPlaceCloud,
            false => Message::AutomationPlaceLocal,
        });
        let sign_in = self.needs_sign_in.then_some(Message::CustomizationWordSignIn);
        let key = self.needs_key.then_some(Message::CustomizationNeedsKey);
        let known = [self.kind, place, sign_in, key].into_iter().flatten().map(|words| say.text(words));
        let all = self.publisher.as_deref().into_iter().chain(known).chain([self.offer.description.as_str()]);
        all.filter(|words| !words.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

/// One that did not say all it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFailure {
    /// Its place among them.
    pub source: usize,
    pub from: Message,
    /// How far asking it went, and what is said of that.
    pub stage: Message,
    pub why: Message,
    /// What else is known of it, and of when that is.
    pub detail: String,
    pub at: String,
    /// The number by which whoever they tell of it finds it.
    pub reference: String,
    /// The user looks into it.
    pub is_open: bool,
    pub is_copied: bool,
}

impl SourceFailure {
    /// All that is known of it, for whoever looks into it.
    pub fn diagnosis(&self, say: &I18nCatalog) -> String {
        let known = [say.text(self.from), say.text(self.stage), &self.detail, &self.at, &self.reference];
        let mut known = known.into_iter();
        let words = say.text(Message::CustomizationDiagnosis).split("{}");
        words.flat_map(|words| [words, known.next().unwrap_or_default()]).collect()
    }
}

/// What came so far of looking for [`ViewProps::search`] outside the catalog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutsideView {
    pub is_asking: bool,
    /// What is on its way did not come before.
    pub is_again: bool,
    /// Every one of them said all it has.
    pub is_whole: bool,
    pub failed: Vec<SourceFailure>,
    /// What is neither installed nor in the catalog.
    pub hits: Arc<[OutsideHit]>,
    /// Those that are, by their places in [`ViewProps::installed`] and [`ViewProps::offers`].
    pub installed: Vec<usize>,
    pub offered: Vec<usize>,
}

fn row(say: I18nCatalog, at: usize, hit: &OutsideHit) -> Node {
    let offer = SourceOffer { description: hit.about(&say), ..hit.offer.clone() };
    sources::offered(say, &hit_key(&hit.id), &offer, (TAKE, at).into()).into()
}

/// What `failed` says of itself, and what can be done about it.
fn failure(say: &I18nCatalog, failed: &SourceFailure, is_asking: bool) -> Node {
    let SourceFailure { source, from, why, is_open, is_copied, .. } = failed;
    let key = source_failure_key(*source);
    let label = if *is_open { Message::CustomizationDiagnoseHide } else { Message::CustomizationDiagnose };
    let diagnose = Button::ghost(format!("{key}:diagnose"), label).xs().press((DIAGNOSE, *source));
    let again = Button::new(format!("{key}:again"), Message::CustomizationSearchAgain).xs().icon(IconName::Refresh);
    let known = is_open.then(|| failed.diagnosis(say)).into_iter().flat_map(|diagnosis| {
        let (label, icon) = if *is_copied {
            (Message::CustomizationDiagnosisCopied, IconName::Check)
        } else {
            (Message::CustomizationDiagnosisCopy, IconName::Copy)
        };
        let copy = Button::ghost(format!("{key}:copy"), label).xs().icon(icon).press((COPY, *source));
        nodes![Text::new(format!("{key}:diagnosis"), diagnosis).size(TextSize::Small).muted(), copy]
    });
    let notice = InlineNotice::new(key.clone(), Tone::Warning, *why).title(*from).children(known.collect());
    notice.actions(nodes![diagnose, again.enabled(!is_asking).press(SEARCH_AGAIN)]).into()
}

/// What is said of it, under so many `own` things of the page itself that fit.
pub(crate) fn view(props: &ViewProps, own: usize) -> Vec<Node> {
    let (say, outside) = (props.catalog_of(), &props.outside);
    let line = |key: &str, words: String| Text::new(key.to_owned(), words).size(TextSize::Small).muted().into();
    let looks = outside.is_asking.then(|| {
        let words = if outside.is_again {
            say.text(Message::CustomizationSearchesAgain).to_owned()
        } else {
            say.filled(Message::InstallCardSearches, props.search.trim())
        };
        line("customization/found-asking", words)
    });
    let count = own + outside.hits.len();
    let title = say.filled(Message::CustomizationFound, &count.to_string());
    let title = Text::new("customization/found-count", title).size(TextSize::Caption).muted();
    let is_nothing = count == 0 && outside.is_whole;
    let nothing = || line("customization/found-none", say.text(Message::CustomizationNoneFound).to_owned());
    let hits = (!outside.hits.is_empty()).then(|| {
        let hits = Arc::clone(&outside.hits);
        let rows = Rows::new(hits.len(), move |at| row(say, at, &hits[at]));
        CatalogCard::of_rows("customization/found-outside", props.channel.search(), rows).into()
    });
    let failed = outside.failed.iter().map(|failed| failure(&say, failed, outside.is_asking));
    let said = looks.into_iter().chain(failed).chain([title.into()]);
    said.chain(is_nothing.then(nothing)).chain(hits).collect()
}

pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let OutsideView { is_asking, failed, hits, .. } = &props.outside;
    let of = |source: usize| failed.iter().find(|failed| failed.source == source);
    match intent {
        UiIntent::Command(SEARCH_AGAIN) => (!is_asking && !failed.is_empty()).then_some(FeatureAction::SearchAgain),
        UiIntent::Choose { listbox: TAKE, index } => {
            let hit = hits.get(index).filter(|hit| !hit.offer.is_busy)?;
            Some(FeatureAction::AddFound(hit.id.clone()))
        }
        UiIntent::Choose { listbox: DIAGNOSE, index } => of(index).map(|_| FeatureAction::Diagnose(index)),
        UiIntent::Choose { listbox: COPY, index } => {
            let failed = of(index).filter(|failed| failed.is_open)?;
            Some(FeatureAction::CopyDiagnosis { source: index, text: failed.diagnosis(&props.catalog_of()) })
        }
        _ => None,
    }
}
