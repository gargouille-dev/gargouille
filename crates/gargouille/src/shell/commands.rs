//! The app's commands, in one list: what the command palette runs, each with the keys the keymap
//! binds to it, and the places' shortcuts that the centre lists while nothing is open.

use gargouille_ui::IconName;
use gargouille_update::Updates;
use gpui_kit::{Action, App, Context, KeyContext, Keystroke, SharedString, Window};

use super::{OpenTab, Place, Shell, SidePanelCollapsed};
use crate::common::actions::{
    CheckForUpdates, CloseTab, NewSession, NextTab, OpenSettings, PreviousTab, Quit, SearchInbox, ToggleSidePanel,
    WORKSPACE,
};
use crate::text;

/// What a command does.
pub(crate) enum Run {
    /// Dispatches an action of the app, as its keys do.
    Action(Box<dyn Action>),
    /// Does what a button of the open item's panel does, by its id
    /// ([`ItemPanel::commands`](crate::parts::item::ItemPanel::commands)).
    Item(SharedString),
}

/// A command: its words, its icon, the keys that do it anywhere, what it does.
pub(crate) struct Command {
    /// What it does, in a few words: "Go to the inbox".
    pub(crate) title: SharedString,
    /// Where it belongs: "Places", the open tab's item.
    pub(crate) detail: SharedString,
    /// Its name for assistive technology: its title, and the item it acts on.
    pub(crate) label: SharedString,
    pub(crate) icon: IconName,
    /// The keys bound to it in the main window, when some are.
    pub(crate) keys: Option<Keystroke>,
    /// The short name the centre lists it by, for one of the [main shortcuts](main_shortcuts):
    /// "Inbox", "Settings".
    pub(crate) listed: Option<SharedString>,
    pub(crate) run: Run,
}

impl Command {
    /// The app's command dispatching `action`, with the keys bound to it.
    fn app(title: SharedString, detail: SharedString, icon: IconName, action: &dyn Action, window: &Window) -> Self {
        Self {
            label: title.clone(),
            title,
            detail,
            icon,
            keys: keys_of(window, action),
            listed: None,
            run: Run::Action(action.boxed_clone()),
        }
    }
}

/// The keys the keymap binds to `action` in the main window: of its bindings, the one of highest
/// precedence that is a single keystroke (a chord can't be shown as one); none when it has none.
pub(crate) fn keys_of(window: &Window, action: &dyn Action) -> Option<Keystroke> {
    let mut workspace = KeyContext::default();
    workspace.add(WORKSPACE);
    window
        .bindings_for_action_in_context(action, workspace)
        .into_iter()
        .rev()
        .find_map(|binding| match binding.keystrokes() {
            [keys] => Some(keys.inner().clone()),
            _ => None,
        })
}

impl Shell {
    /// The commands, in the palette's order: the app's (the rail's places in its order, the
    /// settings, the inbox's search while it is shown, a new session, the side panel, the tabs while some are
    /// open, quitting), then what the open item
    /// can do now. The first is never a write: Enter at once only goes somewhere.
    pub(crate) fn commands(&self, window: &Window, cx: &App) -> Vec<Command> {
        let mut commands = Vec::new();
        for place in Place::ALL {
            let mut command = Command::app(
                text(&format!("command.place.{}", place.id())),
                text("command.group.places"),
                place.icon(),
                place.action(),
                window,
            );
            command.listed = Some(place.name());
            commands.push(command);
        }
        commands.push(Command {
            listed: Some(text("settings.title")),
            ..Command::app(
                text("command.settings"),
                text("command.group.window"),
                IconName::Settings,
                &OpenSettings,
                window,
            )
        });
        // The inbox shown: its search, as its keys do.
        if self.place == Place::Inbox {
            commands.push(Command::app(
                text("command.inbox.search"),
                text("command.group.inbox"),
                IconName::Search,
                &SearchInbox,
                window,
            ));
        }
        commands.push(Command::app(
            text("command.new_session"),
            text("command.group.agents"),
            IconName::MessageSquarePlus,
            &NewSession,
            window,
        ));
        let side_panel = if SidePanelCollapsed::get(cx) {
            "command.side_panel.show"
        } else {
            "command.side_panel.hide"
        };
        commands.push(Command::app(
            text(side_panel),
            text("command.group.window"),
            IconName::PanelLeft,
            &ToggleSidePanel,
            window,
        ));
        let tabs = text("command.group.tabs");
        // Another tab to go to.
        if self.tabs.len() > 1 {
            commands.extend([
                Command::app(
                    text("command.tab.next"),
                    tabs.clone(),
                    IconName::ChevronRight,
                    &NextTab,
                    window,
                ),
                Command::app(
                    text("command.tab.previous"),
                    tabs.clone(),
                    IconName::ChevronLeft,
                    &PreviousTab,
                    window,
                ),
            ]);
        }
        if self.tabs.active().is_some() {
            commands.push(Command::app(
                text("command.tab.close"),
                tabs,
                IconName::Close,
                &CloseTab,
                window,
            ));
        }
        if self.setup.updates != Updates::Itself {
            commands.push(Command::app(
                text("update.check"),
                text("app.name"),
                IconName::Repeat,
                &CheckForUpdates,
                window,
            ));
        }
        commands.push(Command::app(
            text("menu.quit"),
            text("app.name"),
            IconName::Power,
            &Quit,
            window,
        ));
        commands.extend(self.item_commands(cx));
        commands
    }

    /// What the open tab's item can do now, as its panel's buttons offer it.
    fn item_commands(&self, cx: &App) -> Vec<Command> {
        let Some(OpenTab::Item(tab)) = self.tabs.active() else {
            return Vec::new();
        };
        let reference = self.bridge.read(cx).engine().reference(&tab.key);
        let detail: SharedString = rust_i18n::t!("command.group.item", reference = reference)
            .into_owned()
            .into();
        tab.panel
            .read(cx)
            .commands()
            .into_iter()
            .map(|(id, title)| Command {
                label: format!("{title}, {reference}").into(),
                title,
                detail: detail.clone(),
                icon: if id == crate::parts::item::DONE {
                    IconName::CircleCheck
                } else {
                    IconName::ArrowRight
                },
                keys: None,
                listed: None,
                run: Run::Item(id),
            })
            .collect()
    }

    /// Does command `id` of the open tab's item, as its button does.
    pub(crate) fn run_item_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenTab::Item(tab)) = self.tabs.active() {
            tab.panel.update(cx, |panel, cx| panel.run_command(id, window, cx));
        }
    }
}

/// The main shortcuts, each a label and its keys: the places', in the rail's order, and the
/// settings', by the names `commands` list them; one whose action has no keys is left out.
pub(super) fn main_shortcuts(commands: &[Command]) -> Vec<(SharedString, Keystroke)> {
    commands
        .iter()
        .filter_map(|command| Some((command.listed.clone()?, command.keys.clone()?)))
        .collect()
}
