use std::collections::HashSet;

use crate::hosts::HostId;

/// Which hosts are selected in the sidebar, following the platform's list conventions: a click
/// selects one host, the secondary modifier toggles a host, and Shift extends from the last
/// host clicked.
#[derive(Debug, Default)]
pub struct Selection {
    selected: HashSet<HostId>,
    anchor: Option<HostId>,
}

/// How a click changes the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickKind {
    Replace,
    Toggle,
    Extend,
}

impl Selection {
    pub fn is_selected(&self, id: HostId) -> bool {
        self.selected.contains(&id)
    }

    /// Selects only `id`.
    pub fn select_only(&mut self, id: HostId) {
        self.selected = HashSet::from([id]);
        self.anchor = Some(id);
    }

    /// Applies a click on `id`, where `order` lists the hosts as shown.
    pub fn click(&mut self, id: HostId, kind: ClickKind, order: &[HostId]) {
        match kind {
            ClickKind::Replace => self.select_only(id),
            ClickKind::Toggle => {
                if !self.selected.remove(&id) {
                    self.selected.insert(id);
                }
                self.anchor = Some(id);
            }
            ClickKind::Extend => {
                let position = |id| order.iter().position(|candidate| *candidate == id);
                match (self.anchor.and_then(position), position(id)) {
                    (Some(from), Some(to)) => {
                        let range = from.min(to)..=from.max(to);
                        self.selected = order[range].iter().copied().collect();
                    }
                    _ => self.select_only(id),
                }
            }
        }
    }

    /// The hosts a command on `id` acts on, in `order`: the whole selection if `id` is part of
    /// it, otherwise `id` alone.
    pub fn targets(&self, id: HostId, order: &[HostId]) -> Vec<HostId> {
        if self.is_selected(id) {
            order
                .iter()
                .copied()
                .filter(|id| self.is_selected(*id))
                .collect()
        } else {
            vec![id]
        }
    }

    /// Forgets a host that no longer exists.
    pub fn remove(&mut self, id: HostId) {
        self.selected.remove(&id);
        if self.anchor == Some(id) {
            self.anchor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn hosts() -> Vec<HostId> {
        (0..4).map(|_| Uuid::new_v4()).collect()
    }

    #[test]
    fn a_click_selects_one_host() {
        let order = hosts();
        let mut selection = Selection::default();
        selection.click(order[0], ClickKind::Replace, &order);
        selection.click(order[2], ClickKind::Replace, &order);
        assert_eq!(selection.targets(order[2], &order), [order[2]]);
        assert!(!selection.is_selected(order[0]));
    }

    #[test]
    fn toggling_adds_and_removes_hosts() {
        let order = hosts();
        let mut selection = Selection::default();
        selection.click(order[0], ClickKind::Replace, &order);
        selection.click(order[2], ClickKind::Toggle, &order);
        assert_eq!(selection.targets(order[0], &order), [order[0], order[2]]);
        selection.click(order[0], ClickKind::Toggle, &order);
        assert_eq!(selection.targets(order[2], &order), [order[2]]);
    }

    #[test]
    fn extending_selects_the_range_from_the_anchor() {
        let order = hosts();
        let mut selection = Selection::default();
        selection.click(order[3], ClickKind::Replace, &order);
        selection.click(order[1], ClickKind::Extend, &order);
        assert_eq!(selection.targets(order[2], &order), order[1..=3]);
    }

    #[test]
    fn a_command_on_an_unselected_host_acts_on_it_alone() {
        let order = hosts();
        let mut selection = Selection::default();
        selection.click(order[0], ClickKind::Replace, &order);
        selection.click(order[1], ClickKind::Toggle, &order);
        assert_eq!(selection.targets(order[3], &order), [order[3]]);
    }

    #[test]
    fn removed_hosts_leave_the_selection() {
        let order = hosts();
        let mut selection = Selection::default();
        selection.click(order[0], ClickKind::Replace, &order);
        selection.remove(order[0]);
        assert!(!selection.is_selected(order[0]));
        selection.click(order[2], ClickKind::Extend, &order);
        assert_eq!(selection.targets(order[2], &order), [order[2]]);
    }
}
