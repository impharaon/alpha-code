//! The text fields that are keyed by their number on the page. After a package or the catalog changed another one may
//! stand under the same key, so what is typed goes by what the field is of.

use super::cloud_task::{CloudTaskId, cloud_task_field, cloud_task_input};
use super::*;

/// What a text field that is keyed by its number is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NumberedField {
    /// The option of that key of an installed package.
    Option(ItemRef, String),
    /// The field of that name of the form of a task in the cloud.
    Task(CloudTaskId, String),
}

impl ViewProps {
    /// The fields the dialog of the options has, in their order.
    fn option_fields(&self) -> impl Iterator<Item = NumberedField> {
        let item = match &self.shown {
            Shown::Package(item) if self.dialog == Some(PageDialog::Options) => Some(item),
            _ => None,
        };
        item.into_iter()
            .flat_map(|item| self.options.iter().map(|row| NumberedField::Option(item.clone(), row.key.clone())))
    }

    /// The fields the forms for tasks have, in their order.
    fn task_fields(&self) -> impl Iterator<Item = Option<NumberedField>> {
        let named = |task: &cloud_task::CloudTaskView, name: &str| {
            task.id.clone().map(|task| NumberedField::Task(task, name.to_owned()))
        };
        self.cloud_tasks.iter().flat_map(move |task| task.fields.iter().map(move |field| named(task, &field.name)))
    }

    /// What the numbered field keyed `key` is of on this page.
    pub fn field_at(&self, key: &str) -> Option<NumberedField> {
        let option = option_field(key).and_then(|at| self.option_fields().nth(at));
        option.or_else(|| self.task_fields().nth(cloud_task_field(key)?)?)
    }

    /// The key `field` has on this page, if it has that field.
    pub fn key_of(&self, field: &NumberedField) -> Option<&'static str> {
        let option = self.option_fields().position(|own| own == *field).map(option_input);
        option.or_else(|| self.task_fields().position(|own| own.as_ref() == Some(field)).map(cloud_task_input))
    }
}
