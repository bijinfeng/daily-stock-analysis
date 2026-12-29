//! UI contribution contract. Pages, navigation items and slots register here; the shell renders
//! them without knowing which business plugin produced them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NavigationContribution {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub route: String,
    pub section: String,
    pub order: i32,
    pub plugin_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PageContribution {
    pub id: String,
    pub title: String,
    pub route: String,
    pub plugin_id: String,
    pub slot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SlotContribution {
    pub id: String,
    pub slot: String,
    pub order: i32,
    pub plugin_id: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Default)]
pub struct UiRegistry {
    navigation: BTreeMap<String, Vec<NavigationContribution>>,
    pages: BTreeMap<String, PageContribution>,
    slots: BTreeMap<String, Vec<SlotContribution>>,
}

impl UiRegistry {
    pub fn register_navigation(
        &mut self,
        contribution: NavigationContribution,
    ) -> Result<(), String> {
        if contribution.id.trim().is_empty() || contribution.plugin_id.trim().is_empty() {
            return Err("navigation contribution requires id and plugin_id".into());
        }
        let items = self.navigation.entry(contribution.section.clone()).or_default();
        if items.iter().any(|item| item.id == contribution.id) {
            return Err(format!("navigation contribution {} already exists", contribution.id));
        }
        items.push(contribution);
        items.sort_by_key(|item| (item.order, item.id.clone()));
        Ok(())
    }

    pub fn register_page(&mut self, page: PageContribution) -> Result<(), String> {
        if self.pages.contains_key(&page.route) {
            return Err(format!("page route {} already exists", page.route));
        }
        self.pages.insert(page.route.clone(), page);
        Ok(())
    }

    pub fn register_slot(&mut self, slot: SlotContribution) {
        let items = self.slots.entry(slot.slot.clone()).or_default();
        items.push(slot);
        items.sort_by_key(|item| (item.order, item.id.clone()));
    }

    pub fn navigation(&self) -> Vec<NavigationContribution> {
        let mut all: Vec<_> = self
            .navigation
            .values()
            .flat_map(|items| items.iter().cloned())
            .collect();
        all.sort_by_key(|item| (item.section.clone(), item.order, item.id.clone()));
        all
    }

    pub fn pages(&self) -> Vec<PageContribution> {
        self.pages.values().cloned().collect()
    }

    pub fn slots(&self, name: &str) -> Vec<SlotContribution> {
        self.slots.get(name).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_navigation_and_rejects_duplicate_routes() {
        let mut registry = UiRegistry::default();
        registry
            .register_navigation(NavigationContribution {
                id: "history".into(),
                label: "历史".into(),
                icon: "history".into(),
                route: "/history".into(),
                section: "research".into(),
                order: 20,
                plugin_id: "ui.history".into(),
            })
            .unwrap();
        registry
            .register_navigation(NavigationContribution {
                id: "home".into(),
                label: "概览".into(),
                icon: "dashboard".into(),
                route: "/home".into(),
                section: "research".into(),
                order: 10,
                plugin_id: "ui.home".into(),
            })
            .unwrap();
        assert_eq!(registry.navigation()[0].id, "home");
        let page = PageContribution {
            id: "history".into(),
            title: "历史".into(),
            route: "/history".into(),
            plugin_id: "ui.history".into(),
            slot: "main".into(),
        };
        registry.register_page(page.clone()).unwrap();
        assert!(registry.register_page(page).is_err());
    }
}

