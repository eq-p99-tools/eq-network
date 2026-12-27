//! Project 1999 item lists. Each admission gets fresh prompts.
use super::feature::Feature;
use crate::client::ClientCommand;

#[derive(Default)]
pub(super) struct ItemLists;
impl Feature for ItemLists {
    fn capabilities(&self) -> Vec<crate::world::Capability> {
        vec![crate::world::Capability::ItemLists]
    }
    fn owns(&self, command: &ClientCommand) -> bool {
        matches!(command, ClientCommand::ItemList(_))
    }
}
