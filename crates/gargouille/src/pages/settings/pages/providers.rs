//! The AI providers in the settings: the page listing them ([`ProvidersPage`]), over what is known
//! of them (`state::ProvidersStore`), and the dialog adding or editing one.

mod dialogs;
mod model_select;
mod providers_page;
mod words;

pub(in crate::pages::settings) use self::providers_page::{ProvidersPage, settings_of as providers_settings};
