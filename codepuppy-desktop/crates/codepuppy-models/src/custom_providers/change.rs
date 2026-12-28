//! One endpoint the user typed, brought together with what was stored since they read it. Whatever only one of the
//! two changed is kept; a part both changed, each in its own way, is for the user to look at.

use codepuppy_contracts::storage::joined;

use super::{CustomModelEntryV1, CustomProviderEdit, CustomProviderEntryV1, CustomProviderError, CustomProvidersV1};

/// A part of an endpoint that is changed by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndpointPart {
    Name,
    Protocol,
    BaseUrl,
    Models,
    /// Which of its models read images.
    Images,
}

/// A field of an own-service form, each carrying its own monotonic revision once touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndpointField {
    Id,
    Part(EndpointPart),
    ApiKey,
}

/// Per-field monotonic touch revisions of an own-service form, kept separate from baseline divergence (`dirty`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EndpointRevisions {
    next: u64,
    id: u64,
    name: u64,
    protocol: u64,
    base_url: u64,
    models: u64,
    images: u64,
    api_key: u64,
    dirty: u8,
}

impl EndpointRevisions {
    pub const fn new() -> Self {
        Self { next: 0, id: 0, name: 0, protocol: 0, base_url: 0, models: 0, images: 0, api_key: 0, dirty: 0 }
    }

    const fn bit(field: EndpointField) -> u8 {
        match field {
            EndpointField::Id => 1 << 0,
            EndpointField::Part(EndpointPart::Name) => 1 << 1,
            EndpointField::Part(EndpointPart::Protocol) => 1 << 2,
            EndpointField::Part(EndpointPart::BaseUrl) => 1 << 3,
            EndpointField::Part(EndpointPart::Models) => 1 << 4,
            EndpointField::Part(EndpointPart::Images) => 1 << 5,
            EndpointField::ApiKey => 1 << 6,
        }
    }

    /// Updates baseline divergence (`dirty`) for `field` without altering its last input revision.
    pub fn set_dirty(&mut self, field: EndpointField, differs_from_read: bool) {
        let bit = Self::bit(field);
        if differs_from_read {
            self.dirty |= bit;
        } else {
            self.dirty &= !bit;
        }
    }

    /// Records a user edit in `field` with a strictly advancing revision (`> 0`), even when edited back
    /// to the old baseline value, and records whether it currently differs from `read`.
    pub fn record(&mut self, field: EndpointField, differs_from_read: bool) -> u64 {
        self.next += 1;
        let rev = self.next;
        match field {
            EndpointField::Id => self.id = rev,
            EndpointField::Part(EndpointPart::Name) => self.name = rev,
            EndpointField::Part(EndpointPart::Protocol) => self.protocol = rev,
            EndpointField::Part(EndpointPart::BaseUrl) => self.base_url = rev,
            EndpointField::Part(EndpointPart::Models) => self.models = rev,
            EndpointField::Part(EndpointPart::Images) => self.images = rev,
            EndpointField::ApiKey => self.api_key = rev,
        }
        self.set_dirty(field, differs_from_read);
        rev
    }

    /// Records that `field` was touched and returns its new monotonic revision (`> 0`).
    pub fn touch(&mut self, field: EndpointField) -> u64 {
        self.record(field, true)
    }

    /// Monotonic counter of the latest touch in this form (`0` while untouched).
    pub const fn current(&self) -> u64 {
        self.next
    }

    /// Revision of `field` (`0` while nobody touched it).
    pub const fn revision(&self, field: EndpointField) -> u64 {
        match field {
            EndpointField::Id => self.id,
            EndpointField::Part(EndpointPart::Name) => self.name,
            EndpointField::Part(EndpointPart::Protocol) => self.protocol,
            EndpointField::Part(EndpointPart::BaseUrl) => self.base_url,
            EndpointField::Part(EndpointPart::Models) => self.models,
            EndpointField::Part(EndpointPart::Images) => self.images,
            EndpointField::ApiKey => self.api_key,
        }
    }

    /// Whether `part` currently diverges from the form's read baseline.
    pub const fn is_dirty(&self, part: EndpointPart) -> bool {
        (self.dirty & Self::bit(EndpointField::Part(part))) != 0
    }

    /// Whether `part` has had no user input since `pressed_rev` (the moment a save was pressed).
    pub const fn untouched_since(&self, part: EndpointPart, pressed_rev: u64) -> bool {
        self.revision(EndpointField::Part(part)) <= pressed_rev
    }

    /// Whether an external update may fill `part`: not diverging from `read`, and without user input
    /// after an in-flight save (`in_flight_save_at`) of this form.
    pub const fn can_follow_external(&self, part: EndpointPart, in_flight_save_at: Option<u64>) -> bool {
        !self.is_dirty(part)
            && match in_flight_save_at {
                Some(at) => self.untouched_since(part, at),
                None => true,
            }
    }

    /// Whether `part` has not been touched (`revision == 0`), so external updates may fill it.
    pub const fn is_untouched(&self, part: EndpointPart) -> bool {
        self.revision(EndpointField::Part(part)) == 0
    }
}

impl CustomProviderEntryV1 {
    /// Advances parts of a form's read baseline to `now` wherever `allow(part)` holds.
    pub fn follow_allowed(&mut self, now: &Self, allow: impl Fn(EndpointPart) -> bool) {
        if allow(EndpointPart::Name) {
            self.display_name.clone_from(&now.display_name);
        }
        if allow(EndpointPart::Protocol) {
            self.protocol = now.protocol;
        }
        if allow(EndpointPart::BaseUrl) {
            self.base_url.clone_from(&now.base_url);
        }
        match (allow(EndpointPart::Models), allow(EndpointPart::Images)) {
            (true, true) => self.models.clone_from(&now.models),
            (true, false) => {
                self.models = now
                    .models
                    .iter()
                    .map(|m| CustomModelEntryV1 {
                        id: m.id.clone(),
                        image_input: self.model(&m.id).map_or(m.image_input, |old| old.image_input),
                    })
                    .collect();
            }
            (false, true) => {
                for m in &mut self.models {
                    if let Some(updated) = now.model(&m.id) {
                        m.image_input = updated.image_input;
                    }
                }
            }
            (false, false) => {}
        }
    }

    /// Advances untouched (`revision == 0`) parts of a form's read baseline to `now`.
    pub fn follow_untouched(&mut self, now: &Self, revisions: &EndpointRevisions) {
        self.follow_allowed(now, |part| revisions.is_untouched(part));
    }
}

/// Domain draft state of an open own-service form: its read baseline, per-field monotonic
/// input revisions, in-flight save marker `(seq, pressed_rev)`, and external key-change marker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EndpointDraft {
    read: Option<CustomProviderEntryV1>,
    revisions: EndpointRevisions,
    saving_at: Option<(u64, u64)>,
    key_changed_at: Option<u64>,
}

impl EndpointDraft {
    pub const fn over(read: Option<CustomProviderEntryV1>) -> Self {
        Self { read, revisions: EndpointRevisions::new(), saving_at: None, key_changed_at: None }
    }

    pub const fn read(&self) -> Option<&CustomProviderEntryV1> {
        self.read.as_ref()
    }

    pub fn set_read(&mut self, read: Option<CustomProviderEntryV1>) {
        self.read = read;
    }

    pub fn reset_edits(&mut self) {
        (self.revisions, self.saving_at, self.key_changed_at) = (EndpointRevisions::new(), None, None);
    }

    pub fn set_dirty(&mut self, field: EndpointField, differs_from_read: bool) {
        self.revisions.set_dirty(field, differs_from_read);
    }

    /// Synchronizes all 7 dirty flags (`[Id, Name, BaseUrl, Models, ApiKey, Protocol, Images]`) at once.
    pub fn sync_dirty_flags(&mut self, flags: [bool; 7]) {
        const FIELDS: [EndpointField; 7] = [
            EndpointField::Id,
            EndpointField::Part(EndpointPart::Name),
            EndpointField::Part(EndpointPart::BaseUrl),
            EndpointField::Part(EndpointPart::Models),
            EndpointField::ApiKey,
            EndpointField::Part(EndpointPart::Protocol),
            EndpointField::Part(EndpointPart::Images),
        ];
        for (field, differs) in FIELDS.into_iter().zip(flags) {
            self.revisions.set_dirty(field, differs);
        }
    }

    pub fn record(&mut self, field: EndpointField, differs_from_read: bool) {
        self.revisions.record(field, differs_from_read);
    }

    pub fn note_key_changed(&mut self) {
        self.key_changed_at = Some(self.revisions.current());
    }

    /// Whether the user typed a different address before an external key change arrived.
    pub fn typed_address_before_key_change(&self, stored_address: &str, typed_address: &str) -> bool {
        stored_address != typed_address
            && self.key_changed_at.is_some_and(|at| {
                let rev = self.revisions.revision(EndpointField::Part(EndpointPart::BaseUrl));
                rev > 0 && rev <= at
            })
    }

    pub fn begin_save(&mut self, seq: u64) -> u64 {
        let pressed_rev = self.revisions.current();
        self.saving_at = Some((seq, pressed_rev));
        pressed_rev
    }

    pub fn end_save(&mut self, seq: u64) {
        if self.saving_at.is_some_and(|(s, _)| s == seq) {
            self.saving_at = None;
        }
    }

    /// Advances allowed baseline parts to `now` and returns `[Name, Protocol, BaseUrl, Models, Images]` flags.
    pub fn follow_external(&mut self, now: &CustomProviderEntryV1) -> Option<[bool; 5]> {
        let mut read = self.read.clone()?;
        let in_flight = self.saving_at.map(|(_, at)| at);
        let revs = self.revisions;
        let allow = |part| revs.can_follow_external(part, in_flight);
        read.follow_allowed(now, allow);
        self.read = Some(read);
        Some([
            allow(EndpointPart::Name),
            allow(EndpointPart::Protocol),
            allow(EndpointPart::BaseUrl),
            allow(EndpointPart::Models),
            allow(EndpointPart::Images),
        ])
    }

    /// Updates `read` after our own save committed and returns `[Name, Protocol, BaseUrl, Models, Images]`
    /// flags for parts untouched since `pressed_rev`.
    pub fn commit_own_save(&mut self, now: &CustomProviderEntryV1, pressed_rev: u64) -> [bool; 5] {
        self.read = Some(now.clone());
        let revs = self.revisions;
        let allow = |part| revs.untouched_since(part, pressed_rev);
        [
            allow(EndpointPart::Name),
            allow(EndpointPart::Protocol),
            allow(EndpointPart::BaseUrl),
            allow(EndpointPart::Models),
            allow(EndpointPart::Images),
        ]
    }
}

/// An endpoint that was changed in the same parts since the user read it, or is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointClash {
    /// As it is stored; `None` when it was removed.
    pub stored: Option<CustomProviderEntryV1>,
    /// It with every change that was typed: in [`Self::parts`] it says what was typed, if anything was. Typed over
    /// [`Self::stored`], it is the answer to them.
    pub typed: CustomProviderEntryV1,
    pub parts: Vec<EndpointPart>,
}

/// What `part` is by now: what was typed where both changed it, which is noted in `clashes`.
fn settled<T: PartialEq + Clone>(
    clashes: &mut Vec<EndpointPart>,
    part: EndpointPart,
    [read, typed, stored]: [T; 3],
) -> T {
    joined(read, typed.clone(), stored).unwrap_or_else(|| {
        if !clashes.contains(&part) {
            clashes.push(part);
        }
        typed
    })
}

/// `typed`, which was typed over `read`, with what `stored` has of the parts it did not change. The switch and the key
/// are no part of what is typed.
fn over(
    read: &CustomProviderEntryV1,
    typed: &CustomProviderEntryV1,
    stored: &CustomProviderEntryV1,
) -> Result<CustomProviderEntryV1, CustomProviderError> {
    let all = [read, typed, stored];
    let mut parts = Vec::new();
    let display_name = settled(&mut parts, EndpointPart::Name, all.map(|entry| &entry.display_name)).clone();
    let protocol = settled(&mut parts, EndpointPart::Protocol, all.map(|entry| entry.protocol));
    let base_url = settled(&mut parts, EndpointPart::BaseUrl, all.map(|entry| &entry.base_url)).clone();
    let ids = |entry: &'_ CustomProviderEntryV1| entry.models.iter().map(|model| model.id.clone()).collect::<Vec<_>>();
    let ids = settled(&mut parts, EndpointPart::Models, all.map(ids));
    let models = ids.into_iter().map(|id| {
        let sees = all.map(|entry| entry.model(&id).map(|model| model.image_input));
        let [_, typed, stored] = sees;
        // One of the two may not have this model at all.
        let sees = settled(&mut parts, EndpointPart::Images, sees).or(typed).or(stored);
        CustomModelEntryV1 { id, image_input: sees.unwrap_or_default() }
    });
    let models = models.collect();
    let CustomProviderEntryV1 { enabled, has_credential, .. } = *stored;
    let provider_id = typed.provider_id.clone();
    let next = CustomProviderEntryV1 { provider_id, display_name, protocol, base_url, models, enabled, has_credential };
    if parts.is_empty() {
        return Ok(next);
    }
    Err(CustomProviderError::Changed(Box::new(EndpointClash { stored: Some(stored.clone()), typed: next, parts })))
}

impl CustomProvidersV1 {
    /// This list, as it is stored, with `typed`: a new endpoint, or what the user made of the one they `read`.
    pub fn with(
        &self,
        read: Option<&CustomProviderEntryV1>,
        typed: CustomProviderEntryV1,
    ) -> Result<Self, CustomProviderError> {
        let Some(read) = read else { return self.apply(CustomProviderEdit::Add(typed)) };
        let Some(stored) = self.get(&typed.provider_id) else {
            let clash = EndpointClash { stored: None, typed, parts: Vec::new() };
            return Err(CustomProviderError::Changed(Box::new(clash)));
        };
        self.apply(CustomProviderEdit::Replace(over(read, &typed, stored)?))
    }

    /// The same for an endpoint that is saved with a key. The key was given for the address that was typed or read: at
    /// another one, which the endpoint got meanwhile, it is for the user to say whether it goes there.
    pub fn with_its_key(
        &self,
        read: Option<&CustomProviderEntryV1>,
        typed: CustomProviderEntryV1,
    ) -> Result<Self, CustomProviderError> {
        let (id, address) = (typed.provider_id.clone(), typed.base_url.clone());
        let next = self.with(read, typed)?;
        match (self.get(&id), next.get(&id)) {
            (Some(stored), Some(moved)) if moved.base_url != address => {
                let (stored, typed) = (Some(stored.clone()), moved.clone());
                let clash = EndpointClash { stored, typed, parts: vec![EndpointPart::BaseUrl] };
                Err(CustomProviderError::Changed(Box::new(clash)))
            }
            _ => Ok(next),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::models::{ModelId, ProviderId};

    use super::*;
    use crate::catalog_wire::ProviderProtocol;

    fn model(id: &str, image_input: bool) -> CustomModelEntryV1 {
        CustomModelEntryV1 { id: ModelId::new(id).unwrap(), image_input }
    }

    fn lab() -> CustomProviderEntryV1 {
        CustomProviderEntryV1 {
            provider_id: ProviderId::new("lab").unwrap(),
            display_name: String::from("Lab"),
            protocol: ProviderProtocol::OpenAiCompatible,
            base_url: String::from("https://lab.example.com/v1"),
            models: vec![model("small", false), model("large", false)],
            enabled: true,
            has_credential: false,
        }
    }

    fn list(entries: &[CustomProviderEntryV1]) -> CustomProvidersV1 {
        let add = |list: CustomProvidersV1, entry: &CustomProviderEntryV1| {
            list.apply(CustomProviderEdit::Add(entry.clone())).unwrap()
        };
        entries.iter().fold(CustomProvidersV1::default(), add)
    }

    /// What is stored once `typed`, which was typed over [`lab`], is saved over `stored`.
    fn saved(typed: CustomProviderEntryV1, stored: CustomProviderEntryV1) -> CustomProviderEntryV1 {
        list(&[stored]).with(Some(&lab()), typed).unwrap().entries()[0].clone()
    }

    fn clash(refused: Result<CustomProvidersV1, CustomProviderError>) -> EndpointClash {
        let Err(CustomProviderError::Changed(clash)) = refused else { panic!("{refused:?}") };
        *clash
    }

    #[test]
    fn a_part_only_one_of_the_two_changed_is_kept_as_they_have_it() {
        let named = CustomProviderEntryV1 { display_name: String::from("My lab"), ..lab() };
        let moved = CustomProviderEntryV1 { base_url: String::from("https://moved.example.com/v1"), ..lab() };
        let both = CustomProviderEntryV1 { display_name: named.display_name.clone(), ..moved.clone() };
        assert_eq!(saved(named.clone(), moved.clone()), both);
        assert_eq!(saved(moved, named.clone()), both);
        assert_eq!(saved(named.clone(), named.clone()), named, "the same change is no other");
        // The switch and the key are no part of what is typed.
        let off = CustomProviderEntryV1 { enabled: false, has_credential: true, ..lab() };
        let expected = CustomProviderEntryV1 { display_name: named.display_name.clone(), ..off.clone() };
        assert_eq!(saved(named, off), expected);
    }

    #[test]
    fn which_models_read_images_is_joined_for_each_of_them() {
        let small_sees = CustomProviderEntryV1 { models: vec![model("small", true), model("large", false)], ..lab() };
        let large_sees = CustomProviderEntryV1 { models: vec![model("small", false), model("large", true)], ..lab() };
        let more = [model("small", false), model("large", false), model("new", true)];
        let more = CustomProviderEntryV1 { models: more.to_vec(), ..lab() };
        assert_eq!(saved(small_sees.clone(), large_sees).models, [model("small", true), model("large", true)]);
        let all = [model("small", true), model("large", false), model("new", true)];
        assert_eq!(saved(small_sees.clone(), more.clone()).models, all);
        assert_eq!(saved(more, small_sees).models, all);
    }

    #[test]
    fn a_part_both_changed_is_told_and_what_was_typed_over_it_answers_it() {
        let typed = CustomProviderEntryV1 {
            display_name: String::from("My lab"),
            protocol: ProviderProtocol::AnthropicCompatible,
            ..lab()
        };
        let stored = CustomProviderEntryV1 {
            display_name: String::from("Their lab"),
            base_url: String::from("https://moved.example.com/v1"),
            ..lab()
        };
        let list = list(std::slice::from_ref(&stored));
        let clash = clash(list.with(Some(&lab()), typed));
        assert_eq!((&clash.stored, &clash.parts), (&Some(stored.clone()), &vec![EndpointPart::Name]));
        let answer = list.with(clash.stored.as_ref(), clash.typed).unwrap().entries()[0].clone();
        assert_eq!(answer.display_name, "My lab");
        assert_eq!(answer.protocol, ProviderProtocol::AnthropicCompatible);
        assert_eq!(answer.base_url, stored.base_url, "what the other changed alone is still there");
    }

    #[test]
    fn one_that_was_removed_is_told_and_can_be_added_again() {
        let typed = CustomProviderEntryV1 { display_name: String::from("My lab"), ..lab() };
        let empty = CustomProvidersV1::default();
        let clash = clash(empty.with(Some(&lab()), typed.clone()));
        assert_eq!((clash.stored, clash.parts), (None, Vec::new()));
        assert_eq!(empty.with(None, clash.typed).unwrap().entries(), [typed]);
    }

    #[test]
    fn a_new_one_takes_no_id_that_is_stored() {
        let refused = list(&[lab()]).with(None, lab());
        assert!(matches!(refused, Err(CustomProviderError::DuplicateProvider(_))), "{refused:?}");
    }

    #[test]
    fn a_key_goes_to_no_address_the_user_did_not_see() {
        let moved = CustomProviderEntryV1 { base_url: String::from("https://moved.example.com/v1"), ..lab() };
        let named = CustomProviderEntryV1 { display_name: String::from("My lab"), ..lab() };
        let stored = list(std::slice::from_ref(&moved));
        assert!(stored.with(Some(&lab()), named.clone()).is_ok(), "without a key it goes along");
        let clash = clash(stored.with_its_key(Some(&lab()), named.clone()));
        assert_eq!((clash.stored.as_ref(), clash.parts.as_slice()), (Some(&moved), [EndpointPart::BaseUrl].as_slice()));
        let both = CustomProviderEntryV1 { display_name: named.display_name.clone(), ..moved };
        assert_eq!(clash.typed, both, "the form shows the address it has now");
        let answer = stored.with_its_key(clash.stored.as_ref(), clash.typed).unwrap();
        assert_eq!(answer.entries(), [both], "and who saves that means it");
        assert_eq!(list(&[lab()]).with_its_key(Some(&lab()), named.clone()).unwrap().entries(), [named]);
        assert_eq!(list(&[]).with_its_key(None, lab()).unwrap().entries(), [lab()], "a new one");
    }
}
