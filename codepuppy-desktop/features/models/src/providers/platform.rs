//! What the platform offers, as a table: how much a model takes in and gives out, whether it reads images and
//! what it costs beside the others.

use codepuppy_ui::components::{
    Badge, BadgeLook, Button, DataCell, DataColumn, DataTable, Glyph, Ink, InlineNotice, Mark, SearchField,
    SettingGroup, Stack, Text,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, Tone, nodes};

/// Key of the search; the shell routes typed text to it while focused.
pub const PLATFORM_SEARCH_KEY: &str = "models/platform-search";
pub(super) const CLEAR_SEARCH_COMMAND: &str = "models.providers.clear-search";
pub(super) const RETRY_COMMAND: &str = "models.providers.read-lists";

const SEARCH_WIDTH: u16 = 180;
/// Instead of a price nobody told, and of what a model cannot do.
const NOTHING: &str = "—";

/// What a model costs, as a multiple of the one the others are measured by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceView {
    pub shown: String,
    /// What it is sorted by: tenths of the multiple for what goes in.
    pub tenths: i64,
}

/// One model of the platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformModelRow {
    pub id: String,
    pub name: String,
    /// The vendor its mark is of.
    pub brand: String,
    /// How much it takes in and gives out, as tokens and in words.
    pub context: (u64, String),
    pub output: (u64, String),
    pub reads_images: bool,
    pub price: Option<PriceView>,
    /// The others are measured by it.
    pub is_basis: bool,
}

impl PlatformModelRow {
    fn matches(&self, needle: &str) -> bool {
        [&self.name, &self.id].into_iter().any(|text| text.to_lowercase().contains(needle))
    }
}

/// Why the list did not come when it was last asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListTrouble {
    /// Without a list of an earlier time: why there is none. With one: from when it is.
    pub says: ChoiceLabel,
    /// It is being asked for again.
    pub is_asking: bool,
}

/// What the platform offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlatformProps {
    /// What the window typed into the search, verbatim.
    pub query: String,
    /// `None` until the platform said it once.
    pub models: Option<Vec<PlatformModelRow>>,
    /// What goes in costs another multiple than what comes out, of some model.
    pub is_price_split: bool,
    pub trouble: Option<ListTrouble>,
}

impl PlatformProps {
    /// Says that the list did not come, or what it lacks.
    fn notice(&self) -> Option<Node> {
        let Some(trouble) = &self.trouble else {
            let words = Message::ProvidersNoPrices;
            return self
                .models
                .is_none()
                .then(|| InlineNotice::new("models/platform-no-prices", Tone::Warning, words).into());
        };
        let retry = Button::new("models/platform-retry", Message::CommonRetry).sm().icon(IconName::Refresh);
        let retry = nodes![retry.busy(trouble.is_asking).press(RETRY_COMMAND)];
        let tone = if self.models.is_none() { Tone::Warning } else { Tone::Neutral };
        let notice = InlineNotice::new("models/platform-failed", tone, trouble.says.clone());
        Some(notice.title(Message::ProvidersPlatformFailed).actions(retry).into())
    }

    fn table(&self) -> Node {
        let models = self.models.as_deref().unwrap_or_default();
        let has_vision = models.iter().any(|model| model.reads_images);
        let price = if self.is_price_split { Message::ProvidersPrices } else { Message::ProvidersPrice };
        let number = |head: Message| DataColumn::new(head).end().sortable();
        let columns = [
            Some(DataColumn::new(Message::ProvidersModel).sortable()),
            Some(number(Message::ProvidersContext)),
            Some(number(Message::ProvidersOutput)),
            has_vision.then(|| DataColumn::new(Message::ProvidersVision)),
            Some(number(price)),
        ];
        let table = DataTable::new("models/platform", Message::ProvidersPlatform, columns.into_iter().flatten());
        let needle = self.query.trim().to_lowercase();
        let shown = models.iter().filter(|model| needle.is_empty() || model.matches(&needle));
        shown
            .fold(table.dense(), |table, model| {
                let key = |part: &str| format!("models/platform/{}:{part}", model.id);
                let mut name = nodes![
                    Glyph::new(key("mark"), Mark::Provider(model.brand.clone())).ink(Ink::Primary),
                    Text::new(key("name"), model.name.clone()).one_line(),
                ];
                if model.is_basis {
                    let basis = Badge::new(key("basis"), Message::ProvidersPriceBasis).look(BadgeLook::Outline);
                    name.push(basis.into());
                }
                let name = Stack::row(key("model")).gap(8).children(name);
                let nothing = |part: &str| Text::new(key(part), NOTHING.to_owned()).muted();
                let size = |(tokens, words): &(u64, String)| {
                    DataCell::new(words.clone()).sort_by(i64::try_from(*tokens).unwrap_or(i64::MAX))
                };
                let vision = has_vision.then(|| {
                    DataCell::nodes(if model.reads_images {
                        let check = Glyph::new(key("vision"), IconName::Check).size(14);
                        nodes![check.label(Message::ProvidersSeesImages)]
                    } else {
                        nodes![nothing("vision")]
                    })
                });
                let price = match &model.price {
                    Some(price) => DataCell::new(price.shown.clone()).sort_by(price.tenths),
                    None => DataCell::nodes(nodes![nothing("price")]),
                };
                let cells = [
                    Some(DataCell::nodes(nodes![name]).sort_by(model.name.clone())),
                    Some(size(&model.context)),
                    Some(size(&model.output)),
                    vision,
                    Some(price),
                ];
                table.row(cells.into_iter().flatten())
            })
            .into()
    }

    pub(super) fn view(&self) -> Node {
        let search = SearchField::new(PLATFORM_SEARCH_KEY, Message::ModelsSearchLabel, self.query.clone())
            .placeholder(Message::ModelsSearchLabel)
            .width(SEARCH_WIDTH)
            .clear(CLEAR_SEARCH_COMMAND);
        SettingGroup::new("models/platform-card", Message::ProvidersPlatform)
            .bare()
            .actions(nodes![search])
            .children(self.notice().into_iter().chain([self.table()]).collect())
            .into()
    }
}
