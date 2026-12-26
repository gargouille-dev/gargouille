//! The connections in the settings: the page listing them ([`ConnectionsPage`]) and one's own
//! ([`ConnectionPage`]), over what is known of them (`state::ConnectionsStore`), and their dialogs:
//! adding one, replacing its tokens, adding a feed, removing it.

mod add_connection;
mod add_feed;
mod connection_page;
mod connections_page;
mod remove;
mod sign_in;
mod token;
mod words;

pub(crate) use self::add_connection::add_connection;
pub(in crate::pages::settings) use self::connection_page::{ConnectionPage, settings_of as connection_settings};
pub(in crate::pages::settings) use self::connections_page::ConnectionsPage;
pub(crate) use self::words::feed_about;
