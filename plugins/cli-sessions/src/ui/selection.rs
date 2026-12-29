use qol_gpui::list_keys::ListStep;
use qol_terminal_sessions::SessionId;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    anchor: Option<SessionId>,
}

impl Selection {
    pub fn select(&mut self, id: SessionId) {
        self.anchor = Some(id);
    }

    pub fn highlight_index(&self, order: &[SessionId]) -> Option<usize> {
        if order.is_empty() {
            return None;
        }
        let anchored = self
            .anchor
            .as_ref()
            .and_then(|id| order.iter().position(|candidate| candidate == id));
        Some(anchored.unwrap_or(0))
    }

    pub fn resolved(&self, order: &[SessionId]) -> Option<SessionId> {
        self.highlight_index(order)
            .and_then(|index| order.get(index))
            .cloned()
    }

    pub fn step(&mut self, order: &[SessionId], step: ListStep, page: usize) {
        self.anchor = self
            .highlight_index(order)
            .and_then(|index| order.get(step.along(order.len(), index, page)))
            .cloned();
    }
}
