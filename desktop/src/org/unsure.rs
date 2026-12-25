//! The id a message goes under. The daemon may take a message though its answer does not come in
//! time (a chat that has to start first, a link that drops): sent again as it is, it goes under
//! the same id, and the daemon takes it once.

use femme_proto::OpId;
use serde_json::Value;

/// The last message that got no yes, and its id.
#[derive(Debug, Default)]
pub struct Unsure(Option<(Value, String)>);

impl Unsure {
    /// The id for `body`: a new one, unless it is the message that got no yes.
    pub fn id_for(&mut self, body: &Value) -> String {
        match self.0.take() {
            Some((said, id)) if said == *body => id,
            _ => OpId::new().to_string(),
        }
    }

    /// `body` went under `id` and got no yes.
    pub fn keep(&mut self, body: Value, id: String) {
        self.0 = Some((body, id));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_message_sent_again_after_no_answer_keeps_its_id() {
        let mut u = Unsure::default();
        let said = json!({ "person": "femme", "to": "opus", "text": "paint it green" });
        let id = u.id_for(&said);
        u.keep(said.clone(), id.clone());
        assert_eq!(u.id_for(&said), id);
        // it was taken: the same words are a new message now
        assert_ne!(u.id_for(&said), id);

        u.keep(said.clone(), id.clone());
        let other = json!({ "person": "femme", "to": "astra", "text": "paint it green" });
        assert_ne!(u.id_for(&other), id, "to the other lead");
        assert_ne!(u.id_for(&said), id);
    }
}
