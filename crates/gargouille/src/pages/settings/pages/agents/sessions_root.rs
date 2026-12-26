//! Where new sessions' folders are made (`settings.toml`'s `[sessions] root`), on the Agents
//! page: a row saying where, its pencil opening a dialog that changes it. A session started with
//! several items chosen together gets a new empty folder there.

use std::path::{Path, PathBuf};

use gargouille_ui::tokens::{ControlSize, Space};
use gargouille_ui::{
    Button, ButtonVariant, Dialog, Field, FoundState, IconName, Input, InputState, ItemGroup, open_dialog,
};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window};

use crate::config::app_settings::default_sessions_root;
use crate::config::shared_settings::SharedSettings;
use crate::pages::settings::components::{column, file_refused, form_section, surface};
use crate::pages::settings::setting::Setting;
use crate::text;

/// Makes `root` where new sessions' folders are made (`None`: the default), written to
/// `settings.toml`. It holds for this run even when the file cannot be written; why it was not is
/// the error.
fn set_root(settings: &Entity<SharedSettings>, root: Option<PathBuf>, cx: &mut App) -> Result<(), SharedString> {
    settings.update(cx, |shared, cx| {
        shared.set_sessions_root(root, cx).map_err(|error| {
            tracing::warn!("cannot write {}: {error}", shared.file().path().display());
            rust_i18n::t!("settings.sessions.root.unwritten", error = error.to_string())
                .into_owned()
                .into()
        })
    })
}

const ROOT: Setting = Setting::new(
    "sessions-root",
    "settings.sessions.root",
    "settings.sessions.root.words",
);

/// The Agents page's settings.
pub(in crate::pages::settings) const SETTINGS: [Setting; 1] = [ROOT];

/// The Agents page's Sessions section: where new sessions' folders are made, in the data
/// directory `data` unless `settings` say elsewhere.
pub(super) fn sessions_section(
    settings: &Entity<SharedSettings>,
    data: &Path,
    found: &Entity<FoundState>,
    cx: &App,
) -> AnyElement {
    let shared = settings.read(cx);
    let (settings, data) = (settings.clone(), data.to_owned());
    let row = ROOT
        .row(found)
        .value(shared.settings().sessions_root(&data).display().to_string())
        .description(text("settings.sessions.root.row"))
        .action(
            Button::icon(
                "sessions-root-edit",
                IconName::Pencil,
                text("settings.sessions.root.edit"),
            )
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .on_click(move |_, window, cx| edit_root(&settings, &data, window, cx)),
        );
    let rows = ItemGroup::new("sessions-rows", text("settings.sessions")).item(row);
    form_section(
        "sessions-section",
        text("settings.sessions"),
        column()
            .gap(Space::Sm)
            .child(surface("sessions", text("settings.sessions"), rows, cx))
            .children(file_refused("sessions-file-refused", shared.file())),
    )
}

/// The dialog changing where new sessions' folders are made: the path, what was wrong with it.
struct RootForm {
    settings: Entity<SharedSettings>,
    /// Where they are made when `settings.toml` does not say.
    default: PathBuf,
    path: Entity<InputState>,
    error: Option<SharedString>,
}

impl RootForm {
    /// Saves the path written (empty: the default); whether it was.
    fn save(&mut self, cx: &mut Context<Self>) -> bool {
        let written = self.path.read(cx).value().trim().to_owned();
        let root = (!written.is_empty()).then(|| PathBuf::from(written));
        if root.as_ref().is_some_and(|root| !root.is_absolute()) {
            self.error = Some(text("settings.sessions.root.not_absolute"));
            cx.notify();
            return false;
        }
        // The default written out is the default: no key.
        let root = root.filter(|root| *root != self.default);
        match set_root(&self.settings, root, cx) {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                false
            }
        }
    }
}

/// Opens the dialog changing where new sessions' folders are made, the path as it is now in its
/// field.
fn edit_root(settings: &Entity<SharedSettings>, data: &Path, window: &mut Window, cx: &mut App) {
    let now = settings.read(cx).settings().sessions_root(data);
    let default = default_sessions_root(data);
    let path = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(now.display().to_string())
            .placeholder(default.display().to_string())
    });
    let form = cx.new(|_| RootForm {
        settings: settings.clone(),
        default: default.clone(),
        path: path.clone(),
        error: None,
    });
    let description: SharedString = rust_i18n::t!(
        "settings.sessions.root.field.description",
        path = default.display().to_string()
    )
    .into_owned()
    .into();
    open_dialog(window, cx, move |_, _| {
        let (body, save, description) = (form.clone(), form.clone(), description.clone());
        Dialog::new(text("settings.sessions.root.dialog"))
            .description(text("settings.sessions.root.description"))
            .body(move |_, cx| {
                let form = body.read(cx);
                Field::new("sessions-root-field", text("settings.sessions.root"))
                    .description(description.clone())
                    .error(form.error.clone())
                    .control(Input::new(
                        "sessions-root-input",
                        &form.path,
                        text("settings.sessions.root"),
                    ))
                    .into_any_element()
            })
            .action(text("dialog.cancel"), false, |_, _, _| {})
            .checked_action(text("settings.sessions.root.save"), true, move |_, window, cx| {
                let saved = save.update(cx, |form, cx| form.save(cx));
                // Not saved, the form says why.
                window.refresh();
                saved
            })
    });
    path.update(cx, |path, cx| path.focus(window, cx));
}
