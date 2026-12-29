//! People to mention in a comment (what follows an `@`), searched at the item's source as the user
//! types. Paced apart from the other reads: one at a time per connection, never taking an item
//! read's slot; a search nobody waits for any more stops where it is; a rate limit met passes the
//! connection's people searches by until it resets ([`fetch::Asking::People`]), its own limit.

use gargouille_model::ItemKey;
use gargouille_source::Person;

use crate::handle::Answer;
use crate::{Result, Shared, fetch};

/// [`crate::Engine::people`]: answered with what the source finds, unless nobody waits for it any
/// more first (its handle dropped: the user typed on), then it stops, waiting its turn or asking.
pub(crate) async fn answer(shared: &Shared, item: ItemKey, text: String, mut answer: Answer<Vec<Person>>) {
    let found = tokio::select! {
        // Check cancellation first: if the handle dropped before our turn arrived, never ask.
        biased;
        () = answer.given_up_at_last() => return,
        found = people(shared, item, text) => found,
    };
    answer.send(found);
}

async fn people(shared: &Shared, item: ItemKey, text: String) -> Result<Vec<Person>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let asked = fetch::asked_about(shared, &item, fetch::Asking::People).await?;
    let _turn = shared.fetches.people_turn(asked.id()).await;
    // A limit met by the one before, while this one waited.
    let connection = fetch::may_ask(shared, asked.id(), fetch::Asking::People).await?;
    let connector = connection.connector()?;
    let search = async {
        connector.people(&item, text).await.inspect_err(|error| {
            fetch::pass_by(shared, connection.id(), fetch::Asking::People, error);
        })
    };
    let found = connection.run(search).await;
    Ok(found.ok_or_else(|| crate::Error::NotConnected(connection.id().to_owned()))??)
}
