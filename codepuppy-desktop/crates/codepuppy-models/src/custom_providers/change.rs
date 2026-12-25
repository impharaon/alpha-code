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
