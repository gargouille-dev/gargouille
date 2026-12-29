//! What the user can ask the app for from anywhere, whichever layer asks: the keymap binds their
//! keys, the workspace does them.

gpui_kit::actions!(
    gargouille,
    [
        /// Quits the app.
        Quit,
        /// Opens the settings.
        OpenSettings,
        /// Checks for a newer version, or says how this copy is updated.
        CheckForUpdates,
        /// Restarts into the version downloaded, once the user agrees while agents work.
        RestartToUpdate,
        /// Shows the Inbox place.
        ShowInbox,
        /// Shows the Agents place.
        ShowAgents,
        /// Shows the Views place.
        ShowViews,
        /// Activates the next tab.
        NextTab,
        /// Activates the previous tab.
        PreviousTab,
        /// Closes the active tab.
        CloseTab,
        /// Collapses the side panel, or shows it collapsed.
        ToggleSidePanel,
        /// Starts a new session, in the form that asks where and with which agent.
        NewSession,
        /// Puts the focus in the inbox's search, opened if it was not, its text selected: while
        /// the inbox is shown.
        SearchInbox
    ]
);

/// The key context of the main window, where its shortcuts apply.
pub(crate) const WORKSPACE: &str = "Workspace";
